---
trigger: always_on
description: "Original IP, independent namespace, and open-source asset license compliance rules for xCAD."
---

# Original IP & Open-Source Compliance Rules

1. **100% Original Implementation**: All Rust, TypeScript, GLSL, SQL, and protocol code in `xCAD` must be authored originally from public standards, mathematical specifications, and `docs/` requirements. Never copy, translate, or adapt decompiled pseudocode, assembly, or minified/obfuscated bundles from third-party commercial CAD software.
2. **Independent Namespace**: Exclusively use `xCAD` domain naming (`XCF1` stream magic, `xcad_*` SQL tables, `@xcad/*` packages). Never introduce third-party proprietary symbol or format names.
3. **Permissive Asset Licensing**: Bundled fonts (`assets/fonts-open/`), hatch patterns (`assets/patterns-open/`), and icons must carry permissive open-source licenses (SIL OFL, MIT, Apache-2.0, CC0). Never commit proprietary `.shx`, `.ttf`, `.ttc`, or `.pat` files into Git.
4. **Permissive Dependency Policy**: Prefer MIT / Apache-2.0 / BSD crates and npm packages; isolate any LGPL/GPL runtime components behind process or Wasmtime sandbox boundaries with explicit license notices.
