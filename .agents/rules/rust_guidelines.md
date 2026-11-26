---
trigger: glob
description: "Rust coding standards, wasm32 dual-target compatibility, and binary alignment rules for xCAD."
globs: "*.rs, Cargo.toml"
---

# Rust Workspace Engineering Guidelines

1. **Format & Zero-Warning Clippy**: Every Rust change must pass `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.
2. **No Uncontrolled `unwrap()` / `expect()`**: Never use `.unwrap()` or `.expect()` in production server, parser, storage, or WASM code paths; propagate structured errors via `Result` or return explicit fallback values. (Test modules `#[cfg(test)]` may use `.unwrap()` / `.expect()` where appropriate.)
3. **Dual-Target `xcad-core`**: `crates/xcad-core` must compile cleanly on both native targets (`x86_64` / `aarch64`) and `wasm32-unknown-unknown` without OS-specific filesystem, thread, or socket dependencies. Keep the optimized WASM bundle `< 150 KiB`.
4. **XCF v1 Binary Alignment**: All `XCF1` stream chunks must use little-endian byte order, `8-byte` alignment padding, and explicit bounds checks before casting slices.
5. **Cross-Platform I/O**: Use `std::path::Path` / `PathBuf` and platform-agnostic async/file primitives across Windows, macOS, and Linux.
