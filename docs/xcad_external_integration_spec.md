# xCAD External System Integration Specification

## 1. Dual-Mode Integration Positioning

`xCAD` provides two complementary integration modes so external enterprise systems (engineering review platforms, OA, PLM, BIM/archive portals) can pick the operational boundary that fits their storage and collaboration topology:

| Dimension | Mode A: Stateless Single-File SDK (`XCadSDK.js`) | Mode B: Stateful Hosted Embed (`iframe` + `XCadEmbedBridge`) |
| :--- | :--- | :--- |
| **Drawing & Asset Ownership** | External host backend owns `.xcf` binary storage (OSS/MinIO/Nginx/filesystem) and relational business tables. | `xCAD` server owns source drawings, XCPK pack volumes (`vol=1..6`), and SQLite WAL metadata. |
| **Conversion Pipeline** | External backend submits CAD files to `POST /openapi/v1/conversions`, receives webhook callback (`notifyUrl`) or polls status, and downloads self-contained `.xcf` artifacts. | Upload via `POST /openapi/v1/drawings` or `/revisions`; layouts convert on demand in `xcad-server`. |
| **Drawing Scale Coverage** | Full scale coverage from small/medium drawings (`XcfMode::Compact`, `<= 300,000` primitives) to 10M+ primitive mega-drawings (`XcfMode::ProgressiveArchive`, single-file multi-subframe container supporting `HTTP Range` `206` and `ReadableStream` `200` progressive first-paint). | Progressive `LOD0` + Hilbert tile endpoints served directly by `xcad-server`. |
| **Frontend Delivery** | Single zero-dependency `XCadSDK.js` UMD bundle (or `@xcad/sdk` ESM) with inlined WASM, Blob Worker, and `.xcad-sdk-stage` scoped native DOM/SVG HUD. Works completely offline (`apiHost: ""` emits `0` HTTP requests). | Embedded `@xcad/web` workbench inside `<iframe>` communicating over `postMessage` (`XCadEmbedBridge`). |
| **Annotation & Workflow Ownership** | Stateless decoupled `sdk.annotations` engine using neutral `XCadAnnotationEnvelope` JSON with 100% lossless passthrough of arbitrary host business keys and four optional approval UI hooks. | Managed server-side annotation store + `/ws/v1/collab` real-time multi-user collaboration and revision drift re-anchoring. |

> **Vue 3 + Java Spring Boot 3 Quick Start**: For step-by-step Mode A onboarding (including Java 17+ `RestClient` conversion submission, webhook/polling download, `HTTP Range` `206` `.xcf` serving, business annotation DDL, and a complete Vue 3 `<script setup lang="ts">` component), see [xcad_vue_java_integration_guide.md](./xcad_vue_java_integration_guide.md).

---

## 2. `/openapi/v1/*` REST Naming & Contract Rules

All routes mounted under `/openapi/v1/*` follow a single uniform REST contract aligned with `crates/xcad-server/src/openapi.rs` and published in `/openapi/v1/openapi.json` (OpenAPI 3.1.0):

1. **Resource Path Naming**:
   - Use lowercase plural collection nouns and `kebab-case` path segments. Never place RPC verbs in URL paths.
   - Asynchronous single-file conversion resources are modeled as `conversions` and their child `artifacts`:
     - `POST /openapi/v1/conversions` — submit an asynchronous conversion job (`scope = "single" | "all"`, default `"single"`).
     - `GET /openapi/v1/conversions/{jobId}` — poll conversion job status and artifact manifest.
     - `GET /openapi/v1/conversions/{jobId}/artifacts/{artifactId}` — download a generated self-contained `.xcf` artifact (with `ETag`, `304 Not Modified`, CORS, and `HTTP Range` `206 Partial Content` support).
   - OpenAPI 3.1.0 path parameters use `{camelCase}` (`{docId}`, `{jobId}`, `{artifactId}`); internal Axum route bindings use `{snake_case}`.
2. **JSON Keys, Time Units, and Enum Values**:
   - All request, response, and webhook JSON keys strictly use `camelCase` (`jobId`, `layoutGlobalName`, `layoutNickName`, `layoutHandleHex`, `xcfMode`, `encoderVersion`, `byteLen`, `includeSearch`, `notifyUrl`, `extData`, `xcfUrl`).
   - Timestamp and duration fields MUST carry explicit unit suffixes: milliseconds use `*AtMs` (`createdAtMs`, `startedAtMs`, `finishedAtMs`), and UNIX seconds / durations use `*UnixSecs` / `*Secs`.
   - Status and kind enumerations use lowercase or `kebab-case`:
     - Conversion job status: `"queued" | "running" | "succeeded" | "failed"`.
     - `xcfMode` label: `"compact" | "progressive-archive"`.
     - Annotation `kind`: unified 17 `MarkupKind` values (`"text"`, `"leader-arrow"`, `"leader-ortho"`, `"rev-cloud-rect"`, `"rev-cloud-poly"`, `"rev-cloud-leader"`, `"line"`, `"arrow"`, `"polyline"`, `"rect"`, `"circle"`, `"ellipse"`, `"polygon"`, `"highlighter"`, `"freehand"`, `"stamp"`, `"photo-pin"`).
3. **Standard HTTP Status Codes & Error Envelope**:
   - Never return `HTTP 200` for application errors.
   - `202 Accepted` (async conversion job accepted), `201 Created` (synchronous resource creation), `200 OK` (full read), `206 Partial Content` (valid byte-range slice), `304 Not Modified` (`If-None-Match` match), `400 Bad Request` (`bad_request` / `ssrf_blocked`), `401 Unauthorized` (`unauthorized` / `token_expired`), `403 Forbidden` (`forbidden`), `404 Not Found` (`not_found`), `413 Payload Too Large` (`payload_too_large`), `416 Range Not Satisfiable` (`range_not_satisfiable`).
   - All error responses use the unified `ApiError` JSON envelope:
     ```json
     { "error": "<snake_case_code>", "message": "<human_readable_detail>" }
     ```
4. **Authentication, CORS Allowlist & Signed Artifact Downloads**:
   - `XCAD_AUTH_MODE=bearer` (**default**): `xcad-server` fails closed at startup unless `XCAD_AUTH_SECRET` (`>= 16` bytes) is configured. `v2.` Bearer tokens use the pure `capabilities` claims schema (`sub`, `displayName`, required `capabilities[]`, optional display-only `roleLabel`, `watermarkEnforced`, `docScope`; legacy `role` is removed). Protected `/api/v1/*`, `/openapi/v1/conversions` (requires `drawing:upload` and `docScope: null`), and `GET /openapi/v1/conversions/{jobId}` (requires `drawing:read` or `drawing:upload` and `docScope: null`) require a valid `Authorization: Bearer <token>` header, and untrusted `X-XCad-User-*` headers are ignored. Public pre-auth exceptions are `/healthz`, `/api/v1/health`, `/api/v1/embed/config` (returns auth mode, watermark setting, and allowed embed origins for iframe bootstrap), `/openapi/v1/openapi.json`, and `/statics/XCadSDK.js`. Artifact downloads accept either a valid Bearer header or a server-issued time-bounded HMAC-SHA256 query signature (`?exp=<unixSecs>&sig=<hex>`) embedded in `artifacts[].xcfUrl` so external backends can stream artifacts directly after webhook notification.
   - `XCAD_AUTH_MODE=open` (explicit local-development opt-in only): refused on non-loopback `XCAD_ADDR` unless `XCAD_ALLOW_INSECURE_OPEN=1` is also set (also configure `XCAD_ALLOWED_HOSTS` for non-loopback LAN `Host` headers); `open` mode always grants `CapabilitySet::ALL_WORKBENCH` (the 8 business capabilities, never `system:admin`) and ignores any legacy role headers (`X-XCad-User-Role`; WebSocket `hello.user` carries no `role` field).
   - **CORS, Host Validation, Reverse Proxies & Cross-Origin Protection**: Non-public API routes (`/api/v1/*`, `/openapi/v1/*`) never emit `Access-Control-Allow-Origin: *`. Cross-origin API access requires the requesting `Origin` to match an origin explicitly allowlisted via `XCAD_CORS_ALLOWED_ORIGINS` or `XCAD_EMBED_ALLOWED_ORIGINS` (reflecting the validated request `Origin` with `Vary: Origin` and scoped `Timing-Allow-Origin`). `Host` / HTTP/2 `:authority` header validation is enforced automatically in `XCAD_AUTH_MODE=open` (rejecting missing or unknown hosts with `403 forbidden_host` to prevent DNS rebinding) and in `bearer` mode only when `XCAD_ALLOWED_HOSTS` is explicitly configured — so a default `bearer`-mode deployment bound to `127.0.0.1:8090` behind a TLS reverse proxy (Nginx/Caddy `proxy_pass http://127.0.0.1:8090; proxy_set_header Host $host;`) works out of the box. Same-origin checks always reject non-`same-origin`/`none` `Sec-Fetch-Site` values and enforce scheme matching in priority order: `XCAD_PUBLIC_ORIGIN` (recommended for reverse proxies; overrides proxy headers) -> rightmost `X-Forwarded-Proto` / `Forwarded` `proto=` -> port-consistent fallback when neither is present. State-changing requests (`POST`/`PUT`/`PATCH`/`DELETE`) and `/ws/v1/collab` WebSocket upgrades from disallowed browser origins are rejected with `403 Forbidden`. Wildcard `Access-Control-Allow-Origin: *` is restricted strictly to public read-only endpoints (`/healthz`, `/api/v1/health`, `/statics/XCadSDK.js`, `/openapi/v1/openapi.json`) and **valid capability-signed** `GET`/`HEAD`/`OPTIONS` conversion artifact downloads (`/openapi/v1/conversions/{jobId}/artifacts/{artifactId}?exp=...&sig=...` in `bearer` mode, supporting `Range` and `ETag`/`Accept-Ranges`/`Content-Range`).

---

## 3. Self-Contained `XCF1` Wire Extensions

All new records preserve 8-byte chunk alignment, zero-padded chunk tails, little-endian byte order, and streaming XXH3-64 frame checksums (`XcfHeader` remains 32 bytes, `XcfSceneHead` remains 64 bytes).

### 3.1 `XcfSceneHead` Encoder Version & `XcfLayoutEntry` Active Flag

- `XcfSceneHead.reserved[0..2]` stores an optional little-endian `u16` `encoder_version` (`0` for legacy frames; `CURRENT_XCF_ENCODER_VERSION as u16` for standalone `.xcf` artifacts). Bytes `reserved[2..6]` MUST remain `[0; 4]`.
- `XcfLayoutEntry.flags`:
  - Bit `0` (`0x01`): `LAYOUT_FLAG_UCSICON_OFF`.
  - Bit `1` (`0x02`): `LAYOUT_FLAG_ACTIVE` — marks the active layout packaged inside a standalone `.xcf` file whose `LAY0` directory lists all layouts in the source drawing.
  - Bits `2..7`: reserved (must be `0`).

### 3.2 `TAG_LAYM` (`*b"LAYM"`) — Parallel Layout Metadata

1:1 parallel to `LAY0` records; references canonical block/global names in `STR0` and exposes the 64-bit CAD layout/block handle.

```text
XcfLayoutMetaRecord (16 bytes, align 8, #[repr(C)] Pod + Zeroable):
  offset  0..8 : layout_handle: u64    // 64-bit CAD handle (0 if synthetic)
  offset  8..12: global_name_off: u32  // byte offset into STR0 (e.g. "*Model_Space", "*Paper_Space")
  offset 12..16: global_name_len: u32  // UTF-8 byte length in STR0
```

When `LAYM` is present, its record count MUST equal `LAY0` record count (or `0`), and every `(global_name_off, global_name_len)` slice MUST reference valid UTF-8 within `STR0`.

### 3.3 `TAG_RAS0` (`*b"RAS0"`) — Inline Raster Assets

Stores self-contained raster payloads (referenced by `IMG0.asset_hash64` from embedded OLE rasters or companion image uploads) as a concatenated stream of 8-byte-aligned entries inside a single `RAS0` chunk:

```text
XcfInlineRasterHeader (16 bytes, align 8, #[repr(C)] Pod + Zeroable):
  offset  0..8 : asset_hash64: u64     // XXH3-64 hash matching XcfImageRecord.asset_hash64
  offset  8..12: byte_len: u32         // raw encoded image payload length in bytes
  offset 12..13: mime_kind: u8         // 1 = image/png, 2 = image/jpeg, 3 = image/bmp, 4 = image/gif
  offset 13..14: flags: u8             // reserved (must be 0)
  offset 14..16: reserved: [u8; 2]     // reserved (must be [0, 0])

Entry layout:
  [XcfInlineRasterHeader (16 B)] [raw image bytes (byte_len B)] [0..7 zero pad bytes to xcf_align8(16 + byte_len)]
```

### 3.4 `XcfMode::ProgressiveArchive = 4` (`TAG_SUBF` + `TAG_BLOB`)

To keep single-file `.xcf` delivery viable even for 10M+ primitive drawings without ever exceeding the per-frame `XCF_MAX_RAW_BYTES` (`256 MiB`) decompression ceiling:

- **Outer container**: `XcfMode::ProgressiveArchive` (`4`) with `XcfCompression::Raw` (`0`).
  - Bytes `0..32`: `XcfHeader` (`mode = 4`, `compression = 0`, `chunk_count = 2`).
  - Offset `32`: `TAG_SUBF` chunk (`8`-byte chunk header + `N * 48` bytes of `XcfSubframeEntry` directory records).
  - Immediately following `TAG_SUBF`: `TAG_BLOB` chunk (`8`-byte chunk header + concatenated `XcfCompression::Deflate` (`1`) child `XCF1` frames, each 8-byte aligned with zero padding).
- **Subframe directory record**:
```text
XcfSubframeEntry (48 bytes, align 8, #[repr(C)] Pod + Zeroable):
  offset  0..8 : file_offset: u64      // exact byte offset from byte 0 of outer .xcf file
  offset  8..12: byte_len: u32         // exact compressed sub-frame byte length
  offset 12..16: raw_len: u32          // uncompressed sub-frame raw_byte_len (< 256 MiB)
  offset 16..24: etag_xxh3: u64        // XXH3-64 checksum of the sub-frame
  offset 24..40: bbox_rte: [f32; 4]    // [min_x, min_y, max_x, max_y] in RTE coordinates
  offset 40..44: hilbert_code: u32     // spatial Hilbert index for tile sub-frames (0 otherwise)
  offset 44..46: tile_id: u16          // tile identifier (0 for Lod0 / SearchIndex)
  offset 46..47: subframe_kind: u8     // 0 = Lod0, 1 = Tile, 2 = SearchIndex
  offset 47..48: flags: u8             // reserved (must be 0)
```
- Because `file_offset` is measured from byte `0` of the outer `.xcf` file, any client with a URL supporting `HTTP Range` can fetch `Range: bytes=0-65535` to read `TAG_SUBF`, then issue `Range: bytes=<file_offset>-<file_offset + byte_len - 1>` to obtain the exact self-validating `Deflate(1)` sub-frame (`Lod0`, visible `Tile_i`, or `SearchIndex`).
- **Chunk allow-list by mode (`is_chunk_allowed_for_mode`)**:
  - `Compact` (`0`): geometry & metadata chunks + `TAG_LAYM`, `TAG_RAS0`, `TAG_SRH0`, `TAG_CHR0` (disallows `TAG_TIL0`, `TAG_SUBF`, `TAG_BLOB`).
  - `ProgressiveLod0` (`1`): LOD0 geometry, `TAG_TIL0`, `TAG_LAYM`, `TAG_RAS0` (disallows `TAG_SRH0`, `TAG_CHR0`, `TAG_SUBF`, `TAG_BLOB`).
  - `ProgressiveTile` (`2`): tile geometry & analytic chunks (disallows directory/viewport/image/tile/search/archive chunks).
  - `SearchIndex` (`3`): `TAG_HEAD`, `TAG_STR0`, `TAG_SRH0`, `TAG_CHR0`.
  - `ProgressiveArchive` (`4`): `TAG_SUBF`, `TAG_BLOB` only (outer archive does not require `TAG_HEAD` because each inner sub-frame carries its own validated `TAG_HEAD`).

### 3.5 Single-Source Muxing Invariant

`vectorize_standalone_layout_xcf` is strictly a container muxer layered directly over `vectorize_single_layout_bundle`:
- `prim_count <= progressive_threshold_prims` (`300,000` default): muxes into `XcfMode::Compact` (`Deflate`), placing geometry chunks first and optional `[RAS0, SRH0, CHR0]` at the tail.
- `prim_count > progressive_threshold_prims`: muxes into `XcfMode::ProgressiveArchive` (`Raw` outer `TAG_SUBF` + `TAG_BLOB`) wrapping independently `Deflate`-compressed `[Lod0 (with LAY0 + LAYM + RAS0), Tile_0..K-1, optional SearchIndex]`.
- Every geometry chunk (`LIN0`, `TRI0`, `TXT0`, `ENT0`, `ARC0`, `SEG0`, `RNG0`, `RNL0`, `RNV0`) produced for standalone `.xcf` is byte-identical (`XXH3-64` equivalent) to the hosted `PackStore` bundle output.

---

## 4. Outbound Webhook SSRF Security Matrix (`notifyUrl`)

When `POST /openapi/v1/conversions` supplies a `notifyUrl`, `xcad-server` validates the URL synchronously **before writing any source or artifact slices to disk**, returning `400 Bad Request` (`{ "error": "ssrf_blocked", "message": "..." }`) on policy violation with zero orphan slices:

| Tier | IP Range / Target | Default Policy | Configuration Override |
| :--- | :--- | :--- | :--- |
| **Tier 1 (Hard-Blocked)** | Link-local & cloud metadata (`169.254.0.0/16`, `::ffff:169.254.0.0/112`, `fe80::/10`, AWS IPv6 IMDS `fd00:ec2::254`, Alibaba Cloud IMDS `100.100.100.200`), unspecified (`0.0.0.0/8`, `::`), discard (`100::/64`), multicast (`224.0.0.0/4`, `ff00::/8`), broadcast (`255.255.255.255`), non-`http`/`https` schemes, embedded credentials | **Always Blocked** (cannot be bypassed by any env var or allow-list) | None (permanent invariant) |
| **Tier 2 (Private / Loopback / Non-Global)** | RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), loopback (`127.0.0.0/8`, `::1`), IPv6 ULA (`fc00::/7`), deprecated site-local (`fec0::/10`), carrier-grade NAT (`100.64.0.0/10`), IPv4 special/benchmarking/doc (`192.0.0.0/24`, `198.18.0.0/15`, TEST-NET-1/2/3), non-global/tunnel IPv6 (`64:ff9b:1::/48`, `::ffff:0:0/96`, `2002::/16`, `2001::/32`, `2001:db8::/32`, `3fff::/20`, `2001:2::/48`, outside `2000::/3`), and IPv4-mapped/compatible/NAT64 wrappers | **Blocked by default** (`XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=0`) | Allowlist specific internal webhook targets via `XCAD_OPENAPI_ALLOWED_HOSTS` (supports optional port pinning such as `webhook.internal:8443,10.0.0.5:8095,[::1]:8443`; host-only entries allow all ports for that host), or set `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1` |
| **Tier 3 (Public Internet)** | Globally routable IPv4/IPv6 unicast addresses | **Allowed** | Always allowed (note: `XCAD_OPENAPI_ALLOWED_HOSTS` only permits Tier 2 private/loopback targets and does not restrict public destinations) |

**DNS Rebinding, Redirect & Post-Quantum Hybrid TLS 1.3 Protection**:
- Every request hop (initial URL plus up to `5` HTTP `301`/`302`/`307`/`308` redirects; `303 See Other` does not replay POST bodies) performs DNS resolution via Tokio resolver, validates **all** resolved IP addresses against the policy matrix, blocks any `https://` $\to$ `http://` scheme downgrade, and opens the TCP connection directly to the validated `SocketAddr` (preserving the original hostname for `Host` header and TLS SNI).
- Outbound HTTPS webhooks use `tokio-rustls` backed by `aws-lc-rs` + `webpki-roots`, enforce **TLS 1.3 only** (TLS 1.2 is disabled), and prefer hybrid post-quantum **`X25519MLKEM768`** key exchange (`0x11ec`) followed by `[X25519, SECP256R1, SECP384R1]` (reusing the `X25519` hybrid key share).
- Total per-webhook delivery timeout is `5,000 ms`, with strict response byte cap (`64 KiB`).

---

## 5. `XCadSDK` Lifecycle & Single-File Architecture (Iteration 2)

- **Single-file UMD + ESM**: `XCadSDK.js` inlines deflate-compressed Base64 `xcad_core_bg.wasm`, compressed Dedicated Blob Worker, and `.xcad-sdk-stage` scoped CSS (`< 650 KiB` minified raw, `< 220 KiB` gzip).
- **WASM Module Cache**: Compiles `WebAssembly.Module` once at module scope and shares it across worker instances via structured clone (`< 15 ms` secondary instantiation).
- **Resource Hygiene**: `sdk.destroy()` frees all WebGL2 buffers/textures/VAOs, terminates the worker, revokes object URLs, removes DOM listeners, and invokes `WEBGL_lose_context.loseContext()` to guarantee `>= 12` consecutive `500 ms` destroy/recreate layout switches without context exhaustion.
- **Scoped 7+2 HUD**: Fixed 7-item left vertical rail (`全屏 / 全图 / 放大 | 平移 / 测量 / 批注 | 外观`, using verbatim `@remixicon/vue@4.8.0` inline SVG paths) paired with top-right `布局 | 图层` capsule, controlled by `toolbarHideItems` (`'viewport' | 'measures' | 'annotations' | 'layer' | 'layout'`) and `isHideToolbar`. Programmatic `sdk.searchText()` and `sdk.screenshot()` remain available for host-owned UI.
- **Automatic Render Progress & Error Notices (`autoRenderTips`)**: Enabled by default (`XCadSdkOptions.autoRenderTips = true`, overridable per call via `XCadRenderOptions.autoTips` and `progressLabel`). When the host has not manually opened `sdk.Tips.showProgress()`, `sdk.render()` displays a built-in frosted-glass streaming progress card (`probe` / `download` / `decode`) and closes it automatically on completion; on load failure (non-`AbortError`), it displays a dismissible persistent error card on an empty canvas (or an error toast when a drawing is already active) with URL query/userinfo stripped from UI notices.
- **Bottom-Left `$UCSICON` Coordinate Indicator**: When a layout is active and `LAYOUT_FLAG_UCSICON_OFF` (`0x01`) is not set, `XCadSDK` renders a theme-aware bottom-left `X/Y` origin axis with upright labels in Model Space (`isModel: true`) and a `30°-60°-90°` double set-square in Paper Space (`isModel: false`), while truncating long layout names in the layout switcher with full-name hover tooltips.

---

## 6. Unified 17-Kind `XCadAnnotationEnvelope` Schema (Iteration 3)

Both the standalone `@xcad/web` workbench and embedded `XCadSDK` support the exact same 17 `MarkupKind` values (`1..=17`, adding `MarkupKind::PhotoPin = 17` / `'photo-pin'`).

```json
{
  "localId": "ann-01",
  "fileId": "host-drawing-42",
  "kind": "photo-pin",
  "version": 1,
  "createdAt": "2026-01-01T00:00:00.000Z",
  "updatedAt": "2026-01-01T00:00:00.000Z",
  "authorId": "u-1001",
  "authorName": "Reviewer",
  "content": {
    "layoutName": "Model",
    "layoutGlobalName": "*Model_Space",
    "layoutHandle": "1F",
    "params": [512000.125, 3450000.75, 18.0],
    "photos": [
      { "image": "data:image/png;base64,...", "caption": "Site check" }
    ]
  },
  "hostIssueId": "ISS-2026-009"
}
```

- **Double-precision WCS**: All coordinates are stored in `Float64` WCS (`< 1e-6` round-trip error at geodetic coordinates).
- **Lossless Extension Passthrough**: Any unknown top-level or `content.*` host business keys are preserved verbatim across `show()` -> user interaction -> `annotationChange` callbacks.
- **Silent Programmatic API vs Interactive Events**: `show()`, `showIncrement()`, `clear()`, and `deleteAnnotation()` emit `0` `annotationChange` events. Default `allowAnnotationModify: false` locks grip dragging; `canSelectAnnotation(item)` gates selection and deletion.
- **Four Optional UI Hook Groups**: `textHooks`, `reviewHooks` (with local screenshot DataURL), `stampHooks`, and `photoPinHooks`, each falling back to built-in non-blocking popovers (zero `window.prompt` / `window.alert`).
- **Server-Side Persistence & Collaboration**: `xcad_annotations` stores `attachments_json TEXT NOT NULL DEFAULT '[]'` (idempotently migrated alongside the 17-kind `CHECK` constraint while keeping `XCAD_SCHEMA_VERSION == 2`). REST (`POST`/`GET`/`PATCH`/`DELETE` `/api/v1/drawings/{doc_id}/annotations*` and `/openapi/v1/drawings/{doc_id}/annotations*`, with `DELETE /openapi/v1/drawings/{doc_id}/annotations/{annotation_id}` returning `204 No Content`), `/ws/v1/collab` room broadcasts, and `/openapi/v1/openapi.json` expose `attachments: [{ snapshotHashHex?, imageUrl?, caption? }]` with per-document snapshot authorization (in the standalone SDK, `XCadAnnotationContent` reads `attachments ?? photos`, so `photos` is used only when `attachments` is null/absent and an empty `attachments: []` array takes precedence); `drift.rs` translates `photo-pin` `[anchor_x, anchor_y, pin_radius]` anchors while preserving `pin_radius`.
- **Cross-Origin Mock Host Sandbox**: `e2e/mock-host-sandbox/` (`pnpm dev:mock-host`, default `http://127.0.0.1:8095`) exercises pure-HTML external host integration (zero frontend framework, `apiHost: ""`, webhook conversion ingest, host-owned annotation persistence, and `206 Range` / `200` streaming `.xcf` serving).
