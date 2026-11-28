# LibreDWG WASI Sandbox Artifact (GPL-3.0-or-later)

This directory contains the self-contained GPLv3 §6 Corresponding Source and
reproducible WASI build toolchain scripts for `bin/libredwg_wasi.wasm`:

- `LICENSE.GPL-3.0`: Full text of the GNU General Public License v3.0.
- `libredwg-0.15-src.tar.xz`: Pinned upstream LibreDWG 0.15 library source archive (`src/`, `include/`, license, and metadata).
- `wasi_config.h`, `version.c`, `xcad_dwg_bridge.c`: Read-only WASI decoder configuration and `XDW1` binary bridge (forwards R2007+ `BITCODE_TU` as UTF-8 and pre-R2007 `BITCODE_TV` raw bytes + `HEADER.DWGCODEPAGE` verbatim for host-side `encoding_rs` decoding).
- `build-wasi.mjs`: Reproducible `wasi-sdk` 34.0 build + `wasm-opt -Oz --strip-debug` + `SHA256SUMS` verifier (`-ffile-prefix-map` strips all host paths).
- `bin/libredwg_wasi.wasm`: Prebuilt WASI Preview 1 reactor binary loaded **dynamically from disk** at runtime by `xcad-dwg-sandbox` (never embedded via `include_bytes!` into Apache-2.0 crates).
- `SHA256SUMS`: SHA-256 manifest covering both `bin/libredwg_wasi.wasm` and `libredwg-0.15-src.tar.xz`.

## Commands

```bash
# Verify integrity of binary and corresponding source archive:
node third_party/libredwg-wasi/build-wasi.mjs --verify

# Rebuild from pinned source archive with wasi-sdk 34.0 + Binaryen wasm-opt:
WASI_SDK_PATH=/path/to/wasi-sdk-34.0 node third_party/libredwg-wasi/build-wasi.mjs --build
```
