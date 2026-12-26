---
name: xCAD
title: xCAD Workbench
version: 2.0.0
stitch_project_id: "3953867854718077872"
description: Precision browser-based 2D/3D CAD viewing, measurement, and collaborative review workbench with a Drawing Library + Review Workbench dual-view architecture, three polarity-aware themes (Dark / Light / Eye-Care Gray), precision crosshair X brand identity, and detached floating HUD capsules over a full-bleed WebGL2 canvas.
colors:
  background: "#111318"
  surface: "rgba(24, 27, 34, 0.9)"
  surface-dim: "#14171d"
  surface-container: "#222732"
  surface-elevated: "rgba(30, 34, 43, 0.96)"
  surface-hover: "#252a35"
  foreground: "#f2f4f8"
  text-secondary: "#9aa3b2"
  text-muted: "#8694a8"
  border: "#2d3340"
  border-subtle: "#222732"
  outline: "#788296"
  accent: "#f2f4f8"
  accent-foreground: "#111318"
  focus-accent: "#f59e0b"
  focus-accent-surface: "rgba(245, 158, 11, 0.14)"
  focus-accent-border: "#f59e0b"
  status-success: "#34d399"
  status-warning: "#fbbf24"
  status-danger: "#f87171"
  background-light: "#f8f9fa"
  surface-light: "rgba(255, 255, 255, 0.92)"
  surface-dim-light: "#f1f3f6"
  surface-container-light: "#eceff3"
  surface-elevated-light: "rgba(255, 255, 255, 0.97)"
  surface-hover-light: "#eceff3"
  foreground-light: "#14171f"
  text-secondary-light: "#5c6474"
  text-muted-light: "#596375"
  border-light: "#d8dde6"
  border-subtle-light: "#e4e8ef"
  outline-light: "#697386"
  accent-light: "#14171f"
  accent-foreground-light: "#ffffff"
  focus-accent-light: "#92400e"
  focus-accent-surface-light: "#fef3c7"
  focus-accent-border-light: "#d97706"
  status-success-light: "#15803d"
  status-warning-light: "#b45309"
  status-danger-light: "#b91c1c"
  background-gray: "#252a32"
  surface-gray: "rgba(45, 51, 61, 0.92)"
  surface-dim-gray: "#292f38"
  surface-container-gray: "#3c4452"
  surface-elevated-gray: "rgba(52, 59, 71, 0.96)"
  surface-hover-gray: "#3c4452"
  foreground-gray: "#eef1f5"
  text-secondary-gray: "#a9b2c1"
  text-muted-gray: "#adb7c7"
  border-gray: "#464f5e"
  border-subtle-gray: "#3a4250"
  outline-gray: "#94a0b4"
  accent-gray: "#eef1f5"
  accent-foreground-gray: "#1f242c"
  focus-accent-gray: "#fbbf24"
  focus-accent-surface-gray: "rgba(245, 158, 11, 0.12)"
  focus-accent-border-gray: "#f59e0b"
  diff-added: "#4ade80"
  diff-removed: "#f87171"
  diff-unchanged: "#8b95a5"
  sheet-tint-1: "#38bdf8"
  sheet-tint-2: "#fbbf24"
  sheet-tint-3: "#c084fc"
  sheet-tint-4: "#2dd4bf"
  markup-red: "#f87171"
  markup-amber: "#fbbf24"
  markup-yellow: "#eab308"
  markup-emerald: "#34d399"
  markup-cyan: "#22d3ee"
  markup-blue: "#60a5fa"
  markup-violet: "#c084fc"
  markup-contrast: "#f2f4f8"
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
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.foreground}"
    typography: "{typography.control}"
    rounded: "{rounded.sm}"
    padding: "4px 8px"
    height: "30px"
  select-default:
    backgroundColor: "{colors.surface-container}"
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

# Design System: xCAD (v2.0.0)

> **Stitch Source of Truth:** Project `MIGRATED COPY of xCAD v1.0` (`3953867854718077872`, Design System `v2.0.0` + 18 interactive visual screens covering Brand Identity, Drawing Library — including the updated `添加图纸弹窗` — and Review Workbench — including `布局切换`, `测量模式`, `设置比例`, and `批注模式` — across Dark / Light / Eye-Care Gray themes).

## Overview

**Creative North Star: "The Precision Drafting HUD"**

xCAD is an enterprise-grade, browser-based 2D/3D CAD viewing, true-scale precision measurement, and multi-role collaborative review platform (`@xcad/web` built on Vue 3, Tailwind CSS v4, Reka UI, and Remix Icon `4.8.0` over the framework-free `@xcad/sdk` WebGL2/WASM engine). Every visual decision serves one operational goal: **the engineering drawing is the artifact, and the interface recedes around it**. Rather than squeezing the CAD viewport with heavy docked toolbars or permanent sidebars, xCAD cleanly separates multi-drawing management into a dedicated **图纸库（Drawing Library）** view and renders the **审阅台（Review Workbench）** as a 100% full-bleed vector canvas with compact, frosted floating HUD capsules at the perimeter.

Visual authority comes from restraint, optical precision, and strict semantic discipline. UI chrome stays low-glare and neutral across Dark, Light, and Eye-Care Gray themes, pairing high-contrast inverted monochrome primary controls with a single calibrated **Precision Amber (`focus-accent`)** highlight for active review tools, OSnap vertices, and current annotation focus—leaving chromatic bandwidth free for system status signals and CAD engineering data (AutoCAD Color Index layer strokes, version-diff highlights, multi-discipline sheet tints, and 8-color review markups).

All concrete color primitives, typography stacks, pixel scales, radii, and floating shadows live exclusively in `packages/xcad-web/src/styles/foundation.css` and are statically verified in CI by `packages/xcad-web/src/ui-compliance.test.ts` alongside `.agents/rules/ui_design_rules.md`.

**Key Characteristics:**
- **Dual-View Architecture (`图纸库` | `审阅台`) & Default Routing:** Standalone `/` (and `?view=library`) defaults to `图纸库` with automatic cloud list fetch, decoupling multi-drawing browsing, search, pagination, and batch upload (`<= 100 MB`) from the full-bleed CAD workbench. Valid `?docId=<non-empty>`, `?view=workbench`, or `normalizeEmbedOrigin`-validated `http(s)://` `parentOrigin` / iframe embeds route directly to `审阅台` (malformed `parentOrigin`, invalid `view`, or blank `docId` safely fall back to `图纸库`).
- **Zero-Chrome Empty Workbench Shielding (`Boolean(activeDrawing)`):** When `审阅台` has no active drawing, drawing-dependent HUD chrome (left 8-item rail, bottom telemetry/OSnap bar, topbar `布局 / 图层 / 导出`, canvas right-click menu, and CAD shortcuts) is strictly shielded until a drawing loads.
- **Full-Bleed Canvas Priority:** 100% viewport drawing surface (`100vw × 100vh`) with detached translucent floating HUD capsules (`12px` edge gutter) and zero permanent sidebars.
- **Neutral Chrome + Calibrated Amber Focus:** Quiet neutral surfaces paired with pure-neutral topbar selection (`surface-container` + `outline`) and a single calibrated amber focus accent (`#f59e0b` dark / `#fbbf24` gray / `#92400e` text on `#fef3c7` tint with `#d97706` border in light) reserved for active canvas rail/mode tools, OSnap focus, and active annotation cues.
- **Three Polarity-Aware Themes:** Dark (`#111318`, default fallback), Light (`#f8f9fa`), and Eye-Care Gray (`#252a32`) with explicit 3-theme selection (`深色 | 浅色 | 护眼灰`, no `system` option) and automatic ACI 7 black/white inversion on the drawing canvas.
- **Hairline Structural Discipline:** Flat interior surfaces separated by crisp `1px` borders, zero nested cards, zero gradients, zero glow, and zero decorative pills.
- **Two-Weight Technical Typography:** Regular (`400`) and Medium (`500`) weights only, paired with tabular-numerals monospace telemetry (`JetBrains Mono`) so coordinates, zoom percentages, and measurement readouts never jitter.
- **Accessible & Snappy by Construction:** Native `<dialog showModal()>` modals, Reka UI accessible popovers/menus/tabs, roving-tabindex floating toolbars, crisp Remix Icons (`4.8.0`, `Apache-2.0`), and sub-300ms non-bouncing motion.

## Brand & Logo

- **Visual Construction:** Precision crosshair geometric `X` monogram composed of 45° drafting strokes (`#f2f4f8` on dark / `#14171f` on light), subtle drafting construction lines (`#bec7d7`), and a centered **Precision Amber (`#f59e0b`)** snap vertex; paired with a custom 45° chamfered geometric `xCAD` wordmark where lowercase `x` carries the amber `#f59e0b` accent echoing the center snap vertex.
- **Three Standard Forms:**
  1. **Icon Mark (`只显示图形`):** Minimum `20×20px` (HUD) / `32×32px` (App). At small sizes (`<= 24px`, e.g., favicon or collapsed HUD), outer drafting construction lines are hidden automatically to preserve optical crispness while retaining the amber center vertex.
  2. **Wordmark (`只显示文字`):** Minimum height `18px`, 45° chamfered geometry; used in ultra-compact bars, drawing watermarks, and text-only badges.
  3. **Primary Lockup (`图形 + 文字组合`):**
     - **Stacked Equal-Width Lockup:** Splash screens, onboarding empty states, and brand showcases.
     - **Horizontal Compact Capsule Lockup:** Top-left workbench HUD capsule and Drawing Library header.

## Colors

xCAD separates **UI chrome** (monochrome neutral hierarchy + 3 semantic status accents) from **drawing data** (diff channels, multi-sheet tints, and 8 review markup colors including polarity-inverting `contrast`). UI components consume semantic CSS tokens exclusively and never embed raw hex, RGB, or HSL literals.

At runtime, `packages/xcad-web/index.html` and `foundation.css` default to system polarity (`color-scheme: light dark` via `light-dark()`, falling back to Light `#f8f9fa` when `light-dark()` is unavailable), while the YAML frontmatter exposes the flagship Dark CAD palette (`#111318`) as the primary slots alongside `-light` and `-gray` counterparts for design-tool preview fidelity.

### Primary (Achromatic Action Polarity & Precision Amber Focus)
- **Obsidian Chalk Accent — Dark Theme (`accent`):** `#f2f4f8` fill, `#111318` foreground — High-contrast monochrome fill for primary CTA buttons (`+ 添加图纸`, `确认`, `提交`, `应用`) and inverted selected tabs in Dark mode.
- **Drafting Ink Accent — Light Theme (`accent`):** `#14171f` fill, `#ffffff` foreground — Inverted monochrome ink fill for primary buttons in Light mode.
- **Slate Mist Accent — Eye-Care Gray Theme (`accent`):** `#eef1f5` fill, `#1f242c` foreground — Balanced low-glare monochrome fill for long review sessions in Eye-Care Gray mode.
- **Precision Amber Focus (`focus-accent` / `focus-accent-surface` / `focus-accent-border`):**
  - **Dark & Eye-Care Gray:** `#f59e0b` (dark) / `#fbbf24` (gray) foreground with `#f59e0b` border and subtle translucent amber tint (`rgba(245, 158, 11, 0.14)` dark / `0.12` gray) for active rail/mode tools, current OSnap vertex, and active annotation/search focus.
  - **Light Theme (WCAG AA `>= 4.5:1` text / `>= 3:1` border):** `#92400e` active tool text/icon (`6.14:1`) on `#fef3c7` warm tint with `#d97706` border (`3.19:1` on `#ffffff`).

### Secondary (System Status Signals)
- **Telemetry Emerald — Status Success** (`#34d399` dark & gray / `#15803d` light): Healthy server/WebGL diagnostics, live WebSocket collaboration presence dot, approved drawing status (`已通过`), resolved review states (`已解决`), and intact entity anchors.
- **Precision Amber — Status Warning** (`#fbbf24` dark & gray / `#b45309` light): Pending review states (`批注中`, `待处理`), active OSnap indicator, missing companion raster image banner, non-blocking measurement notices, 409 collaborative conflict banner, moved/reshaped annotation drift badges, and server-enforced watermark lock badge.
- **Alert Crimson — Status Danger** (`#f87171` dark & gray / `#b91c1c` light): Destructive actions (`清空`, `删除`), blocking error banners, and missing-entity drift warnings.

### Tertiary (Drawing Data Palettes — Canvas & Legend Swatches Only)
- **Version Diff Channels:** Added (`#4ade80` dark / `#15803d` light / `#5eead4` gray), Removed (`#f87171` dark / `#dc2626` light / `#fb7185` gray), Unchanged (`#8b95a5` dark / `#6b7280` light / `#9ca5b4` gray).
- **Multi-Discipline Overlay Sheet Tints (1–4):** Sheet 1 Cyan-Blue (`#38bdf8` / `#0369a1` / `#56ccf2`), Sheet 2 Amber (`#fbbf24` / `#b45309` / `#f5c249`), Sheet 3 Violet (`#c084fc` / `#7e22ce` / `#c792ea`), Sheet 4 Teal (`#2dd4bf` / `#0f766e` / `#4fd1c5`).
- **Engineering Review Markup Palette (8 Semantic Swatches):** Red (`#f87171` / `#dc2626` / `#fb7185`), Amber (`#fbbf24` / `#d97706` / `#f5c249`), Yellow (`#eab308` / `#ca8a04` / `#facc15`), Emerald (`#34d399` / `#059669` / `#4ade80`), Cyan (`#22d3ee` / `#0891b2` / `#38bdf8`), Blue (`#60a5fa` / `#2563eb` / `#60a5fa`), Violet (`#c084fc` / `#7c3aed` / `#c084fc`), and Polarity-Adaptive Contrast (`#f2f4f8` dark / `#14171f` light / `#eef1f5` gray — automatic ACI 7 white/ink inversion for white paper and light themes).

### Neutral (Three-Theme Surface & Ink Matrix)
- **Canvas Backdrop (`background`):** Deep Obsidian (`#111318` dark), Drafting Paper (`#f8f9fa` light), Eye-Care Slate (`#252a32` gray) — full-bleed viewport and input field recess background.
- **Floating Capsule Surface (`surface`):** Translucent Obsidian (`rgba(24, 27, 34, 0.9)` dark), Frosted White (`rgba(255, 255, 255, 0.92)` light), Translucent Slate (`rgba(45, 51, 61, 0.92)` gray) — detached top/left/bottom capsules paired with `backdrop-filter: blur(12px)`.
- **Recessed Header / Container Surface (`surface-dim` & `surface-container`):** `#14171d` / `#222732` (dark), `#eceff3` (light), `#3c4452` (gray) — table headers, recessed inputs, secondary chips, and list hover containers.
- **Elevated Window Surface (`surface-elevated`):** Elevated Obsidian (`rgba(30, 34, 43, 0.96)` dark), Crisp White (`rgba(255, 255, 255, 0.97)` light), Elevated Slate (`rgba(52, 59, 71, 0.96)` gray) — floating inspector windows, popovers, context menus, tooltips, banners, and modal dialogs paired with `backdrop-filter: blur(16px)`.
- **Interactive Hover Surface (`surface-hover`):** Slate Hover (`#252a35` dark), Mist Hover (`#eceff3` light), Muted Slate Hover (`#3c4452` gray) — subtle hover fills for buttons, list rows, menu items, and subtle badges.
- **Primary Foreground (`foreground`):** Crisp Chalk (`#f2f4f8` dark), Carbon Ink (`#14171f` light), Soft Chalk (`#eef1f5` gray) — primary labels, active icons, and headings.
- **Secondary & Muted Text (`text-secondary` / `text-muted`):** Cool Graphite (`#9aa3b2` / `#8694a8` dark), Muted Slate (`#5c6474` / `#596375` light), Soft Graphite (`#a9b2c1` / `#adb7c7` gray) — captions, inactive rail labels, metadata, placeholders, and disabled/secondary hints (`>= 4.5:1` on `surface-container`).
- **Structural Hairline Border (`border` / `border-subtle` / `outline`):** Hairline Slate (`#2d3340` / `#222732` / `#788296` dark), Technical Rule (`#d8dde6` / `#e4e8ef` / `#697386` light), Mid Slate (`#464f5e` / `#3a4250` / `#94a0b4` gray) — crisp `1px` structural borders, toolbar separators, interior row dividers, and focus/active outlines.
- **Modal Backdrop Scrim (`backdrop-scrim`):** `rgba(17, 19, 24, 0.76)` (dark), `rgba(17, 19, 24, 0.52)` (light), `rgba(17, 19, 24, 0.68)` (gray) with `backdrop-filter: blur(4px)`.
- **High-Contrast Scrollbar (`>= 3:1` WCAG 1.4.11):** Thumb `#6d778a` / Track `#1a1e26` (dark), `#697386` / `#eceff3` (light), `#808b9f` / `#2b313b` (gray).

### Named Rules
- **The Restrained Focus-Accent Rule.** UI surfaces, panels, and borders stay strictly neutral; saturated hues are reserved exclusively for the single calibrated `focus-accent` (amber review/tool focus), system status signals (`success`, `warning`, `danger`), and CAD drawing/review data.
- **The Single Foundation Rule.** All raw color values live exclusively in `packages/xcad-web/src/styles/foundation.css`. Hardcoded hex, `rgb()`, or `hsl()` literals inside `.vue` or `.ts` files fail automated CI compliance tests.
- **The ACI 7 Polarity Rule.** Switching between Light, Dark, and Eye-Care Gray updates `data-theme` and `<meta name="color-scheme">` (Eye-Care Gray uses `color-scheme: dark` with `data-theme="gray"`) and automatically inverts AutoCAD ACI 7 geometry and layer swatches so white/black drafting lines remain legible.

## Typography

**Display / UI Sans Font:** `'NotoSansSC-xCAD', 'Inter', 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, -apple-system, sans-serif` (subsetted SIL OFL CJK slices bundled locally for zero-FOIT Chinese/Latin rendering)
**Technical Mono Font:** `'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Mono', Consolas, monospace`

**Character:** Compact, technical, and whisper-quiet. xCAD uses a tight 5-step pixel scale (`11px` to `16px`) tailored for dense CAD HUD chrome, paired with strictly two font weights (`400` and `500`) and tabular monospace numerals for zero-jitter live engineering telemetry. Note that `foundation.css` defines `--text-*` font sizes and `--weight-*` (`400`/`500`) without dedicated `--leading-*` CSS custom properties; the line-height ratios below (`1.3`–`1.45`) and `0em` letter-spacing document reference rhythm for design tools while components rely on browser/Tailwind defaults (e.g., `leading-tight` on rail labels).

### Hierarchy
- **Title (`text-title`):** Medium (`500`), `16px`, line-height `1.35`. Used exclusively for native modal dialog titles (`导出打印`, `添加图纸`, `清空批注确认`, `清空测量记录确认`) and full-screen overlay titles.
- **Section (`text-section`):** Medium (`500`), `14px`, line-height `1.4`. Used for floating inspector headers (`图层管理`, `批注列表`, `书签管理`), popover headers, and empty-state headings.
- **Body (`text-body`):** Regular (`400`) or Medium (`500` for setting titles), `13px`, line-height `1.45`. Used for descriptive copy, dialog setting labels, review comments, and multi-line notes.
- **Control (`text-control`):** Regular (`400`), Medium (`500`) when active/selected, `12px`, line-height `1.35`. Default root font size across buttons, tabs, inputs, selects, dropdown/context menu items, and layer rows.
- **Meta (`text-meta`):** Regular (`400`), `11px`, line-height `1.3`. Used for bottom telemetry readouts, left rail labels, badges, timestamps, subtle counters, helper captions, and contextual hint pills.
- **Mono Readout (`font-mono tabular-nums`):** Regular (`400`), `11px`–`12px`. Applied to WCS coordinates (`X: 1240.50 Y: 880.25`), zoom percentage (`100%`), primitive/tile counts, revision tags (`V2`), shortcut badges (`F3`), measurement values, and diagnostic versions.

### Named Rules
- **The Two-Weight Ceiling Rule.** Only `400` (`weight-regular`) and `500` (`weight-medium`) are permitted anywhere in the UI. Browser defaults on `<h1>`–`<h6>`, `<strong>`, `<b>`, `<th>`, and `<button>` are reset to `400`, and `600`–`900`/`bold`/`<strong>`/`<b>` are statically banned.
- **The Sentence-Case Rule.** All buttons, labels, headings, tooltips, and status messages use natural sentence case (or concise Chinese terms). `text-transform: uppercase` and all-caps eyebrow labels are forbidden.
- **The Tabular Telemetry Rule.** Every live-updating number (coordinates, zoom, counts, scale multipliers, opacity/angle percentages, measurement readouts) uses `font-variant-numeric: tabular-nums` so capsules never shift horizontally. Mixed Chinese/Latin measurement cards, scale inputs, counters, and ledger readouts use `font-sans tabular-nums` to avoid Windows `Consolas` CJK fallback mismatch, reserving `font-mono tabular-nums` for pure Latin/code telemetry.

## Layout

xCAD uses a **Dual-View Architecture (`图纸库` | `审阅台`)** anchored by a shared **`48px (h-12)` sticky full-bleed frosted top header bar** (`bg-surface-elevated backdrop-blur-md border-b border-border`), while the **Review Workbench** keeps all canvas-side controls as **Detached Floating HUD Capsules** over an edge-to-edge `100vw × 100vh` (`overflow: hidden`) WebGL2 canvas (`<main>`). Spacing is locked to a strict `4px` base unit (`--spacing: 4px`), with `12px` outer HUD gutter on desktop (`8px` on viewports `<= 640px`), and `AppTopbar` dynamically publishes `--xcad-topbar-offset` (`Math.ceil(rect.bottom + 12)px`, `60px` single-row desktop) via `ResizeObserver` for all downstream views, sub-toolbars, panels, and banners.

### View 1: Drawing Library (`图纸库` — Default Initial View)
Default landing workspace (`pt-[var(--xcad-topbar-offset,60px)]`) on standalone `/` and `?view=library` (auto-fetches cloud drawings on mount; valid `?docId=<non-empty>`, `?view=workbench`, or `normalizeEmbedOrigin`-validated `http(s)://` `parentOrigin` / iframe embeds route directly to `审阅台`, while malformed `parentOrigin`, invalid `view`, or blank `docId` safely fall back to `图纸库`):
- **Top Header (`h-12` sticky):** Clickable `xCAD` horizontal lockup (`返回图纸库`), `<nav aria-label="主导航">` view switcher (`图纸库` | `审阅台`, with subtle ready dot & screen-reader `aria-label` when a background drawing is open; zero Left/Right hover tooltips), and `ml-auto` right zone containing the sole topbar primary CTA (`+ 添加图纸`, `bg-accent`, gated on `drawing:upload`), unified **`设置`** (`mode="theme-only"`, `z-[35]` `FloatingPanel` rendering ONLY header + `外观主题` 3-option switcher `深色 | 浅色 | 护眼灰` without subtitle), and `28×28` circular `ReviewerIdentityCapsule` avatar (expanding click hit-box to `36×36px`; showing numeric slot `1..9` in `open` mode or name initial in `bearer` mode; hiding connection dot outside active workbench collab rooms).
- **Single-Row Compact Filter & View Bar:** Omits redundant visible page `<h1>` (`sr-only` heading only) and exposes zero unbuilt status filters or `"待实现"` copy; integrates a `320px` (`w-80`) keyword search input (`2px` `:focus-visible` ring + clear trigger), spinning `aria-busy` refresh control, and pure-neutral `宫格 | 列表` ARIA `tablist` (`ArrowLeft`/`ArrowRight`/`Home`/`End` roving focus).
- **Grid & 7-Column Honest List Views (`打开审阅 / 继续审阅 + ⋯`):**
  - **Grid View (`宫格`, default `12/page`):** `16:10` `object-contain` uncropped CAD thumbnails, `MiddleEllipsisText` titles paired inline on the right with `font-sans tabular-nums` file size (`B / KB / MB / GB`, omitted when unknown), `font-sans tabular-nums` metadata row, mono `V#` version tag, amber `当前审阅` badge on active card, and uniform bottom action bar (`打开审阅` / `继续审阅`, warning `补传` when `missingImages` exist, and right-aligned `⋯`).
  - **List View (`列表`, default `20/page`):** Honest 7-column table (`图纸名称 | 图纸大小 | 版本 | 布局数 | 批注数 | 更新时间 | 操作`) with `1px` hairline row dividers, clickable thumbnail/title opening directly into review, `font-sans tabular-nums` size/counts/timestamps, clean `—` for unknown cloud fields, subtle `surface-container` highlight on the active row, and uniform right-aligned `打开审阅 / 继续审阅 + ⋯` action columns (`0.000px` horizontal spread).
  - **Uniform `⋯` Overflow Popover (`body` Portal, `side="bottom" align="end"`):** Zero naked `×` buttons and zero dead disabled controls; in-session records provide **`清空审阅缓存`** (`RiEraserLine`, with `<Dialog>` confirmation guarding unsaved local measurements, markup reply drafts, or local-only drawings) → **`更新版本`** (`RiUploadCloud2Line`) → hairline divider → danger **`删除图纸`** (`RiDeleteBinLine`, `text-status-danger`, with permanent-deletion `<Dialog>` confirmation); unopened cloud records provide **`更新版本`** → hairline divider → **`删除图纸`**.
- **Upward Stitch Page-Size Listbox & Numbered Pagination:** Left summary (`共 N 份图纸` / `匹配 M / 共 N 份图纸`, `aria-live="polite"`) + `1px` vertical divider + `每页展示` + `body`-portaled upward `role="listbox"` (`12 / 20 / 50 / 100 条/页`, chevron flip, trailing check, first-open async keyboard focus + `ArrowUp`/`ArrowDown`/`Home`/`End`/`Enter`/`Space`/`Escape`, `localStorage` persistence); right `<nav aria-label="图纸分页导航">` with `上一页`, windowed clickable page buttons (`1 2 … N`, pure-neutral `aria-current="page"`), and `下一页`.
- **Instant-Upload & Rollback Modal (`UploadDrawingDialog.vue`):** Native `<dialog>` (`w-[min(576px,calc(100vw-24px))]`) with `+ 添加图纸` (`RiAddLine`) header icon, Stitch dropzone (`44×44` circular `bg-surface-container` cloud badge with amber `RiUploadCloud2Line`, `拖拽图纸到此处，或点击上传` / `支持 DWG / DXF，最大 100 MB`, zero `"待实现"` selects), immediate background upload → XCF conversion → offscreen `320×200` thumbnail generation & server persistence (`PUT /api/v1/drawings/{doc_id}/thumbnail`) inside `待添加图纸：N` spaced rounded queue rows (`bg-surface-dim`, inline amber progress / green `解析完成` / red error, rounded `bg-accent` progress bar), single-item `×` & `取消`/Esc abort + `DELETE /api/v1/drawings/{doc_id}` rollback with zero ghost records, and full-width `bg-surface-dim` footer where `取消` aborts in-flight uploads and rolls back staged drawings while `确认` commits staged drawings and unconditionally returns to `图纸库`. Dropping files onto `图纸库` opens `UploadDrawingDialog` pre-populated and auto-uploading without jumping away from `图纸库`.

### View 2: Review Workbench (`审阅台`) — Spatial Zones, Empty Shielding & Z-Index Stack
0. **Empty-Workbench Chrome Shielding (`!activeDrawing`) & Cold-Load Recovery:**
   - **Strict `Boolean(activeDrawing)` Gate:** Before a drawing is loaded (or after the last in-session drawing is closed/cleared), `审阅台` hides the left 8-item tool rail, bottom telemetry/OSnap bar, and topbar `布局 / 图层 / 导出` (keeping only `设置` in `mode="theme-only"` + circular `ReviewerIdentityCapsule` avatar in topbar right), shields canvas right-click context menu and CAD shortcuts (preserving `Escape` to dismiss `DisplaySettingsPanel` or `error-banner`), and resets all panels, tools, and measure/markup/compare modes when closing the last drawing.
   - **Zero-Flash Cold-Load Indicator:** While a cold `?docId=` fetch is in flight (`isLoadingDrawing && !activeDrawing`), only a centered lightweight `loading-indicator` card (`正在加载图纸…`) renders — never flashing `empty-prompt` or empty drawing toolbars; `404/403` failures surface `error-banner` cleanly above `empty-prompt`.
   - **Unified Onboarding Card (`empty-prompt`):** Displays the stacked `xCAD` lockup, heading `添加 DWG、DXF、DWS 或 DWT 图纸开始审阅`, primary **`+ 添加图纸`** CTA (opening `UploadDrawingDialog`, where selecting files auto-uploads/parses with thumbnails and clicking **`确认`** commits and routes to **`图纸库`**), and secondary **`前往图纸库`** button, while still accepting desktop drag-and-drop directly onto the empty canvas.
1. **Full-Bleed Canvas Stack (`z-0` to `z-[15]`):** Base WebGL2 CAD canvas plus pointer-transparent 2D overlay canvases (search highlights, OSnap reticle, measurement overlay, markup overlay, 2-point registration anchors, diagonal anti-screenshot watermark, dashed selection rectangles, cold-load indicator, and centered empty-state onboarding card).
2. **Sticky Full-Bleed Top Bar (`fixed top-0 inset-x-0 z-40 min-h-12 bg-surface-elevated backdrop-blur-md border-b border-border`, Pure Neutral Active States & Unified `h-8` / `text-control leading-none` Optical Centerline):**
   - **Left (`shrink-0`):** Clickable `xCAD` horizontal lockup (`返回图纸库`) + hairline separator + `<nav aria-label="主导航">` (`图纸库 | 审阅台`, pure-neutral `bg-surface-container text-foreground font-medium` active state with `aria-current="page"`, no hover tooltips).
   - **Center (`flex-1 min-w-0`, active drawing only):** Pure static non-interactive **`文件名 [vN]`** (`MiddleEllipsisText.vue` with `> 22` chars retaining last 10 chars, `leading-[20px] pr-px` descender clearance, and truncation-only `<Tooltip>`, followed at `gap-1.5` by static `[vN]` with `tabular-nums select-none pointer-events-none`; horizontal Model/Layout tablist and default revision dropdown are removed from topbar center, with `?features=compare,revisions` kept strictly opt-in for internal diagnostic regression suites).
   - **Right (`ml-auto shrink-0`):** Flat `<FloatingToolbar :capsule="false">` housing up to 4 equal-spaced (`gap-1.5`, zero separators) pure-neutral 2-char `outline` actions: **`布局`** (`RiLayoutGridLine`), **`图层`** (`RiStackLine`, no inline count badge), **`导出`** (`RiPrinterLine`, gated on `drawing:export`), and **`设置`** (`RiEqualizerLine`, unified label across `图纸库` and `审阅台`, zero system diagnostics disclosure), followed by the `28×28` (`w-7 h-7`, `after:-inset-1` `36×36px` hit target) circular `ReviewerIdentityCapsule` avatar (displaying auto-assigned `1..9` in `open` mode or user initial in `bearer` mode; rendering micro bottom-right connection dot ONLY when inside an active workbench collab room; clicking opens the body-portaled `w-[256px] rounded-lg` read-only `审图身份` card aligned to `top === --xcad-topbar-offset` and `right === 12px` with bidirectional single-slot mutual exclusion against right-hand panels/ledgers).
3. **Secondary Contextual Row & Left Expandable Tool Sub-Panels (`z-[24]`–`z-[36]`):**
   - **Unified Left-Rail Datum & 3-Column Cascade (`--xcad-left-rail-top`, `8px` Horizontal Gap):** `AppLeftToolRail` publishes its top edge as `--xcad-left-rail-top` (`ResizeObserver` + `resize`). All 4 primary left-rail companion panels (`MeasureToolSubPanel` `208px`, `MarkupToolSubPanel` `228px`, `TextSearchPanel` `300px`, and `BookmarkPanel` `300px`) anchor at `left-[90px]` (`8px` right of the `x = 82px` rail right edge; `left-[78px]` on `<= 640px`), and the 2nd-tier **`StampPickerPopover`** (`288px`) cascades at `left-[326px]` (`90 + 228 + 8`), so **Left Rail → Markup Sub-Panel → Stamp Sub-Panel** share exact top-edge collinearity (`top === rail.top`, `0px` delta). Under the unified left-rail single-focus state machine, opening `查找` or `书签` exits conflicting picking/tool modes (`测量` / `批注` / `放大` / 打印框选 / 手动配准), removes `平移` highlight while keeping the underlying canvas in `pan` (`cursor-grab`) draggable mode, and on desktop (`>= 776px`) coexists cleanly with right-hand non-mode inspectors (`图层列表`, `布局列表`, `设置`); closing `查找`/`书签`, pressing `Esc`, or selecting `平移` (`p`) returns highlight to `平移` with zero residual focus ring. On `< 776px`, left and right slots mutually displace each other for zero narrow-screen overlap.
   - **Left Expandable Mode Sub-Panels (`fixed left-[90px] z-[26]`):** **`MeasureToolSubPanel` (`208px`, `2×3` grid, `aria-labelledby="measure-subpanel-title"`, `xcad-scroller` body + sticky `shrink-0 border-t border-border` `测量台账` switch footer)** decouples its 5-tool `role="radiogroup"` (`测量长度 / 测量面积 / 测量坐标 / 测量弧长 / 测量角度` with roving `tabindex` & Arrow navigation; single-segment `测量长度`, polygon-only `测量面积`, and three-point `测量角度` without sub-mode toggles) from the 6th disclosure toggle **`设置比例`** (`RiPercentLine` `%` icon, fixed label `设置比例`, zero corner dot, `aria-expanded` neutral `bg-surface-container border-outline` expanded highlight — opening the scale drawer never steals the active measurement tool's amber highlight or dynamic step hint); inside the 3-row scale drawer (`空间`, `比例 1 : [input]` with `type="text" inputmode="decimal"` committing only on `Enter`/`blur` plus compact flat `重置` button whenever `scale !== 1:1`, and `两点拾取校准`), users manage the sole write entry for drawing scale alongside the default-closed `测量台账` switch with unified `font-sans text-control leading-none tabular-nums` counter; **`MarkupToolSubPanel` (`228px`)** orders its scroller top-to-bottom as `3×4` 12-item grid (`手绘线 / 箭头 / 文字 / 云线 / 图片 / 引线 / 直线 / 矩形 / 椭圆 / 审图 / 图章` + neutral `隐藏/显示` action toggle switching icon and label without selected highlight) → 8 semantic colors & 4 stroke widths (`1 / 2 / 3 / 5`) → optional inline `审图` 5-shape & 3-border controls (persistent across Stage 1, Stage 2, and Stage 3 text editing) → all-11-tool amber dynamic step-hint strip (`markup-step-hint`), pinned above the clean single-row sticky footer (default-closed `批注台账` switch with unified `font-sans text-control leading-none tabular-nums` counter and zero `完成批注` button), omitting header undo/redo buttons while retaining global `Ctrl/Cmd+Z` & `Ctrl/Cmd+Shift+Z` (`Ctrl+Y`) keyboard shortcuts, with anchored `3×2` `StampPickerPopover` (`viewer` read-only disables colors, widths, and all 11 drawing brushes with explicit notice). Both sub-panels use `<h2>` headers and `RiCloseLine` (`×`) close buttons (`关闭测量面板` / `关闭批注面板`) that cleanly exit the active mode and return left-rail selection & canvas tool to **`平移`**.
   - **In-Canvas Measurement Callout Cards (`MeasureCanvasOverlay.vue`) & Selection Capsule (`MeasureSelectionCapsule.vue`, `z-[32]`):** All measurement guidance lives in `MeasureToolSubPanel`'s dynamic step-hint strip, and all live draft (including live `coordinate` cursor `X · Y` preview) & committed measurement metrics render directly inside draggable `font-sans tabular-nums` in-canvas measurement callout cards (`MeasureCanvasOverlay.vue`) using unified plain Chinese + per-item units (`ΔX · ΔY · 角度`, `周长`, `X · Y`, `半径 · 弦长 · 角度`, `补角`, zero terse `P/C/β/rad` letters), prepending an amber **`M1..Mn`** index badge on committed cards with `border-focus-accent-border` for selected/draft cards, half-width/half-height viewport clamping, `touch-none` + separated `pointercancel`/`blur` drag handling, keyboard accessibility (`tabindex="0"`, `role="button"`, `Enter`/`Space` select, `Arrow*` nudge, `Delete`/`Backspace` remove), shallow-watch `requestAnimationFrame` coalescing, and per-theme cached CSS token colors. Clicking any committed measurement card in pan or non-calibration measure mode opens a viewport-clamped floating **`MeasureSelectionCapsule`** above the card (auto-flipping below when near the topbar) with **`M#` | `<测量类型>` | `复制` (`RiFileCopyLine` → `RiCheckLine` `已复制` feedback) | `删除`**, plus `Ctrl/Cmd+C` clipboard copy via `formatMeasurementCopyText` and `Delete`/`Backspace` removal (never auto-opened upon committing a new measurement, strictly mutually exclusive with `MarkupSelectionCapsule`, and smoothly following card drag offsets). Both `MeasureArcBottomBar` and `MarkupContextBottomBar` are retired from `App.vue` so bottom drawing title blocks and the bottom telemetry capsule remain completely unobstructed.
   - **Frameless WYSIWYG Multiline In-Place Callout Editor (`MarkupCanvasOverlay.vue`, `z-[35]`):** When typing `审图`, `引线`, or `文字` annotations, Canvas suppresses duplicate draft text-box drawing (`suppressDraftTextBox: true`) and renders only the Stage-1 region + live 4-edge nearest-boundary leader arrow, while an auto-growing multiline `<textarea>` (`Enter` commits, `Shift+Enter` adds a line and live-updates leader attachment, `Esc` steps `审图` Stage 3 back to Stage 2 preserving the Stage-1 region, empty `文字` cancels cleanly) renders 1:1 in the active markup color token (`all-border`, `bottom-border`, or subtle dashed `no-border` guide) with zero outer popup card and zero white focus ring.
   - **Canvas Selection Action Capsule (`MarkupSelectionCapsule`, `z-[32]`):** Viewport-clamped floating capsule above a selected annotation's screen bounding box (`<类型标签> | 详情/查看照片 | 删除`), supporting pan-mode selection, blue control grip drags, and `Delete`/`Backspace` removal.
   - **Compare Sub-Toolbar (`CompareSubToolbar`) & Top Banners:** Top-center compare mode capsule plus non-blocking top-center banners: missing companion images (`z-[25]`), measurement notice (`z-[32]`), error alert (`z-[35]`), and 409 conflict resolution (`z-[36]`, workbench-only).
4. **Left Floating Vertical Tool Rail (`fixed left-3 top-1/2 -translate-y-1/2 z-20`, active drawing only):**
   - Detached vertical capsule (`rounded-lg`, `max-h-[calc(100dvh-136px)]`, hidden-scrollbar scroll) hosting the 8 core workbench entries in 3 semantic groups: 视图控制 (`全屏`, `全图`, `放大`), 互斥主交互模式 (`平移`, `测量`, `批注`), and 定位与标记 (`查找`, `书签`). **`全屏` is a transient viewport action** (identical to `全图`): omits `aria-pressed` and amber focus highlight, swaps its icon between outward `RiFullscreenLine` (`全屏`) and inward `RiFullscreenExitLine` (`退出全屏`) while keeping the 2-char `全屏` label, and immediately releases focus (`blur()`) on click and on `fullscreenchange` (enter or click/`Esc` exit) so active tool highlight (`平移`) stays undisturbed. Enforces a strict single-focus state machine across `放大`, `平移`, `测量`, `批注`, `查找`, and `书签` (`aria-pressed="true"` on at most one button; opening `查找`/`书签` clears `平移` highlight and exits conflicting modes while keeping canvas pan/zoom active; closing, `Esc`, or clicking `平移`/`p` restores `平移` with zero residual focus outline).
5. **Independent Right-Hand Floating Inspector Panels (`FloatingPanel`, `fixed top-[60px] right-3 z-30`, `DisplaySettingsPanel` at `z-[35]`):**
   - **批注台账 (`MarkupListPanel.vue`, default closed, toggled via `MarkupToolSubPanel` switch):** Streamlined top row (`全部 / 待处理 / 已解决`, foldable advanced `筛选` drawer, and right-aligned `清空`), flat `divide-y divide-border` rows with role-gated per-row delete (`RiDeleteBinLine`), snapshots, site photo thumbnails/lightbox, status workflow transitions, version-drift re-anchoring, and collaborative reply threads.
   - **测量台账 (`MeasureLedgerPanel.vue`, default closed, toggled via `MeasureToolSubPanel` switch):** Header `font-sans text-control leading-none tabular-nums` count + `清空` (guarded by native `<dialog>` `ClearMeasurementsConfirmDialog`) & `×` (no `CSV` export); pure symmetrical **`grid-cols-2`** themed control strip **`[单位 mm ▾] [精度 2位 ▾]`** (`body`-portaled `<Popover>` + ARIA `listbox` with full keyboard nav & isolated `Esc` dismissal; zero 3rd scale button, retiring `MeasureCalibrationDialog` and top `measure-unit-equivalents` strip); empty state `暂无测量记录，请在画布拾取测量点`; and flat `divide-y divide-border` `M1..Mn` `font-sans tabular-nums` rows where every row header displays read-only **`空间 · 比例`** (`模型空间 · 1:1`, `模型空间 · 1:150`, `图纸空间 · 1:1`, `视口 #1 · 1:100`) right after `M# [类型]`, every metric renders on its own dedicated single line (`primaryLines` / `secondaryLines`, zero `break-all`, zero duplicate `模型空间` 3rd line on `coordinate`), selected rows highlight with `bg-focus-accent-surface` + `aria-current="true"`, and per-row copy outputs `formatMeasurementCopyText(item, index + 1)`.
   - **画布右键快捷菜单 (`CanvasContextMenu.vue`, unified with `XCadSDK`):** In idle `平移` mode on an active drawing, right-click opens a compact `min-w-[144px]` 2-item menu (`测量` | `批注`); right-click in `放大` (`zoom-window`), `测量`, or `批注` never opens the menu—canceling/committing active drafts or exiting directly back to `平移`.
   - **布局列表 (`LayoutPanel.vue`):** Top-right `FloatingPanel` (`RiLayoutGridLine` + `<Badge mono>` count) with `<ScrollArea>` + `role="listbox"` (`aria-label="模型与布局选择"`), full ArrowUp, ArrowDown, Home, End, Enter, and Space roving keyboard navigation, active `bg-surface-container border-outline` row with amber `RiCheckLine` (`text-focus-accent`), integrated into single-slot right-panel mutual exclusion and measure/markup ledger restoration.
   - **图层列表 (`LayerPanel.vue`):** Visible/total counter (`10/10`), `全显 / 全隐` batch actions, pinned clearable `<Input>` filter (`#prefix` `RiSearchLine` + `24×24px` `RiCloseCircleLine` clear button) outside `<ScrollArea>` with mount/open auto-focus (`!suppressOpenFocus`), two-stage `Esc` (clears non-empty filter while retaining focus, closes when empty), automatic `filterKeyword` reset on close, and per-layer visibility toggles (unbuilt Xref placeholder tab removed).
   - **捕捉设置 (Bottom-Anchored Upward `<Popover>`, `rounded-lg`, 100% `font-sans tabular-nums`):** Hosted solely by the simplified bottom-center `SnapControlCapsule` (crosshair icon + optional hollow warning square for `0/7` empty mask + pure **`捕捉`** label + optional `font-sans` `基准 ×` clear pill + upward chevron; `F3`/`Shift+F3` shortcuts and full `aria-label` preserved; decoupled from right/left floating inspector mutual exclusion). Global single switch defaults to ON (`enabled: true`, persisted across reloads in `localStorage['xcad-osnap-settings-v1']`, never auto-mutated across `平移 / 测量 / 批注` switches) with unified Amber focus highlight (`bg-focus-accent-surface border-focus-accent-border text-focus-accent font-medium`, zero armed-calm dot, `0.0 px` ON/OFF width stability) and live canvas reticles across `平移` (non-dragging), `测量`, and `批注` (pausing only during active pan drag, `zoom-window`, or print crop). Header holds only the crosshair icon, `捕捉设置` (`text-section font-medium`), and `×` close button. Strictly houses 3 constant-height core controls with zero dynamic banners, zero static tutorials, zero subheaders, and zero `.font-mono`: (1) single-line **`对象捕捉`** monochrome `accent` switch, (2) **`捕捉模式`** (`全选 / 清空` + unified `2×4` geometric reticle tile grid with amber active state and 2D keyboard roving), and (3) full-width single-column **`捕捉半径`** (`6–24 px`) slider with click/dblclick `12 px` reset; canvas snap tooltip labels remain unconditionally enabled during active picking (`showTooltip = true`).
   - **Canvas Stage Cursor Boundary Isolation & Frame-Coalesced Telemetry:** Both `<main>` and `<canvas>` bind a single reactive stage cursor (`cursor-default` on empty workbench, `cursor-grab` in Pan idle, explicit JS `isCanvasPanning` → `cursor-grabbing` on left/middle pan drag with zero `:active` CSS pseudo-class flicker, `cursor-crosshair` in Measure/Markup/Zoom-window/Crop/Registration). Floating overlays inside `<main>` isolate cursors explicitly (`two-point-scale-popover` `cursor-default`, callout cards `cursor-move`, split curtain `cursor-ew-resize`), while external floating chrome/panels live outside `<main>` and never inherit stage cursors. High-frequency `pointermove` telemetry uses leading + trailing `requestAnimationFrame` coalescing, `hoverMeasureSpace` value deduplication, and lazy `:title` binding on short bottom coordinates (`<= 12` chars unless hovered).
   - **查找定位 (`TextSearchPanel.vue`):** Amber `text-focus-accent` header icon with streamlined case-insensitive keyword search using clearable `<Input>` (`24×24px` Remix clear button, native `type="search"` blue `×` hidden) pinned outside `<ScrollArea>` (no header count badge, prev/next buttons, or `Aa` toggle), mount/reopen auto-focus (`!suppressOpenFocus`), two-stage `Esc`, `Enter`/`Shift+Enter` result stepping, conditional result list (entity/layer & space context), and one-click `定位`.
   - **设置 (`DisplaySettingsPanel.vue`, `mode="full" | "theme-only"`, `z-[35]`):** Standard `300px` `FloatingPanel` with amber `RiEqualizerLine` (`text-focus-accent`), uniform `px-3` padding, `font-sans text-control font-medium text-foreground` (`12px`) primary labels, and zero sliders, zero static subtitles, and zero diagnostics disclosure. Unified **`外观主题`** 3-option `radiogroup` switcher (`深色 | 浅色 | 护眼灰`, no `system` option; legacy `system` falls back to `dark`); `mode="theme-only"` in `图纸库` and empty `审阅台` (`!activeDrawing`) displays only the header and theme switcher, while `mode="full"` (active only when `activeView === 'workbench' && Boolean(activeDrawing)`) presents 4 `divide-y divide-border-subtle` groups: `外观主题`, 4 full-row `<label>` switches (`显示线宽`, `显示图纸文字`, `显示小地图导航`, `显示坐标轴图标`), `视图旋转` (`0° | 90° | 180° | 270°` `radiogroup`, per-`docId` isolated), and single-row `防截屏动态水印` (fixed `-28° / 16%` defaults with dynamic `measureText` anti-overlap column spacing + `> 24` codepoint middle-ellipsized `{docTitle}`, showing compact `RiLockLine` note only when `watermarkEnforced === true`). Persists `showLineweight`, `showMinimap`, `showUcsIcon` in `localStorage['xcad-display-settings-v1']` (`showText` resets safely to `true` on reload), and lights a `6×6px` amber override dot (`bg-focus-accent`) on topbar `设置` when `!showText || viewRotationDeg !== 0`.
   - **书签 (`BookmarkPanel.vue`) / 版本对比:** Streamlined left-rail bookmark drawer (`text-focus-accent` header icon, `py-2` input bar, no header numeric count badge or `当前布局` row) pairing clearable single-row title `<Input>` (mount/open auto-focus, two-stage `Esc`, draft & rename reset on close) + **`创建`** CTA, inline rename auto-focus + select-all with isolated `Esc` & focus restoration, deduplicated row actions (removed redundant jump icon since clicking the row jumps directly), and concise **`暂无书签`** empty state (`w-[min(300px,calc(100vw-24px))]`) alongside native `<dialog>` modals (`420px`–`780px`).
6. **Bottom Floating Elements (`z-20`, active drawing only):**
   - **Bottom-Center Telemetry Row (`bottom-3 left-1/2 -translate-x-1/2`):** Zero-jitter fixed-width telemetry capsule (`font-sans text-control tabular-nums`) ordered left-to-right as **`布局 [fixed-width MiddleEllipsisText] | 坐标 X [12.5ch right] · Y [12.5ch right] | 缩放比例 [8.5ch right, >=10000% compact scientific e.g. 7.13e4%] | 图元数量 [9.5ch right] | 瓦片数量 [7ch right]`** paired with the simplified **`捕捉`** capsule (`SnapControlCapsule`).
   - **Bottom-Right (`right-3 bottom-3`):** Detached `4:3` interactive `MinimapOverlay` (`192×144px` desktop; `136px` wide at `bottom-[50px]` on `<= 640px`).

### Responsive Adaptation
- **Compact Desktop / Tablet (`< 1200px`):** Secondary topbar action text labels hide (`max-[1200px]:hidden`) while keeping accessible `aria-label` names, crisp icons, mono counter readouts, and ample center space; center filename container scales smoothly via `min-w-[72px] xl:min-w-[120px] max-w-[240px] lg:max-w-[340px] xl:max-w-[460px] 2xl:max-w-[580px]`, while the `h-8` layout `tablist` keeps `min-w-[84px] max-[480px]:min-w-0 px-0.5`.
- **Narrow Split (`<= 860px`):** Center drawing filename + layout switcher wraps cleanly onto row 2 (`max-[860px]:order-3 max-[860px]:basis-full`) while `ResizeObserver` updates `--xcad-topbar-offset` so downstream views, sub-toolbars, and floating panels stay collision-free.
- **Compact / Mobile (`<= 640px`):** Topbar horizontal padding tightens to `px-2.5`, reviewer role badge hides alongside name; vertical rail buttons compact from `60×48px` to `56×44px`; telemetry capsule keeps coordinates, OSnap badge, and zoom `%` while hiding layout/primitive/tile segments.

### View 3: Single-File SDK Integration Mode (`XCadSDK.js` — Stitch Screen #16)
For stateless third-party host systems embedding the zero-framework single-file UMD bundle (`/statics/XCadSDK.js`, `0` external network requests, `< 650 KiB` raw / `< 220 KiB` gzip), `@xcad/sdk` mounts an isolated full-bleed `.xcad-sdk-stage` canvas with **no top application bar** and 100% `.xcad-sdk-stage`-prefixed CSS custom properties mirroring `foundation.css` across Dark, Light (`[data-xcad-theme="light"]`), and Eye-Care Gray (`[data-xcad-theme="gray"]`) using inline Apache-2.0 Remix Icon SVG paths:
- **Left Floating Vertical Tool Rail (`left: 16px`, `top: 50%`, `width: 62px`, `rounded-lg`):** Fixed 7 vertical icon+label (`18px` SVG + `11px` label) entries in 3 hairline-divided groups (zero built-in `save` / `tools` groups; programmatic `sdk.searchText()` & `sdk.screenshot()` remain available to hosts): 视图控制 (`全屏` transient viewport action swapping `fullscreen` ↔ `fullscreenExit` icon and `全屏` ↔ `退出全屏` tooltip/aria-label with zero `.is-active` highlight and immediate focus blur on enter & click/`Esc` exit, `全图` `RiAspectRatioLine`, `放大`) | 交互与审阅 (`平移` default amber active, `测量`, `批注`) | 外观 (`外观` 1-click cycling `dark → light → gray` with dynamic `RiContrastLine` / `RiSunLine` / `RiMoonLine` icon without stealing active tool highlight; the sole intentional left-rail difference from standalone `@xcad/web`'s 8-item rail which replaces group 3 with `查找 / 书签`). `isHideToolbar: true` mounts `0` HUD nodes.
- **Top-Right Unified 2-Button Capsule (`top: 16px; right: 16px`):** Single floating capsule housing **`布局`** (`16×16` SVG) | `1px` divider | **`图层`** (`16×16` SVG), opening mutually exclusive panels at `top: 68px; right: 16px`: **`布局列表 (N)`** (`256px`, `role="listbox"`, amber `✓` on active row emitting `changeLayout`) and **`图层列表 (N)`** (`288px`, `全显 / 全隐` + instant filter + color swatch + eye toggle emitting `switchLayer`).
- **Collinear Left-Rail Companion Sub-Panels (`left: 86px`, NO Ledger Switches) & Canvas Context Menu:** Dynamically aligned to `.xcad-sdk-left-rail`'s top edge (`8px` gap) using verbatim `@remixicon/vue@4.8.0` inline SVG paths (enforced by `sdk-web-icon-parity.test.ts`, including `copy` `RiFileCopyLine` and `measureScale` `RiPercentLine`) plus `.xcad-sdk-stage`-scoped cross-OS resets hiding native `type="search"` cancel buttons and `type="number"` spinbuttons: `208px` **`测量`** (5-tool `role="radiogroup"` `测量长度` `RiArrowLeftRightLine` / `测量面积` polygon-only / `测量坐标` / `测量弧长` / `测量角度` decoupled from the 6th `setProportion` disclosure toggle with `RiPercentLine`, fixed `设置比例` label, zero corner dot, `aria-expanded` neutral `.is-expanded` styling preserving active tool amber `.is-active` & step hint, `×` close-to-pan header, `type="text" inputmode="decimal"` `1 : N` scale input committing only on `Enter`/`blur`/Apply with live committed-card recalculation & per-layout/per-file isolation, unified plain Chinese + units live/committed canvas callout cards including live `coordinate` preview with amber `M1..Mn` indices, and `M# | 类型 | 复制 | 删除` selection capsule with `copy`→`check` feedback & `Ctrl/Cmd+C`, zero bottom arc bar or bottom toast) and `228px` **`批注`** (`3×4` 12-item grid: 11 core tools + neutral `隐藏/显示` toggle with zero extended shapes in HUD while `sdk.annotations.show()` renders all 17 `MarkupKind`s; `RiEdit2Line` header icon & `×` close-to-pan header; opens with remembered brush tool active, defaulting to `手绘线` `freehand`; 8 borderless `14×14px` `6px`-radius semantic colors with `1px` border only on polarity-inverting `contrast` + `1/2/3/5px` stroke widths below grid and above hint; inline `审图` 5-shape & 3-border controls; dynamic step hint aligned with `@xcad/web`; zero `完成批注` footer button; collinear 3rd-column `3×2` `图章` picker at `left: 322px`; `RiImage2Line` photo-pin `查看照片` capsule; and frameless in-place auto-growing multiline `<textarea>` editor when host `textHooks` / `reviewHooks` are not registered), paired with stage-level `.xcad-sdk-stage` `grab`/`grabbing`/`crosshair` cursors (explicit `cursor:default` isolation on all floating HUD overlays), unified default-enabled 5-mode precision OSnap across Pan (non-dragging), Measure, and Annotation (`F3` toggle, pausing only during active pan drag or `zoom-window`), and `.xcad-sdk-ctx-menu` 2-item canvas right-click menu (`测量` | `批注`, respecting host `toolbarHideItems` / `isHideToolbar`) in idle `pan` mode with unified right-click exit-to-pan in `zoom-window`, `measures`, and `annotations`.

## Elevation & Depth

xCAD follows a **Strict Floating-Only Elevation** model. Inside any panel, dialog, or menu, surfaces are completely flat and divided by `1px` `border` hairlines—never nested cards or interior drop shadows. Depth is reserved solely for detached HUD layers hovering over the CAD canvas, achieved through subtle frosted translucency (`backdrop-blur-md` / `backdrop-blur-lg`), a crisp `1px` structural border, and a 2-tier ambient drop shadow.

### Shadow Vocabulary
- **Capsule Shadow (`--shadow-capsule`):** `0 6px 20px -6px rgba(0, 0, 0, 0.42)` (dark) / `rgba(0, 0, 0, 0.18)` (light) / `rgba(0, 0, 0, 0.34)` (gray). Used on detached HUD capsules, horizontal/vertical toolbars, contextual sub-toolbars, tooltips, hint pills, non-blocking notices, and the 4:3 minimap.
- **Window Shadow (`--shadow-window`):** `0 12px 32px -10px rgba(0, 0, 0, 0.56)` (dark) / `rgba(0, 0, 0, 0.26)` (light) / `rgba(0, 0, 0, 0.46)` (gray). Used on top-layer floating inspector panels (`FloatingPanel`), popovers, context menus, native `<dialog>` modals, empty-state card, drop overlay, and critical error/conflict banners.
- **Modal Backdrop Scrim (`--backdrop-scrim`):** `rgba(17, 19, 24, 0.76)` (dark) / `rgba(17, 19, 24, 0.52)` (light) / `rgba(17, 19, 24, 0.68)` (gray) with `backdrop-filter: blur(4px)` on `dialog::backdrop`.

### Motion Grammar
- **Fast & Crisp (`--transition-fast: 140ms ease-out`, Tailwind `duration-150 ease-out`):** Color, background, opacity, and chevron rotation transitions complete within `140ms–150ms` using `ease-out` with zero bounce or spring overshoot.
- **Tactile Press Feedback:** Buttons apply `active:scale-[0.98]` (disabled under `prefers-reduced-motion: reduce`).
- **Reduced Motion Compliance:** `@media (prefers-reduced-motion: reduce)` selectively disables spatial `transform`/`scale` press feedback and keyframe animations while preserving crisp, non-spatial color/opacity state feedback.

### Named Rules
- **The Floating-Only Shadow Rule.** Shadows appear exclusively on detached floating HUD elements over the canvas. Rows, buttons inside toolbars, list items, and form sections carry zero box-shadow.
- **The Sub-300ms Motion Rule.** Every CSS transition and animation across the codebase must remain strictly under `300ms` with no spring/bounce curves (statically verified by `ui-compliance.test.ts`).
- **The Zero-Nested-Card Rule.** Never place bordered or shaded cards inside a `FloatingPanel`, `Popover`, or `Dialog`; separate internal sections and list rows with `1px` `border` hairlines (`divide-y divide-border`). *(Whitelisted Stitch exception: `UploadDrawingDialog.vue` uses spaced `bg-surface-dim` rounded-md queue item rows with a `rounded-full` progress bar matching Stitch screen `添加图纸弹窗`.)*

## Shapes

xCAD enforces a **3-Step Discrete Radius Scale**—no raw pixel radii in components and no decorative `9999px` pill corners anywhere. Concentric radii step cleanly from inner controls (`6px`) to floating capsules (`8px`) to floating windows and dialogs (`12px`).

- **Small (`--radius-sm`: `6px`):** Compact buttons, icon buttons, rail items, inputs, native selects, badges, toggle-group items, tab triggers, tooltips, color swatch frames, and contextual hint chips.
- **Medium (`--radius-md`: `8px`):** Detached horizontal floating toolbars, top-right capsule buttons, drawing tab strip, contextual sub-toolbars, bottom telemetry and OSnap capsules, popovers, context menus, alert banners, and the `4:3` minimap frame.
- **Large (`--radius-lg`: `12px`):** Floating inspector windows (`FloatingPanel`), left vertical tool rail capsule, native `<dialog>` modals, empty-state onboarding capsule, and full-viewport drag-and-drop frame.

### Named Rules
- **The 3-Radius Concentric Rule.** Inner interactive controls always use `6px` (`radius-sm`), detached single-row capsules use `8px` (`radius-md`), and multi-row floating windows or modals use `12px` (`radius-lg`). Decorative `9999px` pill radii are disallowed.
- **The Standalone Icon Rule.** Remix Icons render directly next to or above labels in `currentColor` (`13px`–`18px`) without decorative circular or rounded-square icon tiles behind them. *(Whitelisted Stitch exception: `UploadDrawingDialog.vue`'s dropzone renders a single `44×44` circular `bg-surface-container` badge behind its amber `RiUploadCloud2Line` emblem.)*

## Components

All UI primitives live under `packages/xcad-web/src/components/ui/` (16 primitive directories: `badge`, `button`, `context-menu`, `dialog`, `dropdown-menu`, `floating-panel`, `input`, `popover`, `scroll-area`, `select`, `slider`, `switch`, `tabs`, `toggle-group`, `toolbar`, `tooltip`) alongside 24 CAD domain components in `packages/xcad-web/src/components/`, composing Tailwind v4 semantic utilities, Reka UI accessibility primitives, and `class-variance-authority` variants.

### Buttons (`Button.vue`, `IconButton.vue`)
Tactile, compact technical controls with clear monochrome polarity inversion on active/pressed states.
- **Shape:** `6px` (`radius-sm`) for standard/inline/rail buttons; `8px` (`radius-md`) for `capsule` variant.
- **Sizes:** `sm` (`min-h-7 px-2 py-1 text-meta`), `md` (`min-h-7 px-2.5 py-1 text-control`), `lg` (`min-h-8 px-3.5 py-1.5 text-control`), `icon` (`min-w-7 min-h-7 p-0`), `rail` (`60×48px` vertical icon+label stack; `56×44px` on `<= 640px`).
- **Variants:**
  - `primary`: Solid `accent` fill, `accent-foreground` text, `weight-medium`, `hover:opacity-90`.
  - `ghost`: Transparent resting surface, `foreground` text (`text-secondary` with `activeTone="neutral"`), `hover:bg-surface-hover`; flips to `accent`/`accent-foreground` (`activeTone="accent"`), `focus-accent-surface` (`activeTone="focus"`), or pure-neutral `bg-surface-container text-foreground font-medium` (`activeTone="neutral"`).
  - `subtle`: Quiet `text-secondary` resting state for panel header actions (`全显`, `全隐`, `全选`, `清空`) and close icons (`IconButton` default).
  - `capsule`: Standalone floating HUD trigger (`bg-surface backdrop-blur-md border-border rounded-md shadow-capsule`).
  - `outline`: `1px` `border` hairline over transparent or `surface` background (`activeTone="neutral"` rests at `border-border bg-surface text-text-secondary hover:bg-surface-container hover:text-foreground` and activates at `border-outline bg-surface-container text-foreground font-medium` for topbar actions).
  - `danger`: `1px` `status-danger` border and text for destructive actions.
  - `rail`: Vertical stack (`18px` Remix Icon + `11px` single-line label) inside the left tool rail.
- **States:** `active:scale-[0.98]`, `disabled:opacity-45`, clear `2px solid focus-accent-border` `:focus-visible` keyboard outline (`outline-offset: 2px`) decoupled from text inputs.

### Badges (`Badge.vue`)
Quiet, non-decorative status indicators and tabular numeric counters.
- **Shape:** `6px` (`radius-sm`), `text-meta` (`11px`), `weight-regular` (`weight-medium` on `accent`). Optional `mono` prop adds `font-mono tabular-nums`.
- **Variants:** `neutral` (borderless `text-secondary` count), `subtle` (`bg-surface-hover border-border text-foreground`), `accent` (`bg-accent text-accent-foreground`), `success` / `warning` / `danger` (`1px` semantic border + matching semantic text on transparent fill).

### Inputs, Selects, Switches & Sliders (`Input.vue`, `Select.vue`, `Switch.vue`, `Slider.vue`)
Recessed technical form controls aligned to `30px` compact height.
- **Input & Select:** `min-h-[30px]`, `px-2 py-1`, `1px` `border`, `6px` (`radius-sm`), unified `bg-surface-container text-foreground placeholder:text-text-muted` (`<Select>` `<option>` uses `bg-surface-elevated text-foreground`), `text-control`, with `1px` `focus-accent-border` precision amber focus border (`outline: none`). Optional `numeric` prop enforces `font-sans tabular-nums`. `foundation.css` globally hides native `type="search"` cancel buttons and cross-OS `type="number"` spinbuttons; `Input.vue` supports an optional `#prefix` slot and `clearable` (`w-6 h-6` `24×24px` `RiCloseCircleLine` button that clears and restores input focus).
- **Switch:** Native `<input type="checkbox" role="switch">` paired with a custom `34×20px` track using amber keyboard focus (`peer-focus-visible:outline-focus-accent-border`).
- **Slider:** Native `<input type="range">` (`120px` default width or full-width inside popovers), emitting live input and pointer-release `commit` events paired with a right-aligned `font-sans tabular-nums` readout.

### Segmented Controls & Tabs (`ToggleGroup`, `Tabs`)
Compact single-border mode switchers (`深色 | 浅色 | 护眼灰`, `0° | 90° | 180° | 270°`, `图纸对比 | 多图叠加`).
- **Container:** `role="radiogroup"` (`ToggleGroup`) with `1px` `border`, `2px` (`p-0.5`) padding, `6px` (`radius-sm`), transparent background, and `ArrowLeft / ArrowRight / ArrowUp / ArrowDown / Home / End` roving selection + focus movement.
- **Item:** `role="radio"` (`:aria-checked`, roving `tabindex="0|-1"`), `min-h-[26px]`, `px-2.5 py-1`, `text-control`, `text-secondary` resting, `hover:bg-surface-hover hover:text-foreground`, active flips to `bg-accent text-accent-foreground font-medium`.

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
Accessible blocking dialogs built on native `<dialog showModal()>`: `UploadDrawingDialog` (`w-[min(576px,calc(100vw-24px))]`, `+ 添加图纸` `RiAddLine` header icon, `44×44` circular `bg-surface-container` cloud badge, `支持 DWG / DXF，最大 100 MB`, `待添加图纸：N` spaced rounded queue rows with inline status & rounded progress bar, instant background upload + thumbnail persistence + `DELETE` rollback on `×`/`取消`/Esc, and `bg-surface-dim` footer `取消 / 确认` returning to `图纸库`), `PrintExportDialog`, and the `DrawingLibraryView` unsaved-cache confirmation dialog wrap `Dialog.vue`, while `ClearMarkupsConfirmDialog` and `ClearMeasurementsConfirmDialog` render standalone native `<dialog>` destructive confirmations (`font-sans tabular-nums`, `Esc` cancel) directly (`MeasureCalibrationDialog` is retired).
- **Container:** Default `w-[min(440px,calc(100vw-24px))]` (`Dialog.vue`), wide preview override `w-[min(780px,calc(100vw-24px))] max-h-[calc(100dvh-28px)]` (`PrintExportDialog`), compact destructive confirm `w-[min(420px,calc(100vw-24px))]` (`ClearMarkupsConfirmDialog`, `ClearMeasurementsConfirmDialog`); `bg-surface-elevated border-border rounded-lg shadow-window`, `overscroll-behavior: contain`, `::backdrop` scrim (`rgba(17, 19, 24, 0.76)` dark / `rgba(17, 19, 24, 0.52)` light / `rgba(17, 19, 24, 0.68)` gray + `blur(4px)`).
- **Structure:** Header (`px-4 py-3 border-b border-border`, `text-title font-medium` + native `<form method="dialog">` close button) followed by flat `px-4 py-3 border-b border-border` setting rows.

### Popovers, Context Menus & Tooltips (`Popover`, `ContextMenu`, `DropdownMenu`, `Tooltip`)
- **Popover / Context Menu:** Reka UI anchored surfaces (`bg-surface-elevated backdrop-blur-lg border-border rounded-md shadow-window`), `min-w-[180px]` (popover) / `min-w-[176px]` (menu), `min-h-[30px]` menu items with `hover/data-[highlighted]:bg-surface-hover`, `Esc` dismissal, and safe focus restoration.
- **Tooltip:** `250ms` delay, `px-2 py-1`, `bg-surface-elevated border-border rounded-sm shadow-capsule text-meta`.

### Signature CAD Workbench Components
- **Drawing Library Workspace (`DrawingLibraryView.vue`):** Default `/` multi-drawing view featuring single-row neutral search/refresh/`宫格 | 列表` toolbar, `16:10` `object-contain` Grid cards (with inline `font-sans tabular-nums` file size on the title row) and honest 7-column List table (`图纸名称 | 图纸大小 | 版本 | 布局数 | 批注数 | 更新时间 | 操作`), uniform `打开审阅 / 继续审阅 + ⋯` action columns (`0.000px` spread; `body`-portaled `Popover` with `清空审阅缓存` (`RiEraserLine`) + unsaved-state `<Dialog>` guard on in-session items, `更新版本` (`RiUploadCloud2Line`) opening `UploadDrawingDialog` in single-CAD revision-update mode with `DELETE /revisions/{rev_id}` rollback & deferred thumbnail persistence, hairline divider, and danger `删除图纸` (`RiDeleteBinLine`) with permanent-deletion `<Dialog>` confirmation), upward `body`-portaled Stitch Page-Size Listbox (`12 / 20 / 50 / 100 条/页`, first-open async keyboard focus), windowed `<nav aria-label="图纸分页导航">`, and drag-drop handoff to `UploadDrawingDialog`.
- **Middle-Ellipsis Filename Renderer (`MiddleEllipsisText.vue`):** Shared CAD filename component reused across `AppTopbar`, Grid cards, and List rows; preserves the trailing `10` characters for filenames `> 22` chars with `leading-[20px] pr-px` descender clearance and a `ResizeObserver`-gated single custom `<Tooltip>` (`:disabled="!isTruncated"`, zero native `title`).
- **Display Settings Panel (`DisplaySettingsPanel.vue`):** Standard `300px` top-right `FloatingPanel` (`z-[35]`, amber `RiEqualizerLine` icon, `px-3` padding, `12px` primary labels, zero sliders/subtitles/diagnostics) with `mode="full" | "theme-only"`; renders the simplified **`外观主题`** 3-option `radiogroup` (`深色 | 浅色 | 护眼灰`) in `图纸库` and empty `审阅台` (`!activeDrawing`), expanding in active `审阅台` (`mode="full"`) to 4 hairline-divided groups (`外观主题`, 4 full-row `<label>` display switches, per-`docId` `视图旋转` `0°/90°/180°/270°` `radiogroup`, and constant-height `防截屏动态水印` with enforced-only `RiLockLine` note), persisting `showLineweight/showMinimap/showUcsIcon` in `localStorage['xcad-display-settings-v1']` and signaling `!showText || viewRotationDeg !== 0` via a `6×6px` amber micro-dot on topbar `设置`.
- **Left Mode Sub-Panels, 3-Column Datum & In-Place WYSIWYG Editor (`MeasureToolSubPanel.vue`, `MeasureCanvasOverlay.vue`, `MeasureSelectionCapsule.vue`, `MarkupToolSubPanel.vue`, `StampPickerPopover.vue`, `MarkupCanvasOverlay.vue`, `MarkupSelectionCapsule.vue`, `CompareSubToolbar.vue`):** Left-rail companion panels (`MeasureToolSubPanel`, `MarkupToolSubPanel`, `TextSearchPanel`, `BookmarkPanel` at `left-[90px]`) and 2nd-tier `StampPickerPopover` (`left-[326px]`) share `--xcad-left-rail-top` (`0px` delta) with `8px` horizontal gaps; both mode sub-panels use `RiCloseLine` (`×`) close buttons returning to `平移` and unified `font-sans text-control leading-none tabular-nums` ledger counters; `MeasureToolSubPanel` (5-tool `radiogroup` decoupled from the 6th `%` `设置比例` disclosure toggle without corner dot, `type="text" inputmode="decimal"` `Enter`/`blur`-committed scale input with non-`1:1` `重置` button, and sticky `测量台账` footer) pairs with live & committed `font-sans tabular-nums` in-canvas plain-Chinese measurement callout cards (`MeasureCanvasOverlay`, amber `M1..Mn` prefix, live `coordinate` preview, half-width clamping, keyboard/touch a11y, zero bottom measurement bar) and `MeasureSelectionCapsule` (`M# | 类型 | 复制 | 删除` + `Ctrl/Cmd+C` + `Delete`/`Backspace`); `MarkupToolSubPanel` orders `3×4` grid (with neutral `隐藏/显示` action toggle) → 8 colors & 4 stroke widths → optional inline `审图` 5-shape/3-border options → all-11-tool dynamic step hints above its single-row sticky `批注台账` switch footer (zero `完成批注` button) with `viewer` read-only guards (zero bottom markup bar); `MarkupCanvasOverlay` renders a frameless 1:1 markup-colored multiline `<textarea>` with live 4-edge leader tracking; `photo-pin` composer/lightbox use `shadow-window` and native `<Dialog>`.
- **Bottom Telemetry + OSnap Row (`App.vue`, `SnapControlCapsule.vue`):** Active-drawing-only twin detached bottom-center capsules pairing real-time tabular WCS coordinates, space indicator, active OSnap kind (amber), zoom `%`, layout name, and primitive count with a quick `F3` OSnap toggle and upward popover configuring all 7 snap modes + `6–24 px` aperture slider.
- **4:3 Interactive Minimap (`MinimapOverlay.vue`):** Bottom-right detached `192×144px` (`aspect-[4/3]`) capsule (`rounded-md shadow-capsule`) overlaying a live `accent`-stroked viewport rectangle (`14%` fill / `95%` stroke) over the drawing thumbnail with direct drag-to-pan navigation synchronized with `viewRotationDeg` (`0° / 90° / 180° / 270°`).
- **Reviewer Identity Control (`ReviewerIdentityCapsule.vue`):** Controlled dual-mode read-only identity card (`~86px` height, zero inputs/radios/apply CTA/`sessionId` footer/`演示模式` badge). Top-right `28×28` (`w-7 h-7`) circular avatar (`bg-surface-container border-border`, active open state `border-outline bg-surface-hover ring-1 ring-outline`, `after:-inset-1` invisible `36×36px` hit box) showing multi-tab auto-assigned `1..9` (`demo-identity-slot.ts` via `sessionStorage` + `localStorage` heartbeat leases) in `open` mode or `userName` initial in `bearer` mode. Bottom-right status dot (`status-success` / `status-warning`) and header pill (`● N 在线` / `● 重连中…`, `font-sans tabular-nums`) render ONLY when `inCollabRoom === true` (omitted in `图纸库` and empty `审阅台`, zero false `"未连接"` warnings). Body-portaled (`portal-to="body"`, `w-[256px] rounded-lg`, `aria-labelledby="reviewer-identity-title"`) dynamically anchored via `sideOffset` & `alignOffset` to `top === --xcad-topbar-offset` (`60px` desktop) and `right === 12px`, mutually exclusive with all right-hand panels (`设置 / 布局 / 图层 / 台账`); `bearer` mode displays optional enterprise `roleLabel` `<Badge variant="subtle">` only when non-empty.

## Do's and Don'ts

### Do:
- **Do** consume semantic tokens from `packages/xcad-web/src/styles/foundation.css` exclusively across all Vue components and CSS.
- **Do** keep the WebGL2 drawing canvas 100% full-bleed and anchor new controls as detached floating capsules (`radius-md`, `shadow-capsule`) or floating panels (`radius-lg`, `shadow-window`).
- **Do** use `weight-regular` (`400`) and `weight-medium` (`500`) only, with sentence case across all labels, headings, and tooltips.
- **Do** apply `tabular-nums` to all coordinates, zoom percentages, counts, scale factors, version numbers, and measurement values (using `font-sans tabular-nums` on mixed CJK/Latin measurement cards, scale inputs, counters, and ledger rows, and `font-mono tabular-nums` on pure Latin/code telemetry).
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
