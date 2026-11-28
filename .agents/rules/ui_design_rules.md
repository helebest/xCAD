---
trigger: glob
description: "Minimalist & neutral modern tech UI design rules, semantic token whitelist, typography/radius discipline, and Remix Icon standard for xCAD frontend UI."
globs: "*.vue, *.css, *.html, packages/xcad-web/**"
---

# xCAD UI Design Rules

> Read `.agents/rules/ui_design_rules.md` before touching any UI file in `packages/xcad-web/` or interactive prototypes.
> All concrete color values, font-family stacks, pixel type scales, and radius measurements live exclusively inside `packages/xcad-web/src/styles/foundation.css`. Never write raw color values or raw font names inside this rule file or inside component stylesheets.

---

## Never

- **No gradients, no glow.** Keep every surface flat or softly blurred monochrome.
- **No hex values, RGB/HSL literals, or raw font names in UI components.** Consume semantic CSS tokens from `foundation.css` exclusively.
- **No icons in rounded boxes.** Render crisp standalone icons directly beside or above labels without wrapping them in decorative icon tiles.
- **No all caps, no eyebrow labels.** Use sentence case everywhere.
- **No nested cards, no decorative pills.** Inside floating windows and drawers, separate items with crisp `1px` `border` hairline dividers rather than cards inside cards.
- **No bold (`600` or `700`).** Use `weight-regular` (`400`) and `weight-medium` (`500`) only.
- **No emojis in product UI.** Use official Remix Icons exclusively.
- **No backend-only administration inside the CAD viewer workbench.** Server OpenAPI integration (`S-02`) and server font-pool management (`2.3`) belong to backend configuration/APIs, not frontend viewer chrome.

---

## Always

- **Semantic tokens only.** If a token is not in the allowed sheet below (or formally added to `foundation.css` and this sheet), it does not go in the UI.
- **Sentence case everywhere** across buttons, labels, headings, tooltips, and status messages.
- **Shadows only on things that float** (detached HUD capsules, flyout sub-toolbars, floating inspector windows, context menus, and modal dialogs). Interior rows and controls carry zero shadow.
- **Motion under `300ms`, no bounce.** Keep transitions crisp (`140ms–200ms ease-out`) without spring overshoot.
- **Commercial-friendly unified icon library:** Use **Remix Icon** (`@remixicon/vue` / `remixicon`, `Apache-2.0`, https://remixicon.com) rendered in `currentColor`.
- **Precision numeric alignment:** Apply `font-mono` with `font-variant-numeric: tabular-nums` to coordinates, zoom percentages, counts, and measurements so values never jitter horizontally.
- **Native accessible overlays & keyboard hygiene:** Use native `<dialog>` (`showModal()`) with `overscroll-behavior: contain` for blocking confirmations and forms, honor `Esc` dismissal, keep `focus-visible` clear, and verify both dark and light modes as well as narrow viewports.

---

## Allowed Token Sheet

### Color Tokens (UI Chrome Only)

> CAD engineering layer colors, version-diff highlights, OSnap reticles, and review markup strokes rendered inside the WebGL2 canvas are **drawing data**, not UI chrome.

| Token | Role |
| :--- | :--- |
| `background` | Full-bleed page and viewport backdrop |
| `surface` | Floating capsules, menus, drawers, and modals |
| `surface-elevated` | Top-layer flyouts and active floating windows |
| `surface-hover` | Subtle neutral interactive hover fill |
| `foreground` | Primary text and active icons |
| `text-secondary` | Quiet metadata, secondary captions, inactive icons |
| `border` | Crisp `1px` structural borders and hairline dividers |
| `accent` | Active or selected emphasis state |
| `accent-foreground` | High-contrast text/icon rendered over `accent` |
| `status-success` | Healthy / connected / completed status signal |
| `status-warning` | Non-blocking fault-tolerance or caution signal |
| `status-danger` | Destructive confirmation action (e.g., clear all markups) |

### Typography Tokens

| Category | Token | Usage |
| :--- | :--- | :--- |
| **Font family** | `font-sans` | Default UI controls, labels, headings, Chinese/Latin text |
| **Font family** | `font-mono` | Coordinates, zoom scale, counts, measurement readouts (`tabular-nums`) |
| **Type scale** | `text-title` | Modal and full-screen overlay titles |
| **Type scale** | `text-section` | Floating panel titles and dialog section headers |
| **Type scale** | `text-body` | Descriptions, review comments, and multi-line notes |
| **Type scale** | `text-control` | Buttons, tabs, inputs, dropdown items, rail labels |
| **Type scale** | `text-meta` | Status bar readouts, timestamps, subtle counters |
| **Weight** | `weight-regular` (`400`) | Default prose, controls, inactive labels |
| **Weight** | `weight-medium` (`500`) | Titles, panel headers, active/selected states (never Bold) |

### Radius Scale (3 Discrete Steps Only)

| Token | Usage |
| :--- | :--- |
| `radius-sm` | Compact buttons, inputs, segmented tab items, inline controls |
| `radius-md` | Detached floating capsules, flyout sub-toolbars, context menus, minimap |
| `radius-lg` | Floating inspector windows (Layer Manager, Markup List, Search) and modal dialogs |

---

## Workbench Spatial Topology

The `@xcad/web` workbench maximizes drawing visibility over a `100%` full-bleed canvas using **detached floating capsules** (never heavy full-width solid bars or permanent canvas-squeezing sidebars):

1. **Top Floating Capsule Row**:
   - **Left capsule**: Brand & version (`xCAD v0.1`), `打开图纸`, `图纸对比`, `切换视图` (single / grid overview).
   - **Center capsule**: Scrollable multi-drawing tab carousel (`«` tabs `»`) with clean filename truncation.
   - **Right capsules**: Layout switcher (`模型 | 布局一 | 布局二`), `显示设置` (canvas polarity, lineweight, text display, minimap toggle, watermark), and reviewer identity (`审图人员`).
2. **Secondary Contextual Floating Row**:
   - **Top-center (contextual)**: `三维浏览` controls when a 3D tab is active (or `图纸对比` controls during comparison).
   - **Top-right**: `图层管理` (floating window with `图层` & `外部参照` tabs) and `批注列表` (floating workflow list with share permissions & CAD write-back).
3. **Left Vertical Floating Tool Rail (8 Core Entries, Remix Icon + Short Label)**:
   - `导出打印`, `全图显示`, `窗口放大`, `全屏显示`, `测量`, `批注`, `搜索查找`, `书签管理`.
4. **Bottom Floating Elements**:
   - **Bottom-right**: Detached `小地图导航` (`4:3` interactive minimap).
   - **Bottom-center**: Detached `坐标信息` telemetry capsule and `捕捉辅助` control capsule.
