---
trigger: glob
description: "TypeScript, WebGL2 SDK, and Vue 3 frontend engineering guidelines for xCAD."
globs: "*.ts, *.tsx, *.vue, package.json"
---

# Frontend & SDK Engineering Guidelines

1. **Framework-Free `@xcad/sdk`**: `packages/xcad-sdk` MUST have zero dependencies on Vue, React, Svelte, or DOM-framework runtimes. It communicates via clean TypeScript interfaces, WebGL2 (`#version 300 es`), and Worker/WASM bridges.
2. **Explicit Resource Disposal**: Every stateful `@xcad/sdk` client, renderer, or GPU buffer holder must expose a `dispose()` method that releases WebGL2 resources (VAO/VBO/FBO/Textures), terminates owned Workers, and guards post-dispose calls cleanly.
3. **Double-Precision Coordinate Hygiene**: Keep world-space (WCS) camera translations, bounding boxes, and measurement math in `Float64` (`number` / `Float64Array`) on the CPU before subtracting local RTE origins for GPU `Float32` upload.
4. **Strict TypeScript & Zero Skipped Tests**: All packages must pass `pnpm -r typecheck` and `pnpm -r test` with zero skipped (`skip` / `todo`) test cases.
5. **UI Design Discipline**: Read `.agents/rules/ui_design_rules.md` before touching any UI file in `packages/xcad-web/`. Use only the whitelisted semantic tokens (never hex values or raw font names), `Regular`/`Medium` weights only, and `Apache-2.0` Remix Icons (`@remixicon/vue`).
