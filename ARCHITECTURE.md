# xCAD Architecture Overview

> **Ground Truth**: This document is a concise high-level architectural map of module boundaries, data flow, and system invariants. The source code, Rust/TypeScript type definitions, and automated tests in this repository are the ultimate Ground Truth for exact field layouts, endpoints, and behavior.

## 1. Workspace Module Map

| Layer | Module | Source Path | Responsibility |
| :--- | :--- | :--- | :--- |
| **Shared Kernel (Native + WASM)** | `xcad-core` | [`crates/xcad-core/src/`](crates/xcad-core/src/lib.rs) | `XCF1` binary container codec (little-endian, 8-byte aligned), spatial indexing, and analytical OSnap/measurement geometry compiled identically for native Rust and `wasm32-unknown-unknown`. |
| **CAD Ingestion** | `xcad-dwg-sandbox` | [`crates/xcad-dwg-sandbox/src/`](crates/xcad-dwg-sandbox/src/lib.rs) | Pure-Rust (`#![forbid(unsafe_code)]`) DWG (`AC1015`–`AC1032`), DXF, AEC/MEP custom entity, SHX font, and OLE2 embedded raster decoder producing the canonical `CadDocument` IR. |
| **Vectorization & Tiling** | `xcad-vectorizer` | [`crates/xcad-vectorizer/src/`](crates/xcad-vectorizer/src/lib.rs) | Converts `CadDocument` into `XCF1` streams and progressive `LOD0`/Hilbert spatial tiles, handling text/SHX/TrueType metrics, hatch tessellation, block/clipping evaluation, and RTE origin partitioning. |
| **Persistence** | `xcad-storage` | [`crates/xcad-storage/src/`](crates/xcad-storage/src/lib.rs) | Embedded SQLite WAL metadata store (`xcad_meta.sqlite3`) plus append-only `64 MiB` `XCPK` pack volumes (`Zstd`) for source files, `XCF1` streams/tiles, thumbnails, and embedded rasters. |
| **Application Server** | `xcad-server` | [`crates/xcad-server/src/`](crates/xcad-server/src/lib.rs) | Single-binary Axum/Tokio server hosting `@xcad/web`, `/statics/XCadSDK.js`, REST `/api/v1/*`, `/openapi/v1/*`, collaborative WebSocket `/ws/v1/collab`, HMAC-SHA256 Bearer auth, OIDC SSO, and SSRF-guarded webhooks. |
| **WASM Worker Bridge** | `xcad-wasm-worker` | [`packages/xcad-wasm-worker/src/`](packages/xcad-wasm-worker/src/index.ts) | Typed Web Worker wrapper around the compiled `xcad-core` WASM binary for off-main-thread `XCF1` decoding, spatial OSnap queries, and geometry calculations. |
| **Embedded WebGL2 SDK** | `@xcad/sdk` | [`packages/xcad-sdk/src/`](packages/xcad-sdk/src/index.ts) | Framework-free TypeScript + WebGL2 (`#version 300 es`) CAD renderer, camera/RTE controller, measurement/markup engines, and standalone UMD bundle (`/statics/XCadSDK.js`). |
| **Review Workbench UI** | `@xcad/web` | [`packages/xcad-web/src/`](packages/xcad-web/src/App.vue) | Vue 3 + TypeScript enterprise drawing library and collaborative CAD review workbench built on `@xcad/sdk`. |

## 2. Core Data Flow

```mermaid
flowchart LR
  Input["DWG / DXF / OLE2 Source"] --> Sandbox["xcad-dwg-sandbox<br/>(Pure-Rust Parser -> CadDocument IR)"]
  Sandbox --> Vec["xcad-vectorizer<br/>(Tessellation, Text Metrics, Hatch, LOD0 & Hilbert Tiles)"]
  Vec --> XCF["xcad-core<br/>(XCF1 8-Byte Aligned Binary Stream)"]
  XCF --> Store["xcad-storage<br/>(SQLite WAL + 64 MiB XCPK Packs)"]
  Store --> Server["xcad-server<br/>(HTTP / OpenAPI / WS / Auth)"]
  Server --> Worker["xcad-wasm-worker<br/>(WASM Decode & OSnap)"]
  Worker --> SDK["@xcad/sdk<br/>(WebGL2 RTE Renderer & Tools)"]
  SDK --> Web["@xcad/web<br/>(Workbench & Host Integrations)"]
```

## 3. Core Engineering Invariants

1. **Memory-Safe Native Parsing**: `xcad-dwg-sandbox` enforces `#![forbid(unsafe_code)]` with bounded memory, entity, and deadline budgets; zero external C/C++ CAD SDKs or copyleft runtimes are linked.
2. **Double-Precision RTE Coordinate Hygiene**: World coordinates, camera translation, bounding boxes, and measurements remain in `Float64` on CPU/WASM and subtract per-tile/view RTE origins prior to GPU `Float32` upload.
3. **Deterministic `XCF1` Wire Compatibility**: All `XCF1` chunks are little-endian, 8-byte aligned, and bounds-checked before zero-copy slice casting across native Rust and `wasm32-unknown-unknown`.
4. **Framework-Free SDK & Explicit GPU Lifecycle**: `@xcad/sdk` carries zero Vue/React/DOM-framework runtime dependencies and releases all WebGL2 buffers/textures/VAOs and Workers on `dispose()`.
5. **Fail-Closed Security & License Policy**: `xcad-server` defaults to `XCAD_AUTH_MODE=bearer` with Host/CORS/SSRF guards and strict outbound TLS; all third-party Rust, npm, and bundled assets must satisfy permissive open-source license checks (`scripts/check-licenses.mjs`) and original-IP hygiene (`scripts/check-clean-room.mjs`).

## 4. Operational & Integration Documentation

- Private Cloud & Docker Deployment: [`docs/xcad_deployment_guide.md`](docs/xcad_deployment_guide.md)
- External System Integration & OpenAPI Spec: [`docs/xcad_external_integration_spec.md`](docs/xcad_external_integration_spec.md)
- Vue 3 + Java Spring Boot 3 Integration Guide: [`docs/xcad_vue_java_integration_guide.md`](docs/xcad_vue_java_integration_guide.md)
- Workspace Verification & Rules: [`AGENTS.md`](AGENTS.md)
