# Standard Non-Obfuscated ODA AEC/MEP Parametric Bitstream Specification

## 1. Scope & Architecture Overview

This document specifies xCAD's Original-IP hybrid proxy-graphics fast-path and parametric bitstream decoding engine (`crates/xcad-dwg-sandbox/src/aec/standard_oda/`) for the 54 standard non-obfuscated ODA architectural and MEP custom entity classes registered in `StandardAecClassKind` (`crates/xcad-dwg-sandbox/src/aec/class_registry.rs`).

All external DXF wire-class string mappings live exclusively inside `class_registry.rs`. Throughout this specification and all decoder/test modules, classes are identified strictly by their `StandardAecClassKind` enum variant names.

### 1.1 Dual-Channel Input Support (DWG & DXF)

Custom entities arrive in `CadEntityKind::CustomProxy(CadCustomEntity)` via two container channels:
1. **Native DWG (`AC1015..=AC1032`)**: `original_data_format == 0` with `entity_bits`, `num_entity_bits`, `dwg_version_code`, R2007+ string sub-stream bounds `(has_string_stream, str_start_bit, str_end_bit)`, `linked_handles`, and optional `proxy_graphics`.
2. **ASCII / Binary DXF (`ACAD_PROXY_ENTITY`)**: `group 91` class ID mapped through `CLASSES`, `group 92/160 + 310*` for `proxy_graphics`, `group 93/161 + 310*` for `entity_bits` / `num_entity_bits`, `group 95` low 8/16 bits carrying `dwg_version_code`, and `group 330..=360` for `linked_handles`. When `dwg_version_code >= 27` and `entity_bits` is present for a `StandardAecClassKind` entity, `locate_r2007_string_stream` resolves the UTF-16LE string sub-stream regardless of whether `group 70` was emitted as `0` or omitted.

---

## 2. $O(k)$ Drawable Proxy-Graphics Fast-Path Gate

Before attempting parametric bitstream decoding in production mode (`force_parametric = false`), xCAD executes an $O(k)$ zero-allocation header scan:

```text
has_drawable_proxy_graphics(bytes: &[u8]) -> bool
```

1. If `bytes.len() <= 8`, return `false`.
2. Read `declared_total = u32_le(bytes[0..4])`; let `end_pos = if declared_total >= 8 && declared_total <= bytes.len() { declared_total } else { bytes.len() }`.
3. Starting at `pos = 8`, scan 8-byte record headers `[rec_size: u32_le, rec_type: u32_le]`:
   - If `rec_size < 8` or `pos + rec_size > end_pos`, stop and return `false`.
   - If `rec_type` is in `{0x02..=0x0D, 0x20, 0x21, 0x24, 0x26}` (circle, polyline, polygon, mesh, shell, text, xline, ray, pline, poly_polygon, image, etc.), return `true` immediately.
   - Advance `pos += rec_size` (bounded by `MAX_PROXY_RECORDS`).
4. Streams containing only `0x00`, `0x01` (Extents), `0x0E..=0x1F` (including `0x13` selection-marker shells and attribute/transform/clip state pushes), `0x22..=0x23`, or `0x25` return `false`.

### 2.1 Hybrid Routing State Machine

For each `CadEntityKind::CustomProxy` entity:
1. **Registered `StandardAecClassKind`**:
   - If `!force_parametric && has_drawable_proxy_graphics(&custom.proxy_graphics)`:
     - Decode via `ProxyGraphicsDecoder` (fast-path preserving exact baked graphics).
     - Note: For `StandardAecClassKind::Opening`, pre-extract its cutout descriptor when possible so host walls rendered parametrically still clip door/window openings accurately.
     - If `ProxyGraphicsDecoder` unexpectedly produces `0` entities, fall through to `StandardOdaEngine`.
   - Otherwise (`!has_drawable_proxy_graphics` or `force_parametric == true`):
     - Execute `StandardOdaEngine`:
       - `StandardDecodeOutcome::Handled(entities)` -> emit primitives (preserving layer `"0"` inside block definitions so `INSERT` layer/color inheritance works).
       - `StandardDecodeOutcome::EmptyBySpec` -> emit `0` entities (never emit fake placeholder boxes).
       - `StandardDecodeOutcome::Unhandled` -> if `force_parametric && has_drawable_proxy_graphics`, fall back to `ProxyGraphicsDecoder`; otherwise emit `0` entities (never emit fake placeholder boxes).
2. **Unknown / Unregistered Custom Classes**:
   - If `has_drawable_proxy_graphics(&custom.proxy_graphics)`, decode via `ProxyGraphicsDecoder`.
   - Otherwise emit `0` entities (never emit fake placeholder boxes).

---

## 3. 3-Stream Zero-Remainder Invariant (`StandardStreamRemainders`)

`StandardOdaReader` tracks three logical channels:
- **Primary data stream** (`bit_pos .. data_end_bit`)
- **R2007+ string sub-stream** (`str_pos .. str_end_bit`, UTF-16LE `TU`)
- **Handle queue** (`handle_idx .. linked_handles.len()`)

For R2007+ (`dwg_version_code >= 27`):
- When `has_string_stream == true`: `data_end_bit = str_start_bit`, and `str_end_bit` marks the end of the UTF-16LE string sub-stream before the trailing length-header + `has_strings = 1` flag bit.
- When `has_string_stream == false`: the trailing `has_strings = 0` sentinel occupies bit `num_entity_bits - 1`, so `data_end_bit = num_entity_bits.saturating_sub(1)` and `str_bits_left = 0`.

After decoding any Core 20 entity, `reader.remainders()` reports:
```text
StandardStreamRemainders {
    data_bits_left: usize,
    str_bits_left: usize,
    handles_left: usize,
}
```
All synthetic golden bitstreams and valid corpus payloads must reach `data_bits_left == 0 && str_bits_left == 0`.

---

## 4. Shared Non-Obfuscated ODA Primitives & Base Class Hierarchy

Primitives follow standard ODA DWG bit encodings:
- `B` (1 bit), `RC` (`u8`), `sRC` (`i8`), `BS`/`sBS` (`u16`/`i16` BitShort), `BL`/`sBL` (`u32`/`i32` BitLong), `RL` (`u32` raw little-endian), `BD` (`f64` BitDouble), `2RD` (`[f64; 2]` raw IEEE-754 doubles), `3BD` (`[f64; 3]` BitDoubles), `T` (`TU` from string sub-stream for `ver >= 27`, `TV` codepage string from data stream for `ver < 27`), `H` (next handle from `linked_handles`), `IdArray` (`sBL count` in `0..=MAX_ID_ARRAY` followed by `count × H`).

### 4.1 `PropertyMap` (Bounded Recursion Depth `<= 8`, `<= 4096` Entries)

`sBL prop_count`, followed by `prop_count` triples `(T key, sBS val_type, value)`:
- `0` -> `B`; `1 | 2` -> `sRC`; `3` -> `RC`; `4` -> `sBS`; `5` -> `BS`; `6` -> `sBL`; `7` -> `BL`
- `100` -> nested `PropertyMap`
- `101` -> `T`
- `200` -> `BD`; `201 | 203` -> `2RD`; `202 | 204 | 205` -> `3BD`
- `206..=209` -> `H`; `210` -> `RL`

### 4.2 `EntityBase` & Intermediate Bases

1. **`EntityBase`** (`is_polymorphic` mode):
   - `RC ver` (`<= 2`); if `ver > 1` (polymorphic wrapper used by `Space` and MEP classes): `sBL imp_type_id`, `RC imp_ver` (`<= 2`).
   - `PropertyMap props`, `BD scale` (fallback `100.0` if non-finite or `<= 0.0`), `BD elev`, `RC flag_byte`, `2 × IdArray`, and `[ver > 0: BL extra_flags]`.
2. **`ArchObjectBase`**: `RC ver (<= 1)`, `PropertyMap`, `[ver > 0: BL obj_flags]`.
3. **`Curve2d`**: `sBL n_pts`, `sRC is_closed`, `n_pts × (3BD pt, BD bulge)`.
4. **`SymbBase`**: `EntityBase`, `RC sym_ver (<= 1)`, `BS sym_flags`, `BD sym_scale`, `H style_id1`, `[sym_ver > 0: H style_id2]`.
5. **`ColumnBase`**: `EntityBase`, `RC ver (<= 4)`, `BD height`, `[ver < 3: H mat_id1]`, `RC mat_flag`, `BD elev`, `[ver < 3: H mat_id2]`, `3 × IdArray`, `[ver > 0: sBL n2d + n2d × 2RD]`, `[ver == 2: RC]`, `[ver > 2: 2 × T (mat_name1, mat_name2)]`, `[ver > 3: H]`.
6. **`WallBase`**: `ColumnBase`, `RC wb_ver (<= 1)`, `BL wall_type`, `RC wall_mat`, `4 × BD (left_w, right_w, top_off, bot_off)`, `sBL n_skins + n_skins × (IdArray ids, ids.len() × sRC, BD)`, `IdArray wall_assoc`, `[wb_ver > 0: Curve2d, BD]`.
7. **`OpeningBase`**: `EntityBase`, `RC ver (<= 2)`, `[ver > 0: H]`, `BL flags`, `T label`, `3BD label_pos`, `H text_style_id`, `BS label_color`, `10 × BD` (`ds[0]=text_h_mm`, `ds[2]=open_h`, `ds[4]=wall_w`), `Curve2d`, `4 × H`, `2 × BD`, `[ver > 1: T type_name, 5 × BD, 3 × H]`.
8. **`PipeSysBase`**: `EntityBase(polymorphic)`, `RC ver (<= 1)`, `2 × IdArray`, `3BD normal`, `sBS sys_code`, `[ver > 0: BL extra_u32]`.
9. **`PipeEntityBase`**: `PipeSysBase`, `RC ver (<= 0)`, `PipeConnectorArray (sBL n + n × (sBL conn_type, 3BD pt, H target, IdArray refs))`, `sBL pipe_entity_flag`.
10. **`PipeBase`**: `PipeEntityBase`, `RC ver (<= 0)`, `sBL i32_val`, `sBS i16_val`.
11. **`PipeEquipmentBase`**: `PipeEntityBase`, `RC eq_ver (<= 0)`, `3BD center`, `sBL eq_flags`.
12. **`PipeNodeBase`**: `PipeEquipmentBase`, `RC node_ver (<= 0)`, `sBL node_flags`.
13. **`PipeFlangeBase`**: `PipeSysBase`, `RC attach_ver (<= 0)`, `RC fl_ver (<= 0)`, `3BD pt`, `3BD dir`, `BD flange_w`, `BD flange_h`, `sRC shape`.

---

## 5. Core 20 Classes (13 Architectural + 7 MEP)

### 5.1 Core 13 Architectural Classes

| `StandardAecClassKind` | Base Chain | Parametric Geometry Summary |
| :--- | :--- | :--- |
| `Arrow` | `SymbBase` | `Curve2d` + arrowhead (`arrow_len_mm * S`) + upright `top_str`/`bot_str`; returns `EmptyBySpec` when `curve.pts.is_empty()`. |
| `Wall` | `WallBase` | Straight or arc (`|bulge| > 1e-6`) double-skin wall (`+left_w`, `-right_w`), end caps, 1D boolean cutout subtraction against hosted `Opening`s (+ jamb caps), curtain mullions, concrete hatch fill. |
| `Opening` | `OpeningBase` | Jamb caps, 90° swing door leaf + arc or 4-line sliding/window frame, label text, and `OpeningCutout` descriptor registration. |
| `Column` | `ColumnBase` | Outer `Curve2d` + hole loops, solid hatch when `fill_flag == 0` or concrete material. |
| `AxisLabel` | `SymbBase` | Parallel axis lines offset along right normal, end extensions, axis circles (`radius_mm * S`), and centered labels. |
| `SymbElevation` | `SymbBase` | 45° right-isosceles triangle (`3.0 * S`) at `tip_pt` + horizontal shelf (`bar_len_mm * S`) + stacked elevation text (`$`/`&`). |
| `Text` | `EntityBase` | Single-line text (`height_mm * S`), alignment `0..=13`, inherited `style_id`, `^U`/`^D` super/subscript support. |
| `MText` | `Text` + tail | Wrapped multiline text (`box_width_mm * S`), exact line step `(height_mm + line_gap_mm) * S`. |
| `MultiLeader` | `SymbBase` | Multi-tip leaders `tip_pts[i] -> elbow_pt` + arrowhead/dot + angled shelf (`signed_shelf_mm * S`) + `top_str`/`bot_str`. |
| `Dimension` | `EntityBase` | Chain dimension line along `dir_angle`, extension lines, 45° architectural ticks, and span labels with text/point overrides. |
| `Sheet` | `EntityBase` | Non-obfuscated schedule table with `corner_mode 0..=4`, `grow_dir = extra_u32 & 1` (`0`=top-down, `1`=bottom-up), merged spans, and cell text auto-fit. |
| `Space` | `EntityBase(PImpl)` | Room label (`room_name` / `room_no`) and shoelace area in $\text{m}^2 = |\text{area}| \times 10^{-6}$ at `label_pt`. |
| `DrawingName` | `SymbBase` | Title + optional scale subtitle + double underline bars. |

### 5.2 Core 7 MEP Classes

| `StandardAecClassKind` | Base Chain | Parametric Geometry Summary |
| :--- | :--- | :--- |
| `PlumbingFitting` | `PipeNodeBase` | Cap/reducer/elbow/tee/cross arms (`style == 0` single-line, `style == 1` double-line `±od/2`), reducer taper ticks, vertical riser (`|dir.z| > 0.7`) circle. |
| `PlumbingPipe` | `PipeBase` | `imp 0`: horizontal single/double pipe participating in `rstar` MEP crossing breaks (or riser circle if XY-coincident); `imp 1`: full vertical riser circle (`radius_factor * S`); `imp 2`: 270° riser break arc. |
| `HvacDuct` | `PipeBase` | `imp 0`: straight rectangular/circular duct (`±width/2` + end caps + centerline); `imp 1`: GB/T 50114 vertical shaft riser (`height × width` oriented by `XY(normal)` + 2-segment diagonal, or circle + crosshair); `imp 2..=4`: multi-segment/flex duct walls. |
| `HvacDuctFitting` | `PipeNodeBase` | Elbow/reducer/offset/tee/cross branch faces and mitered/tapered walls; returns `Unhandled` on zero-size degenerate shells (`center == [0,0,0]` and all `w == h == arm_len == 0`). |
| `HvacDuctFlange` | `PipeSysBase` | Vertical (`|dir.z| > 0.7`): concentric inner/outer overhang rectangles; horizontal: transverse flange bar `duct_w + 2 * overhang`. |
| `HvacPipeFitting` | `PipeNodeBase` | Branch pipe fitting arms + `imp == 8` VRF refrigerant branch equilateral triangle (`height = tri_height`, `base = 2/sqrt(3) * tri_height`) + 2 parallel outlet stubs (`stub_len`). |
| `HvacLabel` | `EntityBase(PImpl)` | Joined item strings (`0.85 * text_h_mm * S`) at `text_pos` + leader polyline `attach_pt -> elbow_pt -> text_pos` (`imp == 0` / `imp == 100`). |

---

## 6. Expanded +34 Classes (G1 + G2 + G3 — Full 54-Class Coverage)

### 6.1 G1 Standalone Architectural Classes (9)

| `StandardAecClassKind` | Base Chain | Parametric Geometry Summary |
| :--- | :--- | :--- |
| `BlockInsert` | `EntityBase` | Resolves `active_h = if block_3d_h != 0 { block_3d_h } else { block_2d_h }`; emits `CadEntityKind::Insert` with raw `scale_3d` (never multiplied by `EntityBase.scale`); returns `EmptyBySpec` when both handles are `0` or unresolved. |
| `DrawingIndex` | `SymbBase` | Index circle $R = \text{radius\_mm} \cdot S$, optional horizontal divider (`has_divider`), upper/lower labels, optional callout `note_text`. |
| `RectStair` | `ComposeStairBase` | Rotated/mirrored local frame at `pos`: `floor_pos == 0` clips flight 1 along diagonal cut + up arrow; `floor_pos ∈ {1, 2}` draws twin flights, stairwell, landing, double handrails, arrows, and up/down text gated by `(display_flags & 0x400) != 0`. |
| `CutLine` | `EntityBase` | Draws `Curve2d` segments, inserting `zigzag_count` Z-break kinks (half-amplitude `1.05 * S * zigzag_scale`, half-span `0.5625 * S * zigzag_scale`, flipped by `flip`) at midpoints where `seg_types[i] == 1`. |
| `IndexPointer` | `SymbBase` | Leader `tip_pt -> elbow_pt -> shelf`, tip dot/tick, `n_circles` chained index circles ($R = \text{circle\_r\_mm} \cdot S$) with upper/lower labels, plus `top_text`/`bot_text`. |
| `LineStair` | `StairBase` | Side stringers + `step_count` parallel treads + optional diagonal double cut line when `(stair_flags & 0x02) != 0`. |
| `SectionMark` | `SymbBase` | End section bars (`10 * S`), view-direction ticks (`6 * S`) along `view_angle`, optional connect line, and `label` at `label_pos1` (and `label_pos2` when `show_both_ends`). |
| `PromptSymbol` | `SymbBase` | Rotated `(width_mm * S) × (height_mm * S)` box + diagonal X cross + right-offset `text`. |
| `NorthThumb` | `SymbBase` | Circle $R = \text{radius\_mm} \cdot S$ + filled pointer triangle (base `0.25 * R` at `angle - π`, apex at `angle`) + `label`. |

### 6.2 G1 Dual-Mode MEP Classes (6 — Block Pose First + GB/T 50114/50106 Fallback)

| `StandardAecClassKind` | Base Chain | Block Pose & Parametric Fallback Summary |
| :--- | :--- | :--- |
| `HvacDuctValve` | `PipeNodeBase` | Block `h_body` scaled to `(valve_len / bw, duct_w / bh)` at `center`/`rot_rad` + optional `h_actuator` + `label_text`; fallback: `valve_len × duct_w` damper box + diagonal blade + actuator stem. |
| `HvacTerminal` | `PipeNodeBase` | Block `h_block_2d` scaled to `(width / bw, height / bh)` at `center`/`rot_rad` + optional `label_text`; fallback: GB/T 50114 concentric diffuser boxes + X blades or louver slats. |
| `HvacWaterEquipment` | `PipeEquipmentBase` | Polymorphic `imp_type_id ∈ 0..=9` subtype tails (`0`, `1|5|8|9`, `2|3|4`, `6`, `7`); block `h_block_2d` scaled to `(width, depth)` at `rot_rad`; fallback: `width × depth` equipment frame + internal cross + port stubs. |
| `PlumbingEquipment` | `PipeEquipmentBase` | Block `h_block` scaled by `if use_raw_scale || scale_mode != 0 { scale_vec } else { (S/100) * scale_vec }`; fallback: equipment box + center circle + port stubs. |
| `PlumbingValve` | `PipeNodeBase` | Block `h_block` scaled by `if use_fixed_len { nominal_len / ref_w } else { (S/100) * size_factor }`; fallback: GB/T 50106 bowtie double-triangle valve symbol. |
| `HvacAxialFan` | `PipeNodeBase` | Block `h_block` rotated to `atan2(flow_dir.y, flow_dir.x)` (scaled `(length/1000, width/1000)` when block bbox is ~`1000×1000`, else `1:1`); fallback: fan casing + impeller circle + flow chevron. |

### 6.3 G2 Shared-Kernel Derived Classes (8 Arch + 4 MEP = 12)

- **Arch (8)**:
  - `CircleWall`: `WallBase` + `RC v (<=0), 3BD center, BD radius` -> concentric rings `radius + left_w` & `(radius - right_w).max(1e-3)` with polar `Opening` cutout subtraction and radial jamb caps.
  - `PolyWall`: `WallBase` + `RC v (<=0), Curve2d curve` -> multi-segment straight/arc double-skin wall with per-segment `Opening` cutout subtraction and end/jamb caps.
  - `SectWall` & `SectSlab`: `Wall` payload + `RC s_ver (<=0)` -> reuses straight/curved wall kernel (`SectWall` participates in `Opening` cutouts).
  - `SectBeam`: `Column` payload + `RC s_ver (<=0)` -> reuses column contour + solid fill kernel.
  - `ArcStair`: `StairBase` + `RC a_ver (<=0), 3BD center, BD inner_r, BD outer_r, BD start_ang, BD sweep_ang` -> inner/outer arcs + `step_count` radial treads.
  - `CurveStair`: `StairBase` + `RC c_ver (<=1), 3BD pt1, 3BD pt2, BD bulge1, 3BD pt3, 3BD pt4, BD bulge2, [c_ver>0: BD extra_param]` -> two bulge rails + `step_count` arc-length interpolated treads.
  - `LockedInsert`: `EntityBase` + `RC v (<=0), sBL lock_mode, T block_name, T lock_key` -> case-insensitive `block_name` lookup -> identity `Insert`, or `EmptyBySpec` if absent.
- **MEP (4)**:
  - `MepPipeFlange`: `PipeFlangeBase` -> parallel double flange ticks perpendicular to `dir` at `pt` (or concentric circles when `|dir.z| > 0.7`).
  - `HvacFlange`: `PipeFlangeBase` + `RC v (<=0), sBL flange_style, BD pipe_dn, BD flange_thick, T spec_str` -> parallel double flange ticks / vertical concentric circles.
  - `PlumbingPipeFlange`: `PipeFlangeBase` + `RC v (<=0), BD pipe_dn, sRC flange_style, H host_pipe_h` -> parallel double flange ticks / vertical concentric circles.
  - `HvacValve`: `PipeNodeBase` + `RC v (<=1), 3×H (h_block, h_block_3d, h_block_aux), BD valve_len, sBL valve_type, 2×T (sys_name, spec_str), BD size_scale, B, 3×BD (d1, d2, rot_rad), [v>0: B]` -> block `h_block` scaled by `(S/100) * size_scale` at `rot_rad`, or GB/T 50114 bowtie valve fallback.

### 6.4 G3 Non-Graphical / Metadata / Abstract Base Shells (7 -> `EmptyBySpec`)

All 7 G3 shells consume their exact bitstreams to 3-stream zero-remainder and return `StandardDecodeOutcome::EmptyBySpec` (`0` primitives, `0` extents impact):
- `ObjectDict` (`ArchObjectBase`)
- `SettingDict` (`ArchObjectBase` + `RC v (<=2), [v>0: BL], T, RC, 4×BD, [v>0: RC, B], 3×B, [v>1: 2×RC]`)
- `MaterialDict` (`ArchObjectBase` + `RC v (<=0), 2×BD, 2×T, 2×BS, 2×B, 2×H, RC, B`)
- `FloorDef` (`EntityBase` + `RC v (<=0), T, BD, 3BD, BD, H, BD, BL, B, 3BD min_pt, 3BD max_pt` — `min_pt`/`max_pt` NEVER pollute drawing extents)
- `HvacAuxiliaryGraph` (`PipeBase` + `RC base_ver (<=0), BD, RC v (<=0), 6×3BD, 2×B, 2×BD, sBL, BD`)
- `MepPipeEquipmentBase` (`PipeEquipmentBase`)
- `MepPipeNodeBase` (`PipeNodeBase`)

