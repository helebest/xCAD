# xCAD Open-Source Fonts (`assets/fonts-open/`)

All font assets in this directory carry permissive open-source licenses:

- `xcad-simplex.shx`: Original single-stroke engineering SHX (`AutoCAD-86 unifont 1.0`) font authored for xCAD, licensed under `Apache-2.0`. Includes printable ASCII (`0x20..=0x7E`), engineering symbols (`°`, `±`, `⌀`, `Ø`), and GB structural steel rebar symbols (`%%130`..`%%133` / PUA `U+E130`..`U+E133`).
- `cjk-slices/*.woff2` + `cjk-slices/cjk-slices.css` + `cjk-slices/SHA256SUMS`: Zero-bloat `unicode-range` `.woff2` slices of Google Noto Sans SC Regular (`400`, pinned `@fontsource/noto-sans-sc@5.2.8`), licensed under the SIL Open Font License 1.1 (see `OFL.txt` and `cjk-slices/OFL.txt`). Covers full Simplified Chinese CJK Unified Ideographs, Latin, punctuation, and engineering symbols via lazy browser `@font-face` loading without committing any raw multi-megabyte `.ttf`/`.otf` font into Git. Compact backend `hmtx` advance widths live in `crates/xcad-vectorizer/src/cjk_metrics_table.rs` (`< 8 KiB`).
- `OFL.txt` & `cjk-slices/OFL.txt`: Full text of the SIL Open Font License Version 1.1.
