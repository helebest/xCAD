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
- **No icons in rounded boxes.** Render crisp standalone icons directly beside or above labels without wrapping them in decorative icon tiles. *(Whitelisted Stitch exception: `UploadDrawingDialog.vue` dropzone uses a single `44×44` circular `bg-surface-container` cloud badge for `RiUploadCloud2Line`.)*
- **No all caps, no eyebrow labels.** Use sentence case everywhere.
- **No nested cards, no decorative pills.** Inside floating windows and drawers, separate items with crisp `1px` `border` hairline dividers rather than cards inside cards. *(Whitelisted Stitch exception: `UploadDrawingDialog.vue` renders spaced `bg-surface-dim` rounded-md queue item rows with a `rounded-full` progress bar.)*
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
- **Precision numeric alignment:** Apply `font-variant-numeric: tabular-nums` to all coordinates, zoom percentages, counts, scale factors, and measurements so values never jitter horizontally. For mixed CJK/Latin UI controls, counters, scale inputs, measurement callout cards, and ledger readouts, prefer `font-sans` with `tabular-nums` so Windows CJK glyph fallbacks never collide with `Consolas`; reserve `font-mono` for pure Latin/code readouts.
- **Native accessible overlays & keyboard hygiene:** Use native `<dialog>` (`showModal()`) with `overscroll-behavior: contain` for blocking confirmations and forms, honor `Esc` dismissal, keep `focus-visible` clear, and verify both dark and light modes as well as narrow viewports.

---

## Allowed Token Sheet

### Color Tokens (UI Chrome Only)

> CAD engineering layer colors, version-diff highlights, OSnap reticles, and review markup strokes rendered inside the WebGL2 canvas are **drawing data**, not UI chrome.

| Token | Role |
| :--- | :--- |
| `background` | Full-bleed page and viewport backdrop |
| `surface` | Floating capsules, menus, drawers, and modals |
| `surface-dim` | Table headers and secondary panel section headers |
| `surface-container` | Recessed inputs, subtle chips, and list hover containers |
| `surface-elevated` | Top-layer flyouts and active floating windows |
| `surface-hover` | Subtle neutral interactive hover fill |
| `foreground` | Primary text and active icons |
| `text-secondary` | Quiet metadata, secondary captions, inactive icons |
| `text-muted` | Placeholders, disabled labels, and low-priority hints |
| `border` | Crisp `1px` structural borders and hairline dividers |
| `border-subtle` | Weak interior row dividers and subtle table rules |
| `outline` | Interactive input/control outlines |
| `accent` | Primary monochrome CTA and inverted selected emphasis |
| `accent-foreground` | High-contrast text/icon rendered over `accent` |
| `focus-accent` | Calibrated amber focus accent for active tools, OSnap vertex, and current review emphasis |
| `focus-accent-surface` | Soft amber tint background for active tool states (especially Light theme high-contrast active state) |
| `focus-accent-border` | Crisp amber border for active tool states and review focus |
| `status-success` | Healthy / connected / approved / resolved status signal |
| `status-warning` | Non-blocking fault-tolerance, pending review, or caution signal |
| `status-danger` | Destructive confirmation action (e.g., clear all markups) |

### Typography Tokens

| Category | Token | Usage |
| :--- | :--- | :--- |
| **Font family** | `font-sans` | Default UI controls, labels, headings, Chinese/Latin text, and mixed CJK/numeric readouts with `tabular-nums` (measurement scale, ledger, canvas callout cards, counters) |
| **Font family** | `font-mono` | Pure Latin/code technical telemetry, shortcut keys, and hash IDs (`tabular-nums`) |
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

## Workbench Spatial Topology (v2.0.0)

The `@xcad/web` application uses a **Dual-View Architecture (`图纸库` | `审阅台`)**, anchored by a shared **`48px (h-12)` sticky high-opacity frosted top header bar** (`fixed top-0 inset-x-0 z-40 min-h-12 bg-surface-elevated backdrop-blur-md border-b border-border`) with **pure-neutral active states** (`bg-surface-container` + `border-outline`, zero amber tint in topbar chrome except the Logo snap vertex), while the **Review Workbench** maximizes drawing visibility over a `100%` full-bleed canvas using **detached floating HUD capsules** for all canvas-side controls (never permanent canvas-squeezing sidebars). `AppTopbar` publishes `--xcad-topbar-offset` (`Math.ceil(rect.bottom + 12)px`, `60px` desktop) via `ResizeObserver` for all downstream views, sub-toolbars, panels, and banners.

1. **Drawing Library View (`图纸库` — Default Initial View on `/` and `?view=library`)**:
   - **Default Routing & External URL Validation**: Standalone `/` and `?view=library` default to `图纸库` with automatic cloud list fetch; valid `?docId=<non-empty>`, `?view=workbench`, or `normalizeEmbedOrigin`-validated `http(s)://` `parentOrigin` / iframe embeds route directly to `审阅台`, while malformed `parentOrigin`, invalid `view`, or blank `docId` fall back safely to `图纸库`.
   - **Sticky Top Bar (`h-12`)**: Clickable `xCAD` crosshair `X` horizontal lockup (`返回图纸库`), `<nav>` primary view switcher (`图纸库 | 审阅台`, with subtle background-drawing ready dot & `aria-label`, zero Left/Right hover tooltips), and `ml-auto` right zone housing sole topbar `bg-accent` primary CTA (`+ 添加图纸`, gated on `drawing:upload`), unified **`设置`** (`mode="theme-only"` `FloatingPanel` at `z-[35]` showing only header + `外观主题` 3-option switcher `深色 | 浅色 | 护眼灰` without subtitle), and `28×28` circular reviewer avatar (`36×36px` hit target, numeric `1..9` in `open` mode or initial in `bearer` mode, hiding connection dot outside active collab rooms).
   - **Single-Row Compact Toolbar**: Omits duplicate visible `<h1>` (`sr-only` only) and omits unbuilt status filters or `"待实现"` copy; pairs keyword search (`2px` `:focus-visible` ring + clear button), spinning `aria-busy` refresh control, and pure-neutral `宫格 | 列表` ARIA `tablist` with arrow-key roving.
   - **Grid (`12/page`) & Honest 7-Column List (`20/page`)**: `16:10` `object-contain` uncropped thumbnails (persisted server-side via `PUT/GET /api/v1/drawings/{doc_id}/thumbnail`), shared `MiddleEllipsisText` (`> 22` chars retains 10-char tail with descender clearance and truncation-only single `<Tooltip>`) paired inline on Grid cards with `font-sans tabular-nums` file size (`B / KB / MB / GB`), 7 honest list columns (`图纸名称 | 图纸大小 | 版本 | 布局数 | 批注数 | 更新时间 | 操作`) with `font-sans tabular-nums` metadata, uniform `打开审阅 / 继续审阅 + ⋯` action columns (`body`-portaled `side="bottom" align="end"` `Popover` with `清空审阅缓存` (`RiEraserLine`) + `<Dialog>` unsaved-state guard on in-session records, `更新版本` (`RiUploadCloud2Line`) opening `UploadDrawingDialog` in single-CAD update-version mode with revision rollback & deferred thumbnail upload, hairline divider, and danger `删除图纸` (`RiDeleteBinLine`) with permanent-deletion `<Dialog>` confirmation; zero naked `×` or dead disabled buttons), library drag-drop handoff into `UploadDrawingDialog`, plus upward `body`-portaled Page-Size Listbox (`12 / 20 / 50 / 100 条/页`, first-open async keyboard focus) and `<nav aria-label="图纸分页导航">` windowed page buttons.
   - **Add Drawing Modal (`UploadDrawingDialog.vue`, Stitch Whitelist)**: Native `<dialog>` (`w-[min(576px,calc(100vw-24px))]`) with `+ 添加图纸` (`RiAddLine`) header icon, `44×44` circular `bg-surface-container` cloud badge (`RiUploadCloud2Line`), copy `拖拽图纸到此处，或点击上传` / `支持 DWG / DXF，最大 100 MB` (zero `"待实现"` controls), `待添加图纸：N` spaced rounded queue item rows with inline status & rounded progress bar, immediate background upload + offscreen thumbnail persistence, single-item `×` & `取消`/Esc abort + `DELETE /api/v1/drawings/{doc_id}` rollback, and `bg-surface-dim` footer where `取消` aborts/rolls back staged drawings and `确认` unconditionally commits and returns to `图纸库`.
2. **Review Workbench (`审阅台`) — Shared `h-12` Sticky Top Bar & Empty-Workbench Chrome Shielding**:
   - **Strict `Boolean(activeDrawing)` Empty Shielding**: When no drawing is active (`!activeDrawing`), hide the left 8-item tool rail, bottom telemetry/OSnap bar, and topbar `布局 / 图层 / 导出` (keeping only `设置` in `mode="theme-only"` + circular reviewer avatar in topbar right); shield canvas right-click menu and CAD shortcuts (preserving `Escape` for `DisplaySettingsPanel` / `error-banner`); display a zero-flash centered cold-load `loading-indicator` during cold `?docId=` fetches (`404/403` recovers smoothly to `error-banner` + `empty-prompt`); reset all floating panels and active modes when closing the last drawing; present unified `empty-prompt` (`+ 添加图纸` opening `UploadDrawingDialog` whose `确认` unconditionally commits and routes to `图纸库`, plus secondary `前往图纸库` and direct canvas drag-drop).
   - **Left (`shrink-0`)**: Clickable `xCAD` lockup + `<nav>` `图纸库 | 审阅台` view switcher (`bg-surface-container` pure-neutral active state with `aria-current="page"`, zero hover tooltips).
   - **Center (`flex-1 min-w-0`, active drawing only)**: Pure static non-interactive **`文件名 [vN]`** (`MiddleEllipsisText` with `> 22` chars retaining last 10 chars and truncation-only `<Tooltip>`, plus static `[vN]` with `tabular-nums select-none pointer-events-none`; no horizontal layout tablist or default revision dropdown in topbar center).
   - **Right (`ml-auto shrink-0`)**: Flat `<FloatingToolbar :capsule="false">` housing up to 4 equal-spaced (`gap-1.5`, zero separators) pure-neutral 2-char `outline` actions — **`布局`**, **`图层`** (no inline count badge), **`导出`** (gated on `drawing:export`), **`设置`** (standard `300px` `FloatingPanel` at `z-[35]` with amber `RiEqualizerLine` icon, `px-3` padding, `12px` primary labels, full-row `<label>` switches with amber `outline-focus-accent-border` keyboard focus, `role="radiogroup"` arrow-key roving `ToggleGroup`, zero sliders/subtitles/diagnostics; `mode="theme-only"` in `图纸库` and empty `审阅台`, `mode="full"` only when `activeView === 'workbench' && Boolean(activeDrawing)`, persisting `showLineweight/showMinimap/showUcsIcon` in `localStorage['xcad-display-settings-v1']`, isolating `viewRotationDeg` per `docId`, and displaying a `6×6px` amber override dot `bg-focus-accent` on topbar `设置` when `!showText || viewRotationDeg !== 0`) — plus the controlled `28×28` (`w-7 h-7`, `after:-inset-1` `36×36px` hit box) circular reviewer avatar (`ReviewerIdentityCapsule`, showing auto-allocated `1..9` in `open` mode via `demo-identity-slot.ts` or initial in `bearer` mode, rendering micro connection dot & `● N 在线` / `● 重连中…` ONLY when `inCollabRoom === true`, opening a body-portaled `w-[256px] rounded-lg` pure read-only `审图身份` card aligned to `top === --xcad-topbar-offset` and `right === 12px` with optional enterprise `roleLabel` `<Badge variant="subtle">` in `bearer` mode, zero inputs/radios/apply CTA/`sessionId`/`演示模式` badge, and bidirectional single-slot mutual exclusion with all right-hand panels/ledgers).
3. **Left Vertical Floating Tool Rail (8 Core Entries in 3 Groups, Unified Single-Focus State Machine, Remix Icon + Short Label)**:
   - 视图控制 (`全屏`, `全图`, `放大`) | 互斥主交互模式 (`平移`, `测量`, `批注`) | 定位与标记 (`查找`, `书签`). **`全屏` is a transient viewport action** (like `全图` / `外观`): never sets `aria-pressed` or amber `.is-active` highlight, swaps outward `RiFullscreenLine` (`全屏`) ↔ inward `RiFullscreenExitLine` (`退出全屏`) while keeping the 2-char `全屏` label, and releases focus (`blur()`) immediately on click and `fullscreenchange` (enter or click/`Esc` exit) without disturbing active tool highlight. Across `放大`, `平移`, `测量`, `批注`, `查找`, and `书签`, at most one button is highlighted (`aria-pressed="true"`) at a time: opening `查找` or `书签` removes `平移` highlight, exits conflicting picking/tool modes (`测量` / `批注` / `放大` / 打印框选 / 手动配准), and keeps the underlying canvas in `pan` (`cursor-grab`) draggable mode; closing `查找` / `书签`, pressing `Esc`, or selecting `平移` (`p`) returns highlight to `平移` with zero residual focus ring.
4. **Unified Left-Rail Datum, Left/Right Slot Decoupling, Mode Sub-Panels & Right-Hand Floating Inspector Panels**:
   - **Shared Left-Rail Datum & 3-Column Cascade (`--xcad-left-rail-top`)**: `AppLeftToolRail` publishes `--xcad-left-rail-top` via `ResizeObserver` and viewport resize. All 4 primary left-rail companion panels (`MeasureToolSubPanel`, `MarkupToolSubPanel`, `TextSearchPanel`, and `BookmarkPanel`, using `FloatingPanel placement="left-rail"`) and the 2nd-tier `StampPickerPopover` cascade with uniform `8px` horizontal gaps and exact top-edge collinearity (`panel.top === rail.top`). On desktop (`>= 776px`), opening left-slot overlays (`查找` / `书签`) exits active left picking modes (`测量` / `批注` / `放大`) under the single-focus rule while continuing to coexist with right-hand non-mode inspectors (`图层列表`, `布局列表`, `设置`); on narrow viewports (`< 776px`), left and right slots mutually displace each other to prevent HUD collisions.
   - **Precision Amber Focus Discipline**: Keyboard `:focus-visible` on interactive buttons/links/tabs uses `focus-accent-border` outlines, while text inputs, textareas, and selects use a single `1px` `focus-accent-border` border (`outline: none`) with zero stark white focus rings.
   - **测量工具子面板 (`MeasureToolSubPanel`), 测量选中胶囊 (`MeasureSelectionCapsule`) & 测量台账 (`MeasureLedgerPanel`)**: Left-docked compact tool sub-panel beside the left rail (`<h2>` header + `RiCloseLine` (`×`) close button exiting cleanly back to `平移`, `测量长度 / 测量面积 / 测量坐标 / 测量弧长 / 测量角度 / 设置比例` where `测量长度` defaults to single-segment without a `方式 [单段 | 连续]` toggle, `测量面积` uses polygon vertex picking only without a `拾取` toggle, and `测量角度` defaults to three-point picking without a `拾取 [三点 | 两线]` toggle; dynamic step hint; `impeccable typeset` inline `空间` + balanced `比例 1 : N` `font-sans tabular-nums` scale drawer & two-point reference pick; and session-remembered default-closed `测量台账` switch with unified `font-sans text-control leading-none tabular-nums` counter) paired with live & committed `font-sans tabular-nums` in-canvas measurement callout boxes (`MeasureCanvasOverlay`, zero bottom measurement bar), direct canvas callout selection capsule (`MeasureSelectionCapsule`, viewport-clamped above/below clicked card with `<测量类型> | 删除` + `Delete`/`Backspace` removal, never auto-opened on commit, strictly mutually exclusive with `MarkupSelectionCapsule`), and independent right-hand `测量台账` drawer (header `清空 + ×` with no `CSV` export, `font-sans tabular-nums` count/unit/precision/scale strip, live multi-unit equivalents, empty copy `暂无测量记录，请在画布拾取测量点`, and flat `divide-y divide-border` rows).
   - **批注工具子面板 (`MarkupToolSubPanel`), WYSIWYG 原位编辑 & 批注台账 (`MarkupListPanel`)**: Left-docked compact tool sub-panel beside the left rail (`<h2>` header + undo/redo + `RiCloseLine` (`×`) close button exiting cleanly back to `平移`; scroller ordered top-to-bottom as clean `3×4` 12-item grid `手绘线 / 箭头 / 文字 / 云线 / 图片 / 引线 / 直线 / 矩形 / 椭圆 / 审图 / 图章` + neutral `隐藏/显示` action toggle with zero `aria-pressed` or selected highlight and zero duplicate native `title` → exclusive 8-color semantic palette including polarity-inverting `contrast` & `1/2/3/5` stroke widths → persistent inline `审图` 5-shape & 3-border controls across Stage 1/2/3 → all-11-tool amber `markup-step-hint`; clean single-row sticky footer housing the default-closed `批注台账` switch with unified `font-sans text-control leading-none tabular-nums` counter and zero `完成批注` button; `viewer` read-only brush disabling, collinear `3×2` `StampPickerPopover` — zero bottom `MarkupContextBottomBar`). In-place text editing (`审图` / `引线` / `文字`) suppresses duplicate Canvas draft boxes and renders a frameless 1:1 markup-colored auto-growing multiline `<textarea>` (`Enter` commits, `Shift+Enter` inserts newline with live 4-edge leader tracking, `Esc` steps `审图` Stage 3 back to Stage 2 preserving Stage-1 region, empty `文字` cancels cleanly). Paired with viewport-clamped `MarkupSelectionCapsule`, `shadow-window` `photo-pin` composer / native `<Dialog>` lightbox, and streamlined right-hand `批注台账` drawer (`全部 / 待处理 / 已解决`, foldable `筛选`, `清空`, flat rows with role-gated delete, snapshots, photo lightbox, replies, and drift re-anchoring).
   - **布局列表 (`LayoutPanel`), 图层列表 (`LayerPanel`), 查找 (`TextSearchPanel`) & 书签 (`BookmarkPanel`)**: `LayoutPanel` mounts in the right-hand single slot (`top-right`, `role="listbox"` with amber `RiCheckLine` active mark and full Arrow, Home, End, Enter, and Space keyboard navigation, restoring active measure/markup ledger on close). `LayerPanel` omits the unbuilt Xref tab/placeholder and pins its filter input (with clear button) outside `<ScrollArea>`. `TextSearchPanel` pins its streamlined search input outside `<ScrollArea>` with zero header count/prev/next/`Aa` toggle controls, matching case-insensitively with `Enter`/`Shift+Enter` result stepping and conditional result list rendering. `BookmarkPanel` omits the header numeric count badge and `当前布局` metadata row, using a single-row title input + **`创建`** CTA and concise **`暂无书签`** empty state.
   - **捕捉设置 (Bottom-Anchored Upward `<Popover>`, `rounded-lg`, Decoupled from Panel Mutual Exclusion)**: Solely anchored on the simplified bottom-center `SnapControlCapsule` (crosshair icon + optional hollow warning square for `0/7` + pure `捕捉` label + `font-sans` `基准 ×` clear pill + upward settings trigger, with `F3`/`Shift+F3` shortcuts and accessible `aria-label`, coexisting with `测量`, `批注`, `布局列表`, `图层列表`, `设置`, `查找定位`, and `书签管理`); unified global default-ON switch (`enabled: true`, persisted in `localStorage['xcad-osnap-settings-v1']`, never auto-mutated across tool switches) renders consistent Amber active state across `平移 / 测量 / 批注` (zero armed-calm dot, `0.0 px` ON/OFF width delta) and drives live reticles in Pan (when not actively dragging), Measure, and Markup (pausing only during pan drag, `zoom-window`, or print crop); uses `100% font-sans tabular-nums` (zero `.font-mono`) across strictly 3 constant-height core controls (`对象捕捉` single-line `accent` switch, `捕捉模式` with `全选 / 清空` + unified `2×4` 7-mode tile grid, and full-width single-column `捕捉半径` `6–24 px` slider; canvas snap tooltip labels stay unconditionally enabled during active picking, zero unbuilt `"待实现"` disclosures, zero static tutorials or dynamic shifting banners).
   - **Stage Cursor Boundary Isolation**: `<main>` + `<canvas>` share one reactive cursor class (`cursor-default` when empty, `cursor-grab` in Pan idle, explicit `isCanvasPanning` → `cursor-grabbing` without `:active` CSS pseudo-class, `cursor-crosshair` in picking/zoom/crop/registration modes); interactive overlays inside `<main>` declare explicit cursors (`two-point-scale-popover` `cursor-default`, callouts `cursor-move`, curtain `cursor-ew-resize`), while external floating chrome/panels never inherit stage cursors.
5. **Bottom Floating Elements**:
   - **Bottom-center**: Zero-jitter fixed-width telemetry capsule (`font-sans text-control tabular-nums`) ordered as **`布局 [fixed-width MiddleEllipsisText] | 坐标 X [12.5ch right] · Y [12.5ch right] | 缩放比例 [8.5ch right, >=10000% compact scientific e.g. 7.13e4%] | 图元数量 [9.5ch right] | 瓦片数量 [7ch right]`** paired with simplified **`捕捉`** capsule (`SnapControlCapsule`).
   - **Bottom-right**: Detached `小地图导航` (`4:3` interactive minimap synchronized with `viewRotationDeg`).
6. **Single-File SDK Integration Mode (`@xcad/sdk` `/statics/XCadSDK.js`, Stitch Screen #16)**:
   - **Strict `.xcad-sdk-stage` Isolation & Zero External Requests**: 100% of `XCAD_SDK_SCOPED_CSS` selectors MUST start with `.xcad-sdk-stage`, consuming scoped Dark / Light (`[data-xcad-theme="light"]`) / Eye-Care Gray (`[data-xcad-theme="gray"]`) semantic tokens and inline Apache-2.0 Remix Icon SVG paths (`0` Vue imports, `0` external fonts/requests).
   - **No-Topbar Embedded Topology**: Left 7-item icon+label rail (`全屏` transient viewport action matching standalone UX: outward `fullscreen` ↔ inward `fullscreenExit` icon swap, `全屏` ↔ `退出全屏` `aria-label`/`title`, zero `.is-active`, immediate `blur()` on enter & click/`Esc` exit; `全图 / 放大 | 平移 / 测量 / 批注 | 外观` cycling `dark → light → gray` without stealing active tool highlight, stage-level `.xcad-sdk-stage` `grab`/`grabbing`/`crosshair` cursors with `cursor:default` overlay isolation, and unified default-enabled 5-mode precision OSnap across Pan/Measure/Annotation with `F3` toggle, pausing only during pan drag or `zoom-window`), top-right unified floating capsule (`布局 | 图层`, mutually exclusive `布局列表 (N)` & `图层列表 (N)` with `全显 / 全隐`, instant filter, and eye toggles), and collinear top-aligned left sub-panels (`left: 86px`, 3rd-column `图章` picker at `left: 322px`, zero ledger switches): `测量` (`2×3` grid with polygon-only area picking + `×` close-to-pan header + dynamic step hint + inline `1:N` scale + live/committed in-canvas measurement callout cards, zero bottom arc bar or bottom toast) and `批注` (`3×4` 12-item grid with neutral `隐藏/显示` + `×` close-to-pan header, 8 semantic colors + `1/2/3/5px` widths below grid and above hint, inline `审图` 5-shape & 3-border options, zero `完成批注` footer button, and frameless in-place multiline `<textarea>` when host hooks are unset).
