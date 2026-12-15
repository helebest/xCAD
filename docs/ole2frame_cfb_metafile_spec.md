# OLE2FRAME Compound-Document & Metafile Viewing Specification

> **Status**: Normative Original-IP specification for xCAD (`CURRENT_XCF_ENCODER_VERSION = 9`).
> **Normative References**:
> - Public CAD DWG/DXF `OLE2FRAME` entity specification (fixed DWG type `74`, DXF entity `OLE2FRAME`)
> - Microsoft `[MS-CFB]` — Compound File Binary File Format (v3 512 B / v4 4096 B sectors)
> - Microsoft `[MS-WMF]` — Windows Metafile Format (including `META_ESCAPE_ENHANCED_METAFILE` / `"WMFC"`)
> - Microsoft `[MS-EMF]` — Enhanced Metafile Format
> - Microsoft `[MS-WINGDI]` — Device-Independent Bitmap (`BITMAPCOREHEADER` / `BITMAPINFOHEADER`)

---

## 1. Design Goals & Security Boundaries

1. **100% Safe Rust, Zero New External Crates**: Every module under `crates/xcad-dwg-sandbox/src/ole/` compiles under `#![forbid(unsafe_code)]` using only `std` and existing workspace dependencies (`encoding_rs` for CJK/codepage text decoding).
2. **Hard Resource Budgets**:
   - Single `OLE2FRAME` binary payload cap: **`32 MiB`** (`33,554,432` bytes).
   - Cumulative `OLE2FRAME` payload cap per drawing: **`128 MiB`** (`134,217,728` bytes).
   - `[MS-CFB]` sector chain traversal: strict `visited_sectors` bitset/vector cycle detection and stream length cap (`<= 32 MiB`).
   - Metafile GDI state machine caps: maximum **`100,000`** records and **`4,096`** GDI object table slots per `OLE2FRAME`.
3. **Dual-Track Offline Rendering**:
   - **Vector + Text Track**: Parses `[MS-WMF]` and `[MS-EMF]` (including multi-chunk `"WMFC"` EMF embedded in WMF) into CAD-world vector fills, strokes, and searchable text runs mapped across the 4 WCS frame corners.
   - **Embedded Raster Track**: Extracts raw DIB (`BITMAPINFOHEADER` / `BITMAPCOREHEADER`) or encoded PNG/JPEG/BMP payloads from presentation/native streams or metafile `DIBSTRETCHBLT`/`STRETCHDIBITS`/`EMR_STRETCHDIBITS` records, synthesizes a valid 14-byte `"BM"` BMP file header when needed, and persists them into `PackStore` `VolumeKind::RASTER` with zero missing-image prompts.
4. **Three-Theme Literal-Color Protection**:
   - OLE content (such as white-backed spreadsheet tables with dark gridlines, colored cell fills, and black text) must remain visually identical across `dark`, `gray`, and `light` themes via `XCF1` Bit-7 `LITERAL_COLOR` (`0x80 = 128`).

---

## 2. Container Encapsulation (DWG Type `74` & DXF `OLE2FRAME`)

### 2.1 Binary DWG Entity (`fixedType == 74`)

In binary DWG (`AC1015`, `AC1018`, `AC1024`, `AC1027`, `AC1032`):

1. Common entity header (`read_common_entity_header`).
2. `flag: BS` — OLE2 version flag (typically `2`).
3. `mode: BS` — OLE2 operational mode (`1` = Link, `2` = Embedded, `3` = Static; present in R2000+).
4. `data_length: BL` — exact byte length of the serialized binary payload (enforced `<= 32 MiB` and cumulative `<= 128 MiB`).
5. `data: RC[data_length]` — raw binary payload containing the `128 B` outer header followed by the `[MS-CFB]` container (or raw metafile/bitmap fallback).
6. `unknown: RC` — trailing byte (typically `0x03`, optional if stream ends).
7. **R2007+ Stream Boundary Note**: `OLE2FRAME` carries no `TU` string fields in its entity body. Because `unknown = 0x03` terminates with LSB `1`, `raw_type_has_r2007_strings(74)` **must be `false`** so R2007+ framing does not misinterpret the trailing `0x03` byte as a `has_strings = 1` marker and truncate `data`.

### 2.2 ASCII/Binary DXF Entity (`OLE2FRAME`)

In DXF `OLE2FRAME` entities:
- Group `70`: OLE version number (typically `2`).
- Group `71`: OLE object type (`1` = Link, `2` = Embedded, `3` = Static).
- Group `72`: Tile mode (`0` = Paper space, `1` = Model space).
- Group `10, 20, 30`: Upper-left corner (`UL`) in WCS (fallback bounding box corner).
- Group `11, 21, 31`: Lower-right corner (`LR`) in WCS (fallback bounding box corner).
- Group `90`: Length of binary data in bytes.
- Group `310`: Repeated hexadecimal chunks (concatenated in order into the binary payload, capped at `32 MiB`).

### 2.3 Outer `128 B` `0x5580`/`0x5581` Four-Corner Header

The binary payload begins with a `128`-byte (`0x80`) header followed by the `[MS-CFB]` compound file (`D0 CF 11 E0 A1 B1 1A E1`):

| Offset | Size | Type | Description |
| :--- | :--- | :--- | :--- |
| `0x00` | `2 B` | `u16` LE | Signature word `magic` where `(magic & 0xFFFE) == 0x5580` (`0x5580` = Model space, `0x5581` = Paper space) |
| `0x02` | `24 B` | `[f64; 3]` LE | Upper-left corner `P_UL = (x, y, z)` in WCS |
| `0x1A` | `24 B` | `[f64; 3]` LE | Upper-right corner `P_UR = (x, y, z)` in WCS |
| `0x32` | `24 B` | `[f64; 3]` LE | Lower-right corner `P_LR = (x, y, z)` in WCS |
| `0x4A` | `24 B` | `[f64; 3]` LE | Lower-left corner `P_LL = (x, y, z)` in WCS |
| `0x62` | `4 B` | `i32` LE | Reserved extents field (`0`) |
| `0x66` | `4 B` | `i32` LE | Tile mode compatibility flag (`0` or `1`) |
| `0x6A` | `22 B` | `[u8; 22]` | Client-item serialization framing / reserved padding up to byte `0x80` (`128`) |
| `0x80..` | variable | bytes | `[MS-CFB]` compound file (located by exact magic scan `D0 CF 11 E0 A1 B1 1A E1`) |

**Compatibility & Validation Rules**:
1. If `(u16_le(data[0..2]) & 0xFFFE) == 0x5580` and `data.len() >= 106`, the decoder reads `[P_UL, P_UR, P_LR, P_LL]` at canonical offset `0x02` (and also probes 8-byte aligned alternate offsets `0x10` and `0x20` when canonical `0x02` fails the parallelogram check).
2. A 4-corner quad is accepted only when all 12 coordinates are finite (`|c| < 1e9`), non-degenerate (`|P_UR - P_UL| > 1e-6`, `|P_LL - P_UL| > 1e-6`, `|cross2d(P_UR - P_UL, P_LL - P_UL)| > 1e-9`), and satisfies parallelogram consistency `|(P_UL + P_LR) - (P_UR + P_LL)| <= 1e-2 * diag`.
3. If the header is missing or degenerate, the decoder falls back to the DXF `10/11` axis-aligned WCS corners (`UL = (x10, y10, z10)`, `UR = (x11, y10, z10)`, `LR = (x11, y11, z10)`, `LL = (x10, y11, z10)`).
4. The `[MS-CFB]` magic `D0 CF 11 E0 A1 B1 1A E1` is scanned starting at offset `0x80` (falling back to scanning the full payload if an embedded client-item prefix has variable length).

---

## 3. `[MS-CFB]` Compound File Binary Reader

1. **Header Validation**:
   - Magic `D0 CF 11 E0 A1 B1 1A E1` at slice offset `0`.
   - Major version `3` (sector shift `9` -> `512 B` sectors) or `4` (sector shift `12` -> `4096 B` sectors).
   - Mini-sector shift `6` (`64 B` mini-sectors), mini-stream cutoff `4096 B`.
2. **Allocation Tables**:
   - **DIFAT**: First `109` FAT sector IDs inline at header offset `0x4C`, followed by chained DIFAT sectors (`first_difat_sector`, last `u32` of each DIFAT sector links to next) with cycle protection.
   - **FAT**: Concatenated sector entries from DIFAT sectors; special markers `FREESECT (0xFFFFFFFF)`, `ENDOFCHAIN (0xFFFFFFFE)`, `FATSECT (0xFFFFFFFD)`, `DIFSECT (0xFFFFFFFC)`.
   - **MiniFAT & MiniStream**: Read from `first_minifat_sector` chain and Root Entry's `start_sector`/`stream_size` chain; used for streams with `stream_size < mini_stream_cutoff` (`4096 B`).
   - **Directory Entries**: `128 B` fixed records read along `first_dir_sector` chain; UTF-16LE name decoded using `name_len_bytes` (stripping trailing `NUL`).
   - Every sector chain read maintains a `visited_sectors` guard so malformed cyclic chains terminate immediately without infinite looping.
3. **Stream Routing Priority**:
   1. `CONTENTS` (direct WMF/EMF/DIB/PNG/JPEG/BMP payload)
   2. `Presentation` / `\x02OlePres000` (and `\x02OlePres001..009`, stripping OLE presentation header before WMF/EMF/DIB)
   3. `\x01Ole10Native` (stripping 4-byte native size + OLE10 header to locate embedded BMP/PNG/JPEG/WMF/EMF/DIB)
   4. `Package` / fallback scan over remaining streams for EMF (`0x00000001` + `" EMF"` at offset `40`), Aldus/standard WMF, or raster signatures.

---

## 4. `[MS-WMF]` & `[MS-EMF]` Bounded GDI State Machine

### 4.1 `"WMFC"` Multi-Chunk EMF Reassembly

When a WMF stream contains `META_ESCAPE (0x0626)` records with escape sub-function `0x000F` (`META_ESCAPE_ENHANCED_METAFILE`) and comment identifier `0x43464D57` (`"WMFC"`):
- Extract `EnhancedMetafileData` (`EnhancedMetafileDataSize` bytes starting at record offset `44`) from each sequential chunk until `RemainingBytes == 0` (capped at `32 MiB`).
- If the reassembled buffer begins with a valid `EMR_HEADER` (`type == 1`, signature `0x464D4520` at offset `40`), dispatch it to the EMF decoder in preference to 16-bit WMF fallback records.

### 4.2 Coordinate Mapping & Affine Frame Transform

Let the metafile logical/device bounding rectangle be $[x_{\min}, x_{\max}] \times [y_{\min}, y_{\max}]$ (from `rclBounds` / `rclFrame` for EMF, Aldus Placeable `bbox` or `WindowOrg`/`WindowExt` for WMF, with device-space coordinates derived via `(x - win_org.x) / win_ext.x * vp_ext.x + vp_org.x` composed with `WorldTransform` 2x3 affine matrix):

For any metafile point $(x, y)$ normalized to:
$$s = \frac{x - x_{\min}}{x_{\max} - x_{\min}}, \qquad t = \frac{y - y_{\min}}{y_{\max} - y_{\min}}$$
its CAD World Coordinate System (WCS) position is:
$$\mathbf{P}(s, t) = \mathbf{P}_{UL} + s\,(\mathbf{P}_{UR} - \mathbf{P}_{UL}) + t\,(\mathbf{P}_{LL} - \mathbf{P}_{UL})$$

### 4.3 Supported GDI State & Drawing Records

- **State & Object Management** (bounded `<= 4,096` slots + stock objects `0x80000000..=0x80000013` + `SAVEDC`/`RESTOREDC` stack):
  - `SETWINDOWORGEX`, `SETWINDOWEXTEX`, `SETVIEWPORTORGEX`, `SETVIEWPORTEXTEX`, `SETMAPMODE`
  - `SETWORLDTRANSFORM`, `MODIFYWORLDTRANSFORM` (Identity, LeftMultiply, RightMultiply)
  - `CREATEPEN`, `EXTCREATEPEN`, `CREATEBRUSHINDIRECT`, `CREATEFONTINDIRECTW`, `CREATEFONTINDIRECTA`, `SELECTOBJECT`, `DELETEOBJECT`
  - `SETTEXTCOLOR`, `SETBKCOLOR`, `SETBKMODE`, `SETTEXTALIGN`, `SETPOLYFILLMODE`
  - `INTERSECTCLIPRECT`, `EXCLUDECLIPRECT`, `SELECTCLIPPATH`, `EXTSELECTCLIPRGN` (axis-aligned clip rect stack)
- **Geometry Records**:
  - `MOVETOEX`, `LINETO`
  - `POLYLINE`, `POLYLINE16`, `POLYLINETO`, `POLYLINETO16`, `POLYPOLYLINE`, `POLYPOLYLINE16`
  - `POLYGON`, `POLYGON16`, `POLYPOLYGON`, `POLYPOLYGON16`
  - `RECTANGLE`, `ROUNDRECT`, `ELLIPSE`, `ARC`, `PIE`, `CHORD`
  - `EMR_BITBLT (0x4C)` & `EMR_STRETCHBLT (0x4D)`: when `rop == PATCOPY (0x00F00021)`, emits the destination rectangle filled with the active brush color (used heavily by spreadsheet engines for cell background shading and crisp 1-pixel borders).
- **Text Records**:
  - `EMR_EXTTEXTOUTW (0x54)`, `EMR_EXTTEXTOUTA (0x53)`, `META_EXTTEXTOUT (0x0A32)`, `META_TEXTOUT (0x0521)`:
    - Decodes UTF-16LE (`EXTTEXTOUTW`) or codepage-aware single/multibyte text (`EXTTEXTOUTA` via `lfCharSet`: `134` -> GBK, `136` -> Big5, `128` -> Shift-JIS, `129` -> EUC-KR, default -> Windows-1252).
    - Respects `TA_LEFT`/`TA_CENTER`/`TA_RIGHT`, `TA_TOP`/`TA_BASELINE`/`TA_BOTTOM`, `TA_UPDATECP`, `lfEscapement` rotation, and optional `Dx` inter-character advance array.
    - Emits `CadEntityKind::Text` (or per-run text geometry) with `literal_color = true` so OLE text is both visually faithful and indexed in `SRH0`/`CHR0` for `Ctrl+F` search.
- **Embedded Bitmap Records**:
  - `META_DIBSTRETCHBLT`, `META_STRETCHDIBITS`, `EMR_STRETCHDIBITS (0x51)`, `EMR_BITBLT`/`EMR_STRETCHBLT` with embedded `BITMAPINFO` + bits (`SRCCOPY`): extracts the DIB via `dib.rs`, registers a `CadEmbeddedRaster`, and emits a mapped raster sub-quad positioned at the record's destination rectangle in WCS.

### 4.4 White Paper Backing Quad & Draw Order

When an `OLE2FRAME` yields vector strokes, fills, or text, the vectorizer emits primitives in deterministic painter order:
1. `#FFFFFF` opaque paper backing quad (`TRI0`, `TRI_FLAG_LITERAL_COLOR`) spanning `(P_UL, P_UR, P_LR, P_LL)`.
2. Filled polygons / `PATCOPY` cell shading quads (`TRI0`, `TRI_FLAG_LITERAL_COLOR`).
3. Embedded raster sub-images (`IMG0`, referencing persisted `VolumeKind::RASTER` asset hash).
4. Vector strokes / table gridlines (`LIN0`, `LINE_FLAG_LITERAL_COLOR`).
5. Text runs (`TXT0`, `TEXT_FLAG_LITERAL_COLOR` + `SRH0`/`CHR0` search index).

---

## 5. DIB-to-BMP Synthesis (`ole/dib.rs`)

When an OLE presentation stream or GDI record stores a headerless Device-Independent Bitmap (`BITMAPINFOHEADER` `biSize >= 40`, or OS/2 `BITMAPCOREHEADER` `biSize == 12`):
1. Validate dimensions (`1 <= width <= 16384`, `1 <= |height| <= 16384`) and `bit_count ∈ {1, 4, 8, 16, 24, 32}`.
2. Compute exact pixel offset `bfOffBits = 14 + biSize + color_table_bytes`:
   - `BITMAPCOREHEADER (12)`: `color_table_bytes = (bit_count <= 8) ? (1 << bit_count) * 3 : 0`.
   - `BITMAPINFOHEADER (>= 40)`:
     - If `biClrUsed > 0`: `palette_entries = biClrUsed`.
     - Else if `bit_count <= 8`: `palette_entries = 1 << bit_count`.
     - Else `palette_entries = 0`.
     - If `biSize == 40` and `biCompression == BI_BITFIELDS (3)` and `bit_count ∈ {16, 32}`: add `12` mask bytes (`3 × u32`).
     - `color_table_bytes = palette_entries * 4 + bitfield_mask_bytes`.
3. Prepend the 14-byte `BITMAPFILEHEADER`: `b"BM"`, `bfSize = (14 + dib.len()) as u32`, `reserved = 0u32`, `bfOffBits as u32`.
4. Direct PNG (`89 50 4E 47 0D 0A 1A 0A`), JPEG (`FF D8 FF`), GIF (`GIF87a`/`GIF89a`), and BMP (`BM`) payloads are passed through unchanged.

---

## 6. `XCF1` Bit-7 `LITERAL_COLOR` Protocol

Across all 3 primary geometry record types (`XcfLineRecord`, `XcfTriRecord`, `XcfTextRecord`), Bit 7 (`0x80 = 128`) of the 8-bit render flags packed in the high byte of `order_and_flags` is defined as:

```rust
pub const LINE_FLAG_LITERAL_COLOR: u8 = 1 << 7;
pub const TRI_FLAG_LITERAL_COLOR:  u8 = 1 << 7;
pub const TEXT_FLAG_LITERAL_COLOR: u8 = 1 << 7;
```

- **Wire Compatibility**: Record sizes and 8-byte alignments are strictly unchanged (`XCF1` v1 stream compatible).
- **Mutual Exclusion with `ACI 7`**: Any primitive emitted with `literal_color == true` MUST set `*_FLAG_LITERAL_COLOR` and MUST NOT set `*_FLAG_ACI7`.
- **Shader Contract**: In WebGL2 shaders (`FLAT_VERT_SRC`, `TRI_VERT_SRC`, `LINE_VERT_SRC`, `ARC_VERT_SRC`, `TEXT_VERT_SRC`), `(flags & 128u) != 0u` bypasses `resolveSceneColor(...)`, outputting literal sRGB RGBA untouched across `dark`, `gray`, and `light` themes.
