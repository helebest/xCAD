---
name: xCAD
description: Precision browser-based 2D/3D CAD viewing, measurement, and collaborative review workbench with detached monochrome floating HUD capsules over a full-bleed WebGL2 canvas.
colors:
  background: "#111318"
  surface: "rgba(24, 27, 34, 0.9)"
  surface-elevated: "rgba(30, 34, 43, 0.96)"
  surface-hover: "#252a35"
  foreground: "#f2f4f8"
  text-secondary: "#9aa3b2"
  border: "#2d3340"
  accent: "#f2f4f8"
  accent-foreground: "#111318"
  status-success: "#4ade80"
  status-warning: "#fbbf24"
  status-danger: "#f87171"
  background-light: "#f8f9fa"
  surface-light: "rgba(255, 255, 255, 0.92)"
  surface-elevated-light: "rgba(255, 255, 255, 0.97)"
  surface-hover-light: "#eceff3"
  foreground-light: "#14171f"
  text-secondary-light: "#5c6474"
  border-light: "#d8dde6"
  accent-light: "#14171f"
  accent-foreground-light: "#ffffff"
  status-success-light: "#15803d"
  status-warning-light: "#b45309"
  status-danger-light: "#b91c1c"
  background-gray: "#252a32"
  surface-gray: "rgba(45, 51, 61, 0.92)"
  surface-elevated-gray: "rgba(52, 59, 71, 0.96)"
  surface-hover-gray: "#3c4452"
  foreground-gray: "#eef1f5"
  text-secondary-gray: "#a9b2c1"
  border-gray: "#464f5e"
  accent-gray: "#eef1f5"
  accent-foreground-gray: "#1f242c"
  diff-added: "#4ade80"
  diff-removed: "#f87171"
  diff-unchanged: "#8b95a5"
  sheet-tint-1: "#38bdf8"
  sheet-tint-2: "#fbbf24"
  sheet-tint-3: "#c084fc"
  sheet-tint-4: "#2dd4bf"
  markup-red: "#f87171"
  markup-amber: "#fbbf24"
  markup-emerald: "#34d399"
  markup-cyan: "#22d3ee"
  markup-blue: "#60a5fa"
  markup-violet: "#c084fc"
typography:
  title:
    fontFamily: "'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif"
    fontSize: "16px"
    fontWeight: 500
    lineHeight: "1.35"
    letterSpacing: "0em"
  section:
    fontFamily: "'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif"
    fontSize: "14px"
    fontWeight: 500
    lineHeight: "1.4"
    letterSpacing: "0em"
  body:
    fontFamily: "'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "1.45"
    letterSpacing: "0em"
  control:
    fontFamily: "'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "1.35"
    letterSpacing: "0em"
  meta:
    fontFamily: "'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: "1.3"
    letterSpacing: "0em"
  mono-readout:
    fontFamily: "'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Mono', Consolas, monospace"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: "1.3"
    letterSpacing: "0em"
rounded:
  sm: "6px"
  md: "8px"
  lg: "12px"
spacing:
  xs: "2px"
  sm: "4px"
  md: "8px"
  gutter: "12px"
  lg: "16px"
  xl: "24px"
components:
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "28px"
  button-ghost:
    backgroundColor: "transparent"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "28px"
  button-ghost-active:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "28px"
  button-subtle:
    backgroundColor: "transparent"
    textColor: "{colors.text-secondary}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 8px"
    height: "28px"
  button-capsule:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.md}"
    padding: "4px 10px"
    height: "38px"
  button-outline:
    backgroundColor: "transparent"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "28px"
  button-danger:
    backgroundColor: "transparent"
    textColor: "{colors.status-danger}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "28px"
  button-rail:
    backgroundColor: "transparent"
    textColor: "{colors.text-secondary}"
    typography: "{typography.meta}"
    rounded: "{rounded.sm}"
    padding: "6px 4px"
    width: "60px"
    height: "48px"
  badge-subtle:
    backgroundColor: "{colors.surface-hover}"
    textColor: "{colors.foreground}"
    typography: "{typography.meta}"
    rounded: "{rounded.sm}"
    padding: "2px 6px"
  badge-accent:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-foreground}"
    typography: "{typography.meta}"
    rounded: "{rounded.sm}"
    padding: "2px 6px"
  input-default:
    backgroundColor: "{colors.background}"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 8px"
    height: "30px"
  select-default:
    backgroundColor: "{colors.background}"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 8px"
    height: "30px"
  floating-toolbar:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.md}"
    padding: "4px"
  floating-panel:
    backgroundColor: "{colors.surface-elevated}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.lg}"
    width: "300px"
  modal-dialog:
    backgroundColor: "{colors.surface-elevated}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.lg}"
    width: "440px"
  popover:
    backgroundColor: "{colors.surface-elevated}"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.md}"
    padding: "8px"
  tooltip:
    backgroundColor: "{colors.surface-elevated}"
    textColor: "{colors.foreground}"
    typography: "{typography.meta}"
    rounded: "{rounded.sm}"
    padding: "4px 8px"
---

# Design System: xCAD

## Overview

**Creative North Star: "The Precision Drafting HUD"**

xCAD is an enterprise-grade, browser-based 2D/3D CAD viewing, true-scale precision measurement, and multi-role collaborative review workbench (`@xcad/web` built on Vue 3, Tailwind CSS v4, Reka UI, and Remix Icon `4.8.0` over the framework-free `@xcad/sdk` WebGL2/WASM engine). Every visual decision serves one operational goal: **the engineering drawing is the artifact, and the interface recedes around it**. Rather than squeezing the CAD viewport with heavy docked toolbars or permanent sidebars, xCAD renders a 100% full-bleed vector canvas and floats compact, frosted monochrome HUD capsules at the perimeter.

Visual authority comes from restraint, optical precision, and strict semantic discipline. UI chrome is strictly achromatic (ink-on-paper in Light mode, chalk-on-obsidian in Dark mode, and balanced slate in Eye-Care Gray mode) so that chromatic meaning is reserved exclusively for system status signals and CAD engineering data—AutoCAD Color Index (ACI) layer strokes, version-diff highlights, multi-discipline sheet tints, OSnap reticles, and review markups.

All concrete color primitives, typography stacks, pixel scales, radii, and floating shadows live exclusively in `packages/xcad-web/src/styles/foundation.css` and are statically verified in CI by `packages/xcad-web/src/ui-compliance.test.ts` alongside `.agents/rules/ui_design_rules.md`.

**Key Characteristics:**
- **Full-Bleed Canvas Priority:** 100% viewport drawing surface (`100vw × 100vh`) with detached translucent floating HUD capsules (`12px` edge gutter) and zero permanent sidebars.
- **Monochrome Chrome, Chromatic Engineering Data:** Neutral ink/chalk active accents keep the workbench quiet so CAD geometry, layer colors, diff channels, and 6-color review markups read unmistakably.
- **Three Polarity-Aware Themes:** Dark (`#111318`), Light (`#f8f9fa`), and Eye-Care Gray (`#252a32`) with automatic system polarity (`light-dark()`) and automatic ACI 7 black/white inversion on the drawing canvas.
- **Hairline Structural Discipline:** Flat interior surfaces separated by crisp `1px` borders, zero nested cards, zero gradients, zero glow, and zero decorative pills.
- **Two-Weight Technical Typography:** Regular (`400`) and Medium (`500`) weights only, paired with tabular-numerals monospace telemetry (`JetBrains Mono`) so coordinates, zoom percentages, and measurement readouts never jitter.
- **Accessible & Snappy by Construction:** Native `<dialog showModal()>` modals, Reka UI accessible popovers/menus/tabs, roving-tabindex floating toolbars, crisp Remix Icons (`Apache-2.0`), and sub-300ms non-bouncing motion.

## Colors

xCAD separates **UI chrome** (monochrome neutral hierarchy + 3 semantic status accents) from **drawing data** (diff channels, multi-sheet tints, and 6 review markup colors). UI components consume semantic CSS tokens exclusively and never embed raw hex, RGB, or HSL literals.

At runtime, `packages/xcad-web/index.html` and `foundation.css` default to system polarity (`color-scheme: light dark` via `light-dark()`, falling back to Light `#f8f9fa` when `light-dark()` is unavailable), while the YAML frontmatter exposes the flagship Dark CAD palette (`#111318`) as the primary slots alongside `-light` and `-gray` counterparts for design-tool preview fidelity.

### Primary (Achromatic Accent Polarity)
- **Obsidian Chalk Accent — Dark Theme** (`#f2f4f8` fill, `#111318` foreground): High-contrast monochrome fill for active tool states (`aria-pressed="true"`), selected drawing/layout tabs, active segmented controls, and primary CTA buttons (`打开图纸`, `应用身份`, `以我的修改覆盖重试`) in Dark mode.
- **Drafting Ink Accent — Light Theme** (`#14171f` fill, `#ffffff` foreground): Inverted monochrome ink fill for active controls and primary buttons in Light mode.
- **Slate Mist Accent — Eye-Care Gray Theme** (`#eef1f5` fill, `#1f242c` foreground): Balanced low-glare monochrome fill for long review sessions in Eye-Care Gray mode.

### Secondary (System Status Signals)
- **Telemetry Emerald — Status Success** (`#4ade80` dark & gray / `#15803d` light): Healthy server/WebGL diagnostics, live WebSocket collaboration presence dot and peer count, intact entity anchor badges, and closed review states.
- **Precision Amber — Status Warning** (`#fbbf24` dark & gray / `#b45309` light): Active OSnap reticle indicator in bottom telemetry, missing companion raster image banner, non-blocking measurement notices, 409 collaborative conflict banner, moved/reshaped annotation drift badges, and server-enforced watermark lock badge.
- **Alert Crimson — Status Danger** (`#f87171` dark & gray / `#b91c1c` light): Destructive actions (`清空全部批注`), blocking error banners, open/unresolved review status badges, and missing-entity drift warnings.

### Tertiary (Drawing Data Palettes — Canvas & Legend Swatches Only)
- **Version Diff Channels:** Added (`#4ade80` dark / `#15803d` light / `#5eead4` gray), Removed (`#f87171` dark / `#dc2626` light / `#fb7185` gray), Unchanged (`#8b95a5` dark / `#6b7280` light / `#9ca5b4` gray).
- **Multi-Discipline Overlay Sheet Tints (1–4):** Sheet 1 Cyan-Blue (`#38bdf8` / `#0369a1` / `#56ccf2`), Sheet 2 Amber (`#fbbf24` / `#b45309` / `#f5c249`), Sheet 3 Violet (`#c084fc` / `#7e22ce` / `#c792ea`), Sheet 4 Teal (`#2dd4bf` / `#0f766e` / `#4fd1c5`).
- **Engineering Review Markup Palette (6 Semantic Swatches):** Red (`#f87171` / `#dc2626` / `#fb7185`), Amber (`#fbbf24` / `#d97706` / `#f5c249`), Emerald (`#34d399` / `#059669` / `#4ade80`), Cyan (`#22d3ee` / `#0891b2` / `#38bdf8`), Blue (`#60a5fa` / `#2563eb` / `#60a5fa`), Violet (`#c084fc` / `#7c3aed` / `#c084fc`).

### Neutral (Three-Theme Surface & Ink Matrix)
- **Canvas Backdrop (`background`):** Deep Obsidian (`#111318` dark), Drafting Paper (`#f8f9fa` light), Eye-Care Slate (`#252a32` gray) — full-bleed viewport and input field recess background.
- **Floating Capsule Surface (`surface`):** Translucent Obsidian (`rgba(24, 27, 34, 0.9)` dark), Frosted White (`rgba(255, 255, 255, 0.92)` light), Translucent Slate (`rgba(45, 51, 61, 0.92)` gray) — detached top/left/bottom capsules paired with `backdrop-filter: blur(12px)`.
- **Elevated Window Surface (`surface-elevated`):** Elevated Obsidian (`rgba(30, 34, 43, 0.96)` dark), Crisp White (`rgba(255, 255, 255, 0.97)` light), Elevated Slate (`rgba(52, 59, 71, 0.96)` gray) — floating inspector windows, popovers, context menus, tooltips, banners, and modal dialogs paired with `backdrop-filter: blur(16px)`.
- **Interactive Hover Surface (`surface-hover`):** Slate Hover (`#252a35` dark), Mist Hover (`#eceff3` light), Muted Slate Hover (`#3c4452` gray) — subtle hover fills for buttons, list rows, menu items, and subtle badges.
- **Primary Foreground (`foreground`):** Crisp Chalk (`#f2f4f8` dark), Carbon Ink (`#14171f` light), Soft Chalk (`#eef1f5` gray) — primary labels, active icons, and headings.
- **Secondary Text (`text-secondary`):** Cool Graphite (`#9aa3b2` dark), Muted Slate (`#5c6474` light), Soft Graphite (`#a9b2c1` gray) — captions, inactive rail labels, metadata, placeholders, and secondary icons.
- **Structural Hairline Border (`border`):** Hairline Slate (`#2d3340` dark), Technical Rule (`#d8dde6` light), Mid Slate (`#464f5e` gray) — crisp `1px` capsule outlines, toolbar separators, and interior row dividers.
- **Modal Backdrop Scrim (`backdrop-scrim`):** `rgba(10, 12, 16, 0.48)` with `backdrop-filter: blur(2px)`.
- **High-Contrast Scrollbar (`>= 3:1` WCAG 1.4.11):** Thumb `#6d778a` / Track `#1a1e26` (dark), `#697386` / `#eceff3` (light), `#808b9f` / `#2b313b` (gray).

### Named Rules
- **The Monochrome Chrome Rule.** UI surfaces, buttons, tabs, and borders stay strictly neutral; saturated hues are reserved exclusively for status signals (`success`, `warning`, `danger`) and CAD drawing/review data.
- **The Single Foundation Rule.** All raw color values live exclusively in `packages/xcad-web/src/styles/foundation.css`. Hardcoded hex, `rgb()`, or `hsl()` literals inside `.vue` or `.ts` files fail automated CI compliance tests.
- **The ACI 7 Polarity Rule.** Switching between Light, Dark, and Eye-Care Gray updates `data-theme` and `<meta name="color-scheme">` (Eye-Care Gray uses `color-scheme: dark` with `data-theme="gray"`) and automatically inverts AutoCAD ACI 7 geometry and layer swatches so white/black drafting lines remain legible.

## Typography

**Display / UI Sans Font:** `'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif` (subsetted SIL OFL CJK slices bundled locally for zero-FOIT Chinese/Latin rendering)
**Technical Mono Font:** `'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Mono', Consolas, monospace`

**Character:** Compact, technical, and whisper-quiet. xCAD uses a tight 5-step pixel scale (`11px` to `16px`) tailored for dense CAD HUD chrome, paired with strictly two font weights (`400` and `500`) and tabular monospace numerals for zero-jitter live engineering telemetry. Note that `foundation.css` defines `--text-*` font sizes and `--weight-*` (`400`/`500`) without dedicated `--leading-*` CSS custom properties; the line-height ratios below (`1.3`–`1.45`) and `0em` letter-spacing document reference rhythm for design tools while components rely on browser/Tailwind defaults (e.g., `leading-tight` on rail labels).

### Hierarchy
- **Title (`text-title`):** Medium (`500`), `16px`, line-height `1.35`. Used exclusively for native modal dialog titles (`显示设置`, `导出打印`, `比例校准`) and full-screen overlay titles.
- **Section (`text-section`):** Medium (`500`), `14px`, line-height `1.4`. Used for floating inspector headers (`图层管理`, `批注列表`, `书签管理`), popover headers, and empty-state headings.
- **Body (`text-body`):** Regular (`400`) or Medium (`500` for setting titles), `13px`, line-height `1.45`. Used for descriptive copy, dialog setting labels, review comments, and multi-line notes.
- **Control (`text-control`):** Regular (`400`), Medium (`500`) when active/selected, `12px`, line-height `1.35`. Default root font size across buttons, tabs, inputs, selects, dropdown/context menu items, and layer rows.
- **Meta (`text-meta`):** Regular (`400`), `11px`, line-height `1.3`. Used for bottom telemetry readouts, left rail labels, badges, timestamps, subtle counters, helper captions, and contextual hint pills.
- **Mono Readout (`font-mono tabular-nums`):** Regular (`400`), `11px`–`12px`. Applied to WCS coordinates (`X: 1240.50 Y: 880.25`), zoom percentage (`100%`), primitive/tile counts, revision tags (`V2`), shortcut badges (`F3`), measurement values, and diagnostic versions.

### Named Rules
- **The Two-Weight Ceiling Rule.** Only `400` (`weight-regular`) and `500` (`weight-medium`) are permitted anywhere in the UI. Browser defaults on `<h1>`–`<h6>`, `<strong>`, `<b>`, `<th>`, and `<button>` are reset to `400`, and `600`–`900`/`bold`/`<strong>`/`<b>` are statically banned.
- **The Sentence-Case Rule.** All buttons, labels, headings, tooltips, and status messages use natural sentence case (or concise Chinese terms). `text-transform: uppercase` and all-caps eyebrow labels are forbidden.
- **The Tabular Telemetry Rule.** Every live-updating number (coordinates, zoom, counts, scale multipliers, opacity/angle percentages) uses `font-mono` with `font-variant-numeric: tabular-nums` so capsules never shift horizontally while panning or dragging sliders.

## Layout

xCAD uses a **Viewport-Anchored Floating HUD Topology** over an edge-to-edge `100vw × 100vh` (`overflow: hidden`) WebGL2 canvas (`<main>`). Spacing is locked to a strict `4px` base unit (`--spacing: 4px`), with a `12px` outer HUD gutter on desktop (`8px` on viewports `<= 640px`).

### Spatial Zones & Z-Index Stack
1. **Full-Bleed Canvas Stack (`z-0` to `z-[15]`):** Base WebGL2 CAD canvas plus pointer-transparent 2D overlay canvases (search highlights, OSnap reticle, measurement overlay, markup overlay, 2-point registration anchors, diagonal anti-screenshot watermark, dashed selection rectangles, and centered empty-state onboarding card).
2. **Top Floating Capsule Row (`fixed top-3 left-3 right-3 z-40`, `pointer-events-none` container):**
   - **Top-Left Capsule:** Brand mark (`xCAD` + mono version badge `v0.1`), vertical hairline separator, `打开图纸`, conditional `上传新版本`, `切换视图` (single/grid overview), and `图纸对比`.
   - **Top-Center Capsule (`DrawingTabStrip`):** Scrollable multi-drawing tab carousel (`«` tabs `»`) capped at `min(46vw, 620px)` on desktop (`min(40vw, 380px)` at `<= 1024px`), displaying filename truncation, revision tag (`V#`), tile progress, missing-image warning badge, and close button.
   - **Top-Right Capsules:** `RevisionHistoryPopover`, scrollable `布局切换` capsule (`max-w-[min(320px,calc(100vw-160px))]`), `图层管理` capsule with visible/total counter, `批注列表` capsule with annotation counter, `显示设置` capsule, and `ReviewerIdentityCapsule`.
3. **Secondary Contextual Row (`fixed top-[58px] left-1/2 -translate-x-1/2 z-[24]`–`z-[36]`):**
   - Single active contextual sub-toolbar (`MeasureSubToolbar`, `MarkupSubToolbar`, or `CompareSubToolbar`) with optional floating hint pill directly beneath. Automatically shifts left (`lg:left-[calc(50%-156px)]`) when a right-hand floating inspector panel is open.
   - Non-blocking top-center banners: missing companion images (`z-[25]`), measurement notice (`top-[106px] z-[32]`), error alert (`top-[60px] z-[35]`), and 409 conflict resolution (`top-[60px] z-[36]`).
4. **Left Floating Vertical Tool Rail (`fixed left-3 top-1/2 -translate-y-1/2 z-20`):**
   - Detached vertical capsule (`rounded-lg`, `max-h-[calc(100dvh-136px)]`, hidden-scrollbar scroll) hosting the 8 core workbench entries in fixed order: `导出打印`, `全图显示`, `窗口放大`, `全屏显示`, `测量`, `批注`, `搜索查找`, `书签管理`.
5. **Floating Inspector Panels (`FloatingPanel`, `fixed top-[60px] z-30`):**
   - `top-right` (`right-3`): `LayerPanel`, `MarkupListPanel`, `CompareOverlayPanel`, `MeasureLedgerPanel`, `BookmarkPanel`.
   - `top-left` (`left-[84px]`, `left-3` at `<= 640px`): `TextSearchPanel`.
   - Standard size: `w-[min(300px,calc(100vw-24px))]`, `max-h-[min(440px,calc(100vh-132px))]` (`420px` for `TextSearchPanel`, `560px` for `MarkupListPanel`).
6. **Bottom Floating Elements (`z-20`):**
   - **Bottom-Center Row (`bottom-3 left-1/2 -translate-x-1/2`):** Detached telemetry capsule (`coord-readout`, space badge, active OSnap label, zoom `%`, layout name, primitive count, tile progress) paired side-by-side (`gap-2`) with `SnapControlCapsule` (`F3` toggle + 7-mode popover).
   - **Bottom-Right (`right-3 bottom-3`):** Detached `4:3` interactive `MinimapOverlay` (`192×144px` desktop; `136px` wide at `bottom-[50px]` on `<= 640px`).

### Responsive Adaptation
- **Tablet (`<= 1024px`):** Secondary top-capsule text labels hide (`max-[1024px]:hidden`), leaving crisp icon + mono counter readouts; drawing tab max-width tightens from `184px` to `132px`.
- **Compact / Mobile (`<= 640px`):** Outer HUD margin tightens to `8px`; top header wraps with the drawing tab strip reordering to `order-3`; vertical rail buttons compact from `60×48px` to `56×44px`; telemetry capsule keeps coordinates, OSnap badge, and zoom `%` while hiding layout/primitive/tile segments.

## Elevation & Depth

xCAD follows a **Strict Floating-Only Elevation** model. Inside any panel, dialog, or menu, surfaces are completely flat and divided by `1px` `border` hairlines—never nested cards or interior drop shadows. Depth is reserved solely for detached HUD layers hovering over the CAD canvas, achieved through subtle frosted translucency (`backdrop-blur-md` / `backdrop-blur-lg`), a crisp `1px` structural border, and a 2-tier ambient drop shadow.

### Shadow Vocabulary
- **Capsule Shadow (`--shadow-capsule`):** `0 6px 20px -6px rgba(0, 0, 0, 0.42)` (dark) / `rgba(0, 0, 0, 0.18)` (light) / `rgba(0, 0, 0, 0.34)` (gray). Used on detached HUD capsules, horizontal/vertical toolbars, contextual sub-toolbars, tooltips, hint pills, non-blocking notices, and the 4:3 minimap.
- **Window Shadow (`--shadow-window`):** `0 12px 32px -10px rgba(0, 0, 0, 0.56)` (dark) / `rgba(0, 0, 0, 0.26)` (light) / `rgba(0, 0, 0, 0.46)` (gray). Used on top-layer floating inspector panels (`FloatingPanel`), popovers, context menus, native `<dialog>` modals, empty-state card, drop overlay, and critical error/conflict banners.
- **Modal Backdrop Scrim (`--backdrop-scrim`):** `rgba(10, 12, 16, 0.48)` with `backdrop-filter: blur(2px)` on `dialog::backdrop`.

### Motion Grammar
- **Fast & Crisp (`--transition-fast: 140ms ease-out`, Tailwind `duration-150 ease-out`):** Color, background, opacity, and chevron rotation transitions complete within `140ms–150ms` using `ease-out` with zero bounce or spring overshoot.
- **Tactile Press Feedback:** Buttons apply `active:scale-[0.98]` (disabled under `prefers-reduced-motion: reduce`).
- **Reduced Motion Compliance:** `@media (prefers-reduced-motion: reduce)` collapses all animation and transition durations to `1ms`.

### Named Rules
- **The Floating-Only Shadow Rule.** Shadows appear exclusively on detached floating HUD elements over the canvas. Rows, buttons inside toolbars, list items, and form sections carry zero box-shadow.
- **The Sub-300ms Motion Rule.** Every CSS transition and animation across the codebase must remain strictly under `300ms` with no spring/bounce curves (statically verified by `ui-compliance.test.ts`).
- **The Zero-Nested-Card Rule.** Never place bordered or shaded cards inside a `FloatingPanel`, `Popover`, or `Dialog`. Separate internal sections and list rows with `1px` `border` hairlines (`divide-y divide-border`).

## Shapes

xCAD enforces a **3-Step Discrete Radius Scale**—no raw pixel radii in components and no decorative `9999px` pill corners anywhere. Concentric radii step cleanly from inner controls (`6px`) to floating capsules (`8px`) to floating windows and dialogs (`12px`).

- **Small (`--radius-sm`: `6px`):** Compact buttons, icon buttons, rail items, inputs, native selects, badges, toggle-group items, tab triggers, tooltips, color swatch frames, and contextual hint chips.
- **Medium (`--radius-md`: `8px`):** Detached horizontal floating toolbars, top-right capsule buttons, drawing tab strip, contextual sub-toolbars, bottom telemetry and OSnap capsules, popovers, context menus, alert banners, and the `4:3` minimap frame.
- **Large (`--radius-lg`: `12px`):** Floating inspector windows (`FloatingPanel`), left vertical tool rail capsule, native `<dialog>` modals, empty-state onboarding capsule, and full-viewport drag-and-drop frame.

### Named Rules
- **The 3-Radius Concentric Rule.** Inner interactive controls always use `6px` (`radius-sm`), detached single-row capsules use `8px` (`radius-md`), and multi-row floating windows or modals use `12px` (`radius-lg`). Decorative `9999px` pill radii are disallowed.
- **The Standalone Icon Rule.** Remix Icons render directly next to or above labels in `currentColor` (`13px`–`18px`) without decorative circular or rounded-square icon tiles behind them.

## Components

All UI primitives live under `packages/xcad-web/src/components/ui/` (16 primitive directories: `badge`, `button`, `context-menu`, `dialog`, `dropdown-menu`, `floating-panel`, `input`, `popover`, `scroll-area`, `select`, `slider`, `switch`, `tabs`, `toggle-group`, `toolbar`, `tooltip`) alongside 24 CAD domain components in `packages/xcad-web/src/components/`, composing Tailwind v4 semantic utilities, Reka UI accessibility primitives, and `class-variance-authority` variants.

### Buttons (`Button.vue`, `IconButton.vue`)
Tactile, compact technical controls with clear monochrome polarity inversion on active/pressed states.
- **Shape:** `6px` (`radius-sm`) for standard/inline/rail buttons; `8px` (`radius-md`) for `capsule` variant.
- **Sizes:** `sm` (`min-h-7 px-2 py-1 text-meta`), `md` (`min-h-7 px-2.5 py-1 text-control`), `lg` (`min-h-8 px-3.5 py-1.5 text-control`), `icon` (`min-w-7 min-h-7 p-0`), `rail` (`60×48px` vertical icon+label stack; `56×44px` on `<= 640px`).
- **Variants:**
  - `primary`: Solid `accent` fill, `accent-foreground` text, `weight-medium`, `hover:opacity-90`.
  - `ghost`: Transparent resting surface, `foreground` text, `hover:bg-surface-hover`, flips to `accent` / `accent-foreground` (`weight-medium`) when `aria-pressed="true"` or `data-state="on"`.
  - `subtle`: Quiet `text-secondary` resting state for panel header actions (`全显`, `全隐`, `全选`, `清空`) and close icons (`IconButton` default).
  - `capsule`: Standalone floating HUD trigger (`bg-surface backdrop-blur-md border-border rounded-md shadow-capsule`, `min-h-[38px]` in top bar).
  - `outline`: `1px` `border` hairline over transparent background (`保留对方修改`, `补传配图`).
  - `danger`: `1px` `status-danger` border and text for destructive actions.
  - `rail`: Vertical stack (`18px` Remix Icon + `11px` single-line label) inside the left tool rail.
- **States:** `active:scale-[0.98]`, `disabled:opacity-45`, clear `2px solid accent` `:focus-visible` outline (`outline-offset: 2px`).

### Badges (`Badge.vue`)
Quiet, non-decorative status indicators and tabular numeric counters.
- **Shape:** `6px` (`radius-sm`), `text-meta` (`11px`), `weight-regular` (`weight-medium` on `accent`). Optional `mono` prop adds `font-mono tabular-nums`.
- **Variants:** `neutral` (borderless `text-secondary` count), `subtle` (`bg-surface-hover border-border text-foreground`), `accent` (`bg-accent text-accent-foreground`), `success` / `warning` / `danger` (`1px` semantic border + matching semantic text on transparent fill).

### Inputs, Selects, Switches & Sliders (`Input.vue`, `Select.vue`, `Switch.vue`, `Slider.vue`)
Recessed technical form controls aligned to `30px` compact height.
- **Input & Select:** `min-h-[30px]`, `px-2 py-1`, `1px` `border`, `6px` (`radius-sm`), `bg-background` recessed fill, `text-control`, placeholder in `text-secondary`. Optional `numeric` prop enforces `font-mono tabular-nums`.
- **Switch:** Native `<input type="checkbox" role="switch" switch>` (`18×18px`) inheriting theme `accent-color`.
- **Slider:** Native `<input type="range">` (`120px` default width or full-width inside popovers), emitting live input and pointer-release `commit` events paired with a right-aligned `font-mono tabular-nums` readout.

### Segmented Controls & Tabs (`ToggleGroup`, `Tabs`)
Compact single-border mode switchers (`深色 | 浅色 | 护眼灰 | 跟随系统`, `闭合区 | 多边形`, `两线 | 三点`, `图纸对比 | 多图叠加`).
- **Container:** `1px` `border`, `2px` (`p-0.5`) padding, `6px` (`radius-sm`), transparent background.
- **Item:** `min-h-[26px]`, `px-2.5 py-1`, `text-control`, `text-secondary` resting, `hover:bg-surface-hover hover:text-foreground`, active flips to `bg-accent text-accent-foreground font-medium`.

### Floating Toolbars & Separators (`FloatingToolbar`, `ToolbarSeparator`)
Keyboard-navigable detached command capsules (`role="toolbar"` with native `focusgroup` and roving-tabindex fallback).
- **Container:** `bg-surface backdrop-blur-md border-border shadow-capsule p-1`; horizontal uses `rounded-md gap-1`, vertical uses `rounded-lg gap-0.5`.
- **Separator:** Crisp `1px` `border-border` rule (`14px` tall vertical or full-width horizontal).

### Floating Inspector Panels (`FloatingPanel.vue`)
Detached top-anchored drawers for Layer Manager, Markup List, Compare Overlay, Measure Ledger, Text Search, and Bookmarks.
- **Container:** `w-[min(300px,calc(100vw-24px))]`, default `max-h-[min(440px,calc(100vh-132px))]` (`420px` override in `TextSearchPanel`, `560px` override in `MarkupListPanel`), `bg-surface-elevated backdrop-blur-lg border-border rounded-lg shadow-window`.
- **Header:** `px-3 py-2.5 border-b border-border` with optional `15px` icon, `text-section font-medium` title, mono counter badge, inline `subtle` actions, and `IconButton` close (`RiCloseLine`).
- **Body:** `ScrollArea` (`.xcad-scroller`) containing flat hairline-divided rows (`divide-y divide-border`, `hover:bg-surface-hover`).

### Native Modal Dialogs (`Dialog.vue` & Native `<dialog>`)
Accessible blocking dialogs built on native `<dialog showModal()>`: `DisplaySettingsDialog`, `MeasureCalibrationDialog`, and `PrintExportDialog` wrap `Dialog.vue`, while `ClearMarkupsConfirmDialog` renders a standalone native `<dialog>` directly.
- **Container:** Default `w-[min(440px,calc(100vw-24px))]` (`Dialog.vue`), wide preview override `w-[min(780px,calc(100vw-24px))] max-h-[calc(100dvh-28px)]` (`PrintExportDialog`), compact destructive confirm `w-[min(420px,calc(100vw-24px))]` (`ClearMarkupsConfirmDialog`); `bg-surface-elevated border-border rounded-lg shadow-window`, `overscroll-behavior: contain`, `::backdrop` scrim (`rgba(10, 12, 16, 0.48)` + `blur(2px)`).
- **Structure:** Header (`px-4 py-3 border-b border-border`, `text-title font-medium` + native `<form method="dialog">` close button) followed by flat `px-4 py-3 border-b border-border` setting rows.

### Popovers, Context Menus & Tooltips (`Popover`, `ContextMenu`, `DropdownMenu`, `Tooltip`)
- **Popover / Context Menu:** Reka UI anchored surfaces (`bg-surface-elevated backdrop-blur-lg border-border rounded-md shadow-window`), `min-w-[180px]` (popover) / `min-w-[176px]` (menu), `min-h-[30px]` menu items with `hover/data-[highlighted]:bg-surface-hover`, `Esc` dismissal, and safe focus restoration.
- **Tooltip:** `250ms` delay, `px-2 py-1`, `bg-surface-elevated border-border rounded-sm shadow-capsule text-meta`.

### Signature CAD Workbench Components
- **Drawing Tab Strip (`DrawingTabStrip.vue`):** Top-center horizontal capsule with `«`/`»` scroll chevrons, proximity scroll-snap tabs (`max-w-[184px]`), active `accent` fill with `2px` bottom indicator bar, inline mono revision tag (`V2`), tile streaming counter, warning-colored missing-image upload trigger, and compact close button.
- **Contextual Sub-Toolbars (`MarkupSubToolbar.vue`, `MeasureSubToolbar.vue`, `CompareSubToolbar.vue`):** Top-center floating capsules grouping parametric CAD tools with hairline separators, 6 semantic markup color swatches (`12×12px` `rounded-sm` inside `20×20px` selectable frames), undo/redo/visibility controls, and a non-interactive floating instruction hint chip beneath.
- **Bottom Telemetry + OSnap Row (`App.vue`, `SnapControlCapsule.vue`):** Twin detached bottom-center capsules pairing real-time tabular WCS coordinates, space indicator, active OSnap kind (amber), zoom `%`, layout name, and primitive count with a quick `F3` OSnap toggle and upward popover configuring all 7 snap modes + `6–24 px` aperture slider.
- **4:3 Interactive Minimap (`MinimapOverlay.vue`):** Bottom-right detached `192×144px` (`aspect-[4/3]`) capsule (`rounded-md shadow-capsule`) overlaying a live `accent`-stroked viewport rectangle (`14%` fill / `95%` stroke) over the drawing thumbnail with direct drag-to-pan navigation.
- **Reviewer Identity Capsule (`ReviewerIdentityCapsule.vue`):** Top-right capsule showing live collaboration connection indicator dot (`6×6px` `rounded-sm` in `status-success` / `status-warning` / `text-secondary`), reviewer name, role badge, online peer count, and popover for role/name switching (or locked read-only state in bearer auth mode).

## Do's and Don'ts

### Do:
- **Do** consume semantic tokens from `packages/xcad-web/src/styles/foundation.css` exclusively across all Vue components and CSS.
- **Do** keep the WebGL2 drawing canvas 100% full-bleed and anchor new controls as detached floating capsules (`radius-md`, `shadow-capsule`) or floating panels (`radius-lg`, `shadow-window`).
- **Do** use `weight-regular` (`400`) and `weight-medium` (`500`) only, with sentence case across all labels, headings, and tooltips.
- **Do** apply `font-mono tabular-nums` to all coordinates, zoom percentages, counts, scale factors, version numbers, and measurement values.
- **Do** use official `@remixicon/vue` (`4.8.0`, `Apache-2.0`) icons rendered directly in `currentColor` without wrapping boxes.
- **Do** separate rows and sections inside panels, popovers, and dialogs with crisp `1px` `border` hairline dividers (`divide-y divide-border`).
- **Do** use native `<dialog showModal()>` for blocking modals and verify all UI additions across Dark, Light, and Eye-Care Gray themes as well as `<= 1024px` and `<= 640px` viewports.

### Don't:
- **Don't** hardcode hex colors, `rgb()`/`rgba()`, `hsl()`/`hsla()`, raw pixel `border-radius`, or raw font-family names outside `foundation.css`.
- **Don't** use gradients, glow effects, or decorative `9999px` pill corners on chrome surfaces.
- **Don't** use bold weights (`600`, `700`, `800`, `900`, `bold`), `<strong>`, `<b>`, `text-transform: uppercase`, or all-caps eyebrow labels.
- **Don't** nest bordered or elevated cards inside floating panels, dialogs, or popovers, or place box-shadows on non-floating interior rows.
- **Don't** wrap Remix Icons inside decorative colored or rounded icon tiles, and never use emojis in product UI.
- **Don't** add transitions or animations with duration `>= 300ms` or spring/bounce easing curves.
- **Don't** introduce permanent canvas-squeezing sidebars, heavy full-width solid bars, or backend-only admin panels inside the CAD viewer workbench.
