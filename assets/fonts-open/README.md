# xCAD Open-Source Fonts (`assets/fonts-open/`)

All font assets in this directory carry permissive open-source licenses:

- `xcad-simplex.shx`: Original single-stroke engineering SHX (`AutoCAD-86 unifont 1.0`) font authored for xCAD, licensed under Apache-2.0. Includes printable ASCII (`0x20..=0x7E`), engineering symbols (`°`, `±`, `⌀`, `Ø`), and GB structural steel rebar symbols (`%%130`..`%%133` / PUA `U+E130`..`U+E133`).
- `xcad-cjk-subset.ttf`: Lightweight Simplified Chinese engineering subset derived from Google Noto Sans SC (`NotoSansSC[wght].ttf`), licensed under the SIL Open Font License 1.1 (see `OFL.txt`). Covers printable ASCII, common engineering symbols, and 600+ high-frequency GB2312 CAD/architectural/structural/MEP characters for `hmtx` advance metrics and browser glyph atlas rasterization. Missing glyphs fall back gracefully without crashing.
- `OFL.txt`: Full text of the SIL Open Font License Version 1.1.
