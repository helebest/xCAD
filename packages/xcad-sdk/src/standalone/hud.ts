import type { TextSearchMatch } from 'xcad-wasm-worker';
import type {
  MarkupKind,
  MarkupReviewRegionShape,
  MarkupTextBorderStyle,
  StampPresetId,
} from '../markup/types.js';
import type { XCadViewer } from '../viewer.js';
import { buildStampGrid, clamp } from './annotation-popovers.js';
import {
  SDK_ANNOTATION_COLORS,
  SDK_ANNOTATION_LINE_WIDTHS,
  type XCadAnnotationsEngine,
  isStageActiveForDoc,
  isTargetInsideNode,
} from './annotations-engine.js';
import { REMIX_ICON_PATHS, createRemixIconSvg, type RemixIconName } from './icons.js';
import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadBackgroundMode,
  XCadLayerInfo,
  XCadLayoutInfo,
  XCadMeasureToolKind,
  XCadStampCatalogItem,
  XCadStampData,
  XCadToolbarGroupKey,
  XCadToolbarHideItems,
} from './types.js';

export interface HudCallbacks {
  _onPan(): void;
  _onFullscreen(): void;
  _onCycleBackground(): XCadBackgroundMode;
  _onSelectMeasureTool(tool: XCadMeasureToolKind | null): void;
  _onSetProportion(value: number): number;
  _onToggleAnnotationsVisible(): boolean;
  _onScreenshot(): void;
  _onSearchText(query: string): Promise<TextSearchMatch[]>;
  _onAddBookmark(): { name: string; centerX: number; centerY: number; scale: number };
  _onToggleLayer(layerId: number, visible: boolean): void;
  _onToggleAllLayers(visible: boolean): void;
  _onSelectLayout(layout: XCadLayoutInfo): void;
  _onCommandTrigger(group: XCadToolbarGroupKey, command: string): void;
  _onModeStateChange?(): void;
}

export interface HudConfig {
  _strings: XCadSdkStrings;
  _toolbarHideItems: XCadToolbarHideItems;
  _isHideMarks: boolean;
  _isHideToolbar: boolean;
  _getProportion: () => number;
  _viewer: XCadViewer;
  _ann: XCadAnnotationsEngine;
  _callbacks: HudCallbacks;
}

export type DomChild = Node | string | null | undefined;

export function createDomEl<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  className?: string,
  attrs?: Record<string, string>,
  children?: readonly DomChild[],
): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  if (attrs) {
    for (const [key, val] of Object.entries(attrs)) {
      node.setAttribute(key, val);
    }
  }
  if (children) {
    for (const child of children) {
      if (child == null) continue;
      if (typeof child === 'string') {
        if (children.length === 1) {
          node.textContent = child;
        } else {
          const span = doc.createElement('span');
          span.textContent = child;
          node.appendChild(span);
        }
      } else {
        node.appendChild(child);
      }
    }
  }
  return node;
}

export function createDomBtn(
  doc: Document,
  className: string,
  attrs: Record<string, string> | undefined,
  children: readonly DomChild[],
  onClick: (ev: MouseEvent) => void,
): HTMLButtonElement {
  const btn = createDomEl(doc, 'button', className, attrs, children);
  btn.type = 'button';
  btn.addEventListener('click', onClick);
  return btn;
}

export function buildPopoverHeader(
  doc: Document,
  title: string,
  titleIcon: RemixIconName | null,
  closeIcon: 'close' | 'collapseLeft',
  closeLabel: string,
  onClose: () => void,
  closeAttr = 'data-xcad-popover-close',
  extraAction?: HTMLElement,
): HTMLDivElement {
  return createDomEl(doc, 'div', 'xcad-sdk-popover-header', undefined, [
    createDomEl(doc, 'div', 'xcad-sdk-popover-title-wrap', undefined, [
      titleIcon ? createRemixIconSvg(doc, titleIcon, 'xcad-sdk-popover-title-icon') : null,
      createDomEl(doc, 'div', 'xcad-sdk-popover-title', undefined, [title]),
    ]),
    createDomEl(doc, 'div', 'xcad-sdk-popover-header-actions', undefined, [
      extraAction,
      createDomBtn(
        doc,
        'xcad-sdk-icon-btn',
        { 'aria-label': closeLabel, [closeAttr]: '1' },
        [createRemixIconSvg(doc, closeIcon)],
        onClose,
      ),
    ]),
  ]);
}

function themeModeIcon(mode: XCadBackgroundMode): RemixIconName {
  if (mode === 'light') return 'sun';
  if (mode === 'gray') return 'moon';
  return 'contrast';
}

export function isToolbarGroupHidden(
  group: XCadToolbarGroupKey,
  hideItems: XCadToolbarHideItems,
  isHideMarks: boolean,
  isHideToolbar: boolean,
): boolean {
  if (isHideToolbar || (group === 'tools' && isHideMarks)) return true;
  const entry = hideItems[group];
  return Array.isArray(entry) && entry.length === 0;
}

export function isToolbarItemHidden(
  group: XCadToolbarGroupKey,
  item: string,
  hideItems: XCadToolbarHideItems,
  isHideMarks: boolean,
  isHideToolbar: boolean,
): boolean {
  if (isToolbarGroupHidden(group, hideItems, isHideMarks, isHideToolbar)) return true;
  const entry = hideItems[group];
  return Array.isArray(entry) && entry.includes(item);
}

type PopoverKind = 'measures' | 'annotations' | 'save' | 'tools' | 'layer' | 'layout' | null;

const CORE_MARKUP_TOOLS: ReadonlyArray<[MarkupKind, RemixIconName, string?]> = [
  ['freehand', 'freehand'],
  ['arrow', 'arrow'],
  ['text', 'text'],
  ['rev-cloud-poly', 'cloud'],
  ['photo-pin', 'image'],
  ['leader-arrow', 'leader'],
  ['line', 'line', 'xcad-sdk-icon-rot45'],
  ['rect', 'rect'],
  ['ellipse', 'ellipse'],
  ['rev-cloud-leader', 'review'],
  ['stamp', 'stamp'],
];

const REVIEW_REGION_SHAPES: ReadonlyArray<[MarkupReviewRegionShape, RemixIconName, string?]> = [
  ['rect-cloud', 'cloud'],
  ['freehand-cloud', 'cloudWindy'],
  ['rect', 'rect'],
  ['ellipse', 'ellipse', 'xcad-sdk-icon-wide'],
  ['circle', 'circle'],
];

const REVIEW_BORDER_STYLES: readonly MarkupTextBorderStyle[] = [
  'all-border',
  'bottom-border',
  'no-border',
];

const POPOVER_MODIFIER_CLASS: Record<Exclude<PopoverKind, null>, string> = {
  measures: 'xcad-sdk-popover-left xcad-sdk-popover-measure',
  annotations: 'xcad-sdk-popover-left',
  save: 'xcad-sdk-popover-left xcad-sdk-popover-measure',
  tools: 'xcad-sdk-popover-left xcad-sdk-popover-tools',
  layout: 'xcad-sdk-popover-right xcad-sdk-popover-layout',
  layer: 'xcad-sdk-popover-right xcad-sdk-popover-layer',
};

/**
 * Stitch Screen #16 Integration Mode HUD:
 * - Left vertical icon+label rail (`fullscreen/fit/zoomWindow | pan/measures/annotations | bgColor`,
 *   plus optional `save`/`tools` when not hidden by host config)
 * - Top-right unified floating 2-button capsule (`布局 | 图层`) with mutually exclusive dropdowns
 * - Collinear left-rail companion sub-panels (`测量` 2x3 grid + inline 1:N scale, `批注` + 3rd-column `图章` picker)
 */
export class XCadSdkHud {
  private readonly _stageEl: HTMLElement;
  private readonly _doc: Document;
  private readonly _config: HudConfig;
  private _railEl: HTMLDivElement | null = null;
  private _topRightEl: HTMLDivElement | null = null;
  private _popoverEl: HTMLDivElement | null = null;
  private _stampPopoverEl: HTMLDivElement | null = null;
  private _ctxMenuEl: HTMLDivElement | null = null;
  private _measureHintTextEl: HTMLElement | null = null;
  private _measureArcStep = 0;
  private _activePopover: PopoverKind = null;
  private _windowZoomActive = false;
  private _activeMeasureTool: XCadMeasureToolKind | null = null;
  private _scaleDrawerOpen = false;
  private _activeAnnotationTool: MarkupKind | null = null;
  private _activeAnnotationColor: string = SDK_ANNOTATION_COLORS[0] ?? 'red';
  private _activeLineWidth = 2;
  private _reviewShape: MarkupReviewRegionShape = 'rect-cloud';
  private _reviewBorder: MarkupTextBorderStyle = 'all-border';
  private _selectedStampId: StampPresetId | null = null;
  private _stampPickerOpen = false;
  private _annotationHintKey: string | null = null;
  private _annotationsVisible = true;
  private _bgMode: XCadBackgroundMode = 'dark';
  private _layers: XCadLayerInfo[] = [];
  private _layouts: XCadLayoutInfo[] = [];
  private _layerFilterQuery = '';
  private _bookmarks: Array<{ name: string; centerX: number; centerY: number; scale: number }> = [];
  private _searchQuery = '';
  private _searchMatches: TextSearchMatch[] = [];
  private _sceneGen = 0;
  private readonly _buttonRefs = new Map<string, HTMLButtonElement>();
  private readonly _onKeyDown: (ev: KeyboardEvent) => void;
  private readonly _onCtxDocEvent: (ev: Event) => void;
  private _disposed = false;

  constructor(stageEl: HTMLElement, config: HudConfig) {
    this._stageEl = stageEl;
    this._doc = stageEl.ownerDocument ?? document;
    this._config = config;
    this._onCtxDocEvent = (ev) => {
      const menu = this._ctxMenuEl;
      if (!menu) return;
      if (ev.type === 'keydown') {
        if ((ev as KeyboardEvent).key === 'Escape') {
          ev.preventDefault?.();
          ev.stopImmediatePropagation?.();
          this._closeContextMenu();
        }
        return;
      }
      if (
        (ev as Event & { composedPath?: () => EventTarget[] }).composedPath?.().includes(menu) ||
        isTargetInsideNode(menu, ev.target)
      ) {
        return;
      }
      this._closeContextMenu();
    };
    this._onKeyDown = (ev) => {
      if (ev.key !== 'Escape' || !isStageActiveForDoc(this._stageEl, ev.target)) return;
      if (this._closeContextMenu()) {
        ev.preventDefault?.();
      } else if (this._activeMeasureTool !== null) {
        this._setActiveMeasureTool(null);
      } else if (this._windowZoomActive) {
        this._windowZoomActive = false;
        this._config._callbacks._onPan();
        this._syncActiveStates();
      } else if (this._activePopover !== null) {
        this._closePopover();
      }
    };
    this._doc.addEventListener('keydown', this._onKeyDown);
    this._mount();
  }

  private _isGroupHidden(group: XCadToolbarGroupKey): boolean {
    return isToolbarGroupHidden(
      group,
      this._config._toolbarHideItems,
      this._config._isHideMarks,
      this._config._isHideToolbar,
    );
  }

  private _isItemHidden(group: XCadToolbarGroupKey, item: string): boolean {
    return isToolbarItemHidden(
      group,
      item,
      this._config._toolbarHideItems,
      this._config._isHideMarks,
      this._config._isHideToolbar,
    );
  }

  private _icon(name: RemixIconName, className?: string): SVGSVGElement {
    return createRemixIconSvg(this._doc, name, className);
  }

  private _el<K extends keyof HTMLElementTagNameMap>(
    tag: K,
    className?: string,
    attrsOrChildren?: Record<string, string> | readonly DomChild[],
    children?: readonly DomChild[],
  ): HTMLElementTagNameMap[K] {
    if (Array.isArray(attrsOrChildren)) {
      return createDomEl(this._doc, tag, className, undefined, attrsOrChildren);
    }
    return createDomEl(
      this._doc,
      tag,
      className,
      attrsOrChildren as Record<string, string> | undefined,
      children,
    );
  }

  private _btn(
    className: string,
    attrs: Record<string, string> | undefined,
    children: readonly DomChild[],
    onClick: () => void,
  ): HTMLButtonElement {
    return createDomBtn(this._doc, className, attrs, children, onClick);
  }

  private _radioBtn(
    className: string,
    checked: boolean,
    attrs: Record<string, string>,
    children: readonly DomChild[],
    onClick: () => void,
  ): HTMLButtonElement {
    return this._btn(
      `${className}${checked ? ' is-active' : ''}`,
      { role: 'radio', 'aria-checked': String(checked), ...attrs },
      children,
      onClick,
    );
  }

  private _makeRailButton(
    group: XCadToolbarGroupKey,
    command: string,
    iconName: RemixIconName,
    label: string,
    title: string,
    onClick: () => void,
  ): HTMLButtonElement {
    const button = this._btn(
      'xcad-sdk-rail-btn',
      {
        'aria-label': label,
        'data-xcad-group': group,
        'data-xcad-cmd': command,
        'data-xcad-entry': command,
      },
      [this._icon(iconName), label],
      () => {
        if (this._disposed) return;
        if (command === 'fullscreen' || command === 'fit' || command === 'bgColor') {
          button.blur?.();
        }
        this._config._callbacks._onCommandTrigger(group, command);
        if (!this._disposed) onClick();
      },
    );
    button.title = title;
    this._buttonRefs.set(`${group}:${command}`, button);
    return button;
  }

  private _appendRailGroup(
    rail: HTMLElement,
    buttons: HTMLButtonElement[],
    groupAttr?: string,
  ): void {
    if (!buttons.length) return;
    if (rail.childElementCount > 0) {
      rail.appendChild(this._el('div', 'xcad-sdk-rail-divider', { 'aria-hidden': 'true' }));
    }
    rail.appendChild(
      this._el(
        'div',
        'xcad-sdk-group',
        groupAttr ? { 'data-xcad-group': groupAttr } : undefined,
        buttons,
      ),
    );
  }

  private _mount(): void {
    if (this._config._isHideToolbar) return;
    const { _strings: s, _callbacks: cb } = this._config;
    const rail = this._el('div', 'xcad-sdk-left-rail', {
      'data-xcad-bar': 'left',
      role: 'toolbar',
      'aria-orientation': 'vertical',
    });

    const pushIfVisible = (
      target: HTMLButtonElement[],
      group: XCadToolbarGroupKey,
      cmd: string,
      iconName: RemixIconName,
      label: string,
      onClick: () => void,
      checkGroupOnly = false,
      title = label,
    ) => {
      const hidden = checkGroupOnly
        ? this._isGroupHidden(group)
        : this._isItemHidden(group, cmd);
      if (!hidden) {
        target.push(this._makeRailButton(group, cmd, iconName, label, title, onClick));
      }
    };

    // Group 1: Viewport navigation (Fullscreen / Fit / Window Zoom)
    const viewportBtns: HTMLButtonElement[] = [];
    pushIfVisible(viewportBtns, 'viewport', 'fullscreen', 'fullscreen', s.fullscreen, () =>
      cb._onFullscreen(),
    );
    pushIfVisible(viewportBtns, 'viewport', 'fit', 'fit', s.fit, () => this._config._viewer.fitExtents());
    pushIfVisible(viewportBtns, 'viewport', 'zoomWindow', 'zoomWindow', s.zoomWindow, () => {
      this._closeContextMenu();
      if (this._activeMeasureTool !== null) this._setActiveMeasureTool(null);
      if (this._activeAnnotationTool !== null) this._setActiveAnnotationTool(null);
      if (this._activePopover === 'measures' || this._activePopover === 'annotations') {
        this._closePopover();
      }
      const next = this._config._viewer.getTool() === 'zoom-window' ? 'pan' : 'zoom-window';
      this._config._viewer.setTool(next);
      this._windowZoomActive = next === 'zoom-window';
      this._syncActiveStates();
    });
    this._appendRailGroup(rail, viewportBtns, 'viewport');

    // Group 2: Interaction modes (Pan / Measure / Markup)
    const modeBtns: HTMLButtonElement[] = [];
    pushIfVisible(modeBtns, 'viewport', 'pan', 'pan', s.pan, () => this._enterPanMode());
    pushIfVisible(
      modeBtns,
      'measures',
      'measures',
      'measures',
      s.measures,
      () => this._toggleLeftToolPopover('measures'),
      true,
    );
    pushIfVisible(
      modeBtns,
      'annotations',
      'annotations',
      'annotations',
      s.annotations,
      () => this._toggleLeftToolPopover('annotations'),
      true,
    );
    this._appendRailGroup(rail, modeBtns);

    // Group 3: Appearance 1-click cycle (Dark -> Light -> Eye-Care Gray)
    if (!this._isItemHidden('viewport', 'bgColor')) {
      const bgBtn = this._makeRailButton(
        'viewport',
        'bgColor',
        themeModeIcon(this._bgMode),
        s.bgColor,
        s.bgCycleTooltip,
        () => {
          this._bgMode = cb._onCycleBackground();
          const modeLabel =
            this._bgMode === 'dark'
              ? s.bgDark
              : this._bgMode === 'light'
                ? s.bgLight
                : s.bgGray;
          bgBtn.title = `${s.bgColor}: ${modeLabel}`;
          bgBtn.setAttribute('data-xcad-bg-mode', this._bgMode);
          bgBtn.children[0]?.children[0]?.setAttribute('d', REMIX_ICON_PATHS[themeModeIcon(this._bgMode)]);
        },
      );
      bgBtn.setAttribute('data-xcad-bg-mode', this._bgMode);
      this._appendRailGroup(rail, [bgBtn]);
    }

    // Optional groups (hidden when toolbarHideItems.save=[] / isHideMarks=true)
    const optionalGroups: ReadonlyArray<[XCadToolbarGroupKey, RemixIconName, string]> = [
      ['save', 'save', s.save],
      ['tools', 'search', s.tools],
    ];
    for (const [group, iconName, label] of optionalGroups) {
      if (!this._isGroupHidden(group)) {
        this._appendRailGroup(
          rail,
          [
            this._makeRailButton(group, group, iconName, label, label, () =>
              this._togglePopover(group as Exclude<PopoverKind, null>),
            ),
          ],
          group,
        );
      }
    }

    if (rail.childElementCount > 0) {
      this._stageEl.appendChild(rail);
      this._railEl = rail;
    }

    // Top-right unified floating 2-button capsule (布局 | 图层)
    const showLayout = !this._isGroupHidden('layout');
    const showLayer = !this._isGroupHidden('layer');
    if (showLayout || showLayer) {
      const topRight = this._el('div', 'xcad-sdk-top-right', { 'data-xcad-bar': 'top-right' });
      const appendCapsule = (kind: 'layout' | 'layer', label: string) => {
        const capBtn = this._btn(
          'xcad-sdk-capsule',
          {
            'data-xcad-group': kind,
            'data-xcad-capsule': kind,
            'aria-expanded': 'false',
          },
          [this._icon(kind), label],
          () => {
            if (this._disposed) return;
            cb._onCommandTrigger(kind, kind);
            this._togglePopover(kind);
          },
        );
        this._buttonRefs.set(`${kind}:cap`, capBtn);
        topRight.appendChild(capBtn);
      };
      if (showLayout) appendCapsule('layout', s.layout);
      if (showLayout && showLayer) {
        topRight.appendChild(this._el('div', 'xcad-sdk-capsule-divider', { 'aria-hidden': 'true' }));
      }
      if (showLayer) appendCapsule('layer', s.layer);
      this._stageEl.appendChild(topRight);
      this._topRightEl = topRight;
    }

    this._syncActiveStates();
  }

  private _clearMeasureState(notify: boolean): void {
    this._measureArcStep = 0;
    if (this._activeMeasureTool !== null) {
      this._activeMeasureTool = null;
      this._scaleDrawerOpen = false;
      if (notify) this._config._callbacks._onSelectMeasureTool(null);
    }
  }

  private _clearAnnTool(): void {
    if (this._activeAnnotationTool !== null) {
      this._activeAnnotationTool = null;
      this._selectedStampId = null;
      this._config._ann.setActiveTool(null);
    }
  }

  private _bindCtxDoc(on: boolean): void {
    const m = on ? 'addEventListener' : 'removeEventListener';
    this._doc[m]('pointerdown', this._onCtxDocEvent, true);
    this._doc[m]('keydown', this._onCtxDocEvent, true);
  }

  _getActiveMode(): 'zoom-window' | 'measures' | 'annotations' | 'pan' {
    if (this._windowZoomActive) return 'zoom-window';
    if (this._activeAnnotationTool !== null) return 'annotations';
    if (this._activeMeasureTool !== null) return 'measures';
    return this._activePopover === 'annotations' || this._activePopover === 'measures'
      ? this._activePopover
      : 'pan';
  }

  _closeContextMenu(): boolean {
    if (!this._ctxMenuEl) return false;
    this._ctxMenuEl.remove();
    this._ctxMenuEl = null;
    this._bindCtxDoc(false);
    return true;
  }

  _openContextMenu(stageX: number, stageY: number): boolean {
    this._closeContextMenu();
    if (this._disposed) return false;
    const { _strings: s, _callbacks: cb } = this._config;
    const entries = (['measures', 'annotations'] as const).filter((id) => !this._isGroupHidden(id));
    if (!entries.length) return false;

    const itemBtns = entries.map((id) =>
      this._btn('xcad-sdk-ctx-item', { role: 'menuitem', 'data-xcad-ctx': id }, [this._icon(id), s[id]], () => {
        if (this._disposed) return;
        this._closeContextMenu();
        cb._onCommandTrigger(id, id);
        if (!this._disposed) this._toggleLeftToolPopover(id);
      }),
    );

    const menu = this._el('div', 'xcad-sdk-ctx-menu', { role: 'menu', 'data-xcad-ctx-menu': '1' }, itemBtns);
    menu.addEventListener('keydown', (ev) => {
      if (ev.key === 'Escape') {
        ev.preventDefault?.();
        ev.stopPropagation?.();
        this._closeContextMenu();
      } else if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
        ev.preventDefault?.();
        const activeEl =
          (this._stageEl.getRootNode?.() as Document | ShadowRoot | undefined)?.activeElement ??
          this._doc.activeElement;
        const idx = itemBtns.indexOf(activeEl as HTMLButtonElement);
        itemBtns[(idx + (ev.key === 'ArrowDown' ? 1 : itemBtns.length - 1)) % itemBtns.length]?.focus?.();
      }
    });

    this._stageEl.appendChild(menu);
    this._ctxMenuEl = menu;
    menu.style.left = `${clamp(Math.round(stageX), 8, (this._stageEl.clientWidth || 800) - Math.max(144, menu.offsetWidth || 144) - 8)}px`;
    menu.style.top = `${clamp(Math.round(stageY), 8, (this._stageEl.clientHeight || 600) - Math.max(entries.length * 32 + 10, menu.offsetHeight || entries.length * 32 + 10) - 8)}px`;
    this._bindCtxDoc(true);
    itemBtns[0]?.focus?.({ preventScroll: true });
    return true;
  }

  _enterPanMode(): void {
    this._closeContextMenu();
    this._windowZoomActive = false;
    this._scaleDrawerOpen = false;
    this._clearMeasureState(true);
    this._clearAnnTool();
    if (this._activePopover === 'measures' || this._activePopover === 'annotations') {
      this._closePopover();
    }
    this._config._callbacks._onPan();
    this._syncActiveStates();
  }

  private _toggleLeftToolPopover(target: 'measures' | 'annotations'): void {
    this._closeContextMenu();
    if (this._activePopover === target) {
      this._closePopover();
      return;
    }
    if (this._windowZoomActive) {
      this._windowZoomActive = false;
      this._config._callbacks._onPan();
    }
    if (target === 'measures') this._clearAnnTool();
    else this._clearMeasureState(true);
    this._activePopover = target;
    if (
      target === 'measures' &&
      this._activeMeasureTool === null &&
      !this._isItemHidden('measures', 'length')
    ) {
      this._activeMeasureTool = 'length';
      this._scaleDrawerOpen = false;
      this._config._callbacks._onSelectMeasureTool('length');
    }
    this._renderPopover(target);
  }

  /** Aligns left companion popovers and 3rd-column stamp picker top-edge collinearly with left rail. */
  _updateRailAlignment(): void {
    let topPx = 16;
    if (this._railEl) {
      const stageRect = this._stageEl.getBoundingClientRect?.();
      const railRect = this._railEl.getBoundingClientRect?.();
      if (stageRect && railRect && railRect.height > 0 && stageRect.height > 0) {
        topPx = Math.max(12, Math.round(railRect.top - stageRect.top));
      } else if (this._railEl.offsetTop || this._railEl.offsetHeight) {
        topPx = Math.max(
          12,
          Math.round((this._railEl.offsetTop || 0) - (this._railEl.offsetHeight || 0) * 0.5),
        );
      }
    }
    const maxHeightPx = Math.max(200, (this._stageEl.clientHeight || 600) - topPx - 16);
    const leftPop =
      this._activePopover !== 'layer' && this._activePopover !== 'layout'
        ? this._popoverEl
        : null;
    for (const panel of [leftPop, this._stampPopoverEl]) {
      if (panel) {
        panel.style.top = `${topPx}px`;
        panel.style.maxHeight = `${maxHeightPx}px`;
      }
    }
  }

  _setAnnotationStageHint(hintKey: string | null): void {
    if (this._annotationHintKey === hintKey) return;
    this._annotationHintKey = hintKey;
    if (this._activePopover === 'annotations') {
      const textEl = this._popoverEl?.querySelector?.('[data-xcad-ann-hint-text="1"]');
      if (textEl) textEl.textContent = this._resolveAnnotationHint();
    }
  }

  private _resolveAnnotationHint(): string {
    const hints = this._config._strings.annHints;
    return (
      (this._annotationHintKey && hints[this._annotationHintKey]) ||
      (this._activeAnnotationTool && hints[this._activeAnnotationTool]) ||
      hints.default ||
      ''
    );
  }

  private _closeStampPopover(): void {
    this._stampPickerOpen = false;
    this._stampPopoverEl?.remove();
    this._stampPopoverEl = null;
  }

  private _renderStampPopover(): void {
    this._stampPopoverEl?.remove();
    this._stampPopoverEl = null;
    if (!this._stampPickerOpen || this._activePopover !== 'annotations' || this._config._isHideToolbar) {
      return;
    }
    const { _strings: s, _ann: ann } = this._config;
    const grid = buildStampGrid(this._doc, ann.stampHooks.catalog ?? [], this._selectedStampId, (data) => {
      this._selectedStampId = data.stampPreset ?? null;
      ann.setSelectedStamp(data);
      this._renderStampPopover();
    });
    const header = this._buildPopoverHeader(s.annStampTitle, 'stamp', 'close', () =>
      this._closeStampPopover(),
    );
    const popover = this._el(
      'div',
      'xcad-sdk-stamp-popover',
      { 'data-xcad-stamp-popover': '1' },
      [header, grid],
    );
    this._stageEl.appendChild(popover);
    this._stampPopoverEl = popover;
    this._updateRailAlignment();
  }

  private _refreshIfOpen(kind: Exclude<PopoverKind, null>): void {
    if (this._activePopover === kind) this._renderPopover(kind);
    else this._syncActiveStates();
  }

  _setSceneData(layers: XCadLayerInfo[], layouts: XCadLayoutInfo[]): void {
    this._layers = layers;
    this._layouts = layouts;
    if (this._activePopover === 'layer' || this._activePopover === 'layout') {
      this._renderPopover(this._activePopover);
    }
  }

  _resetSceneState(): void {
    this._closeContextMenu();
    this._sceneGen += 1;
    this._searchQuery = '';
    this._layerFilterQuery = '';
    this._searchMatches = [];
    this._bookmarks = [];
    this._activeMeasureTool = null;
    this._activeAnnotationTool = null;
    this._selectedStampId = null;
    this._scaleDrawerOpen = false;
    this._windowZoomActive = false;
    this._measureArcStep = 0;
    if (
      this._activePopover === 'tools' ||
      this._activePopover === 'measures' ||
      this._activePopover === 'annotations'
    ) {
      this._renderPopover(this._activePopover);
    } else {
      this._syncActiveStates();
    }
  }

  _setFullscreen(active: boolean): void {
    const btn = this._buttonRefs.get('viewport:fullscreen');
    if (!btn) return;
    const s = this._config._strings;
    const tip = active ? s.exitFullscreen : s.fullscreen;
    btn.setAttribute('data-xcad-fullscreen', active ? '1' : '0');
    btn.setAttribute('aria-label', tip);
    btn.title = tip;
    btn.classList.remove('is-active');
    btn.children[0]?.children[0]?.setAttribute(
      'd',
      REMIX_ICON_PATHS[active ? 'fullscreenExit' : 'fullscreen'],
    );
    btn.blur?.();
  }

  _setWindowZoomActive(active: boolean): void {
    if (active) this._closeContextMenu();
    this._windowZoomActive = active;
    this._syncActiveStates();
  }

  _syncAnnotationTool(kind: MarkupKind | null): void {
    if (this._activeAnnotationTool === kind) return;
    this._activeAnnotationTool = kind;
    if (kind !== 'stamp') this._selectedStampId = null;
    if (kind !== null) {
      this._closeContextMenu();
      this._clearMeasureState(false);
      if (this._activePopover === 'measures') {
        this._closePopover();
        return;
      }
    }
    if (this._activePopover === 'annotations') {
      this._renderPopover('annotations');
    } else {
      this._syncActiveStates();
    }
  }

  _setActiveAnnotationTool(kind: MarkupKind | null): void {
    this._activeAnnotationTool = kind;
    if (kind !== 'stamp') this._selectedStampId = null;
    if (kind !== null) {
      this._windowZoomActive = false;
      this._clearMeasureState(true);
    }
    this._config._ann.setActiveTool(kind);
    this._refreshIfOpen('annotations');
  }

  _setActiveMeasureTool(tool: XCadMeasureToolKind | null): void {
    this._activeMeasureTool = tool;
    this._measureArcStep = 0;
    if (tool !== 'setProportion') this._scaleDrawerOpen = false;
    if (tool !== null) {
      this._windowZoomActive = false;
      this._clearAnnTool();
    }
    this._config._callbacks._onSelectMeasureTool(tool);
    this._refreshIfOpen('measures');
  }

  _setMeasureArcStep(pickedCount: number): void {
    const next = Math.max(0, Math.min(2, Math.round(pickedCount)));
    if (this._measureArcStep === next) return;
    this._measureArcStep = next;
    if (this._activePopover === 'measures' && this._measureHintTextEl) {
      this._measureHintTextEl.textContent = this._resolveMeasureHint();
    }
  }

  private _resolveMeasureHint(): string {
    const s = this._config._strings;
    if (this._scaleDrawerOpen) return s.measureHints.setProportion;
    const tool = this._activeMeasureTool ?? 'length';
    if (tool === 'arc') {
      if (this._measureArcStep === 1) return s.measureArcStep1;
      if (this._measureArcStep >= 2) return s.measureArcStep2;
    }
    return s.measureHints[tool];
  }

  private _togglePopover(target: Exclude<PopoverKind, null>): void {
    this._closeContextMenu();
    if (this._activePopover === target) {
      this._closePopover();
      return;
    }
    this._activePopover = target;
    this._renderPopover(target);
  }

  _closePopover(): void {
    this._activePopover = null;
    this._popoverEl?.remove();
    this._popoverEl = null;
    this._measureHintTextEl = null;
    this._closeStampPopover();
    this._syncActiveStates();
  }

  _isSnapPickingActive(): boolean {
    return !this._windowZoomActive;
  }

  private _syncActiveStates(): void {
    const measureOn = this._activePopover === 'measures' || this._activeMeasureTool !== null;
    const annotOn = this._activePopover === 'annotations' || this._activeAnnotationTool !== null;
    const crosshair = this._windowZoomActive || measureOn || annotOn;
    this._stageEl.setAttribute('data-xcad-cursor', crosshair ? 'crosshair' : 'grab');
    this._config._callbacks._onModeStateChange?.();
    const setActive = (key: string, active: boolean) => {
      this._buttonRefs.get(key)?.classList.toggle('is-active', active);
    };
    setActive('viewport:zoomWindow', this._windowZoomActive);
    setActive('viewport:pan', !this._windowZoomActive && !measureOn && !annotOn);
    setActive('measures:measures', measureOn);
    setActive('annotations:annotations', annotOn);
    setActive('viewport:bgColor', false);
    setActive('save:save', this._activePopover === 'save');
    setActive('tools:tools', this._activePopover === 'tools');
    for (const kind of ['layer', 'layout'] as const) {
      const cap = this._buttonRefs.get(`${kind}:cap`);
      if (cap) {
        const expanded = this._activePopover === kind;
        cap.classList.toggle('is-active', expanded);
        cap.setAttribute('aria-expanded', String(expanded));
      }
    }
  }

  private _input(
    cls: string,
    attrs: Record<string, string>,
    value: string,
    placeholder?: string,
  ): HTMLInputElement {
    const inp = this._el('input', cls, attrs);
    inp.type = 'text';
    if (placeholder !== undefined) inp.placeholder = placeholder;
    inp.value = value;
    return inp;
  }

  private _buildPopoverHeader(
    title: string,
    titleIcon: RemixIconName | null,
    closeIcon: 'close' | 'collapseLeft',
    onClose: () => void,
    extraAction?: HTMLElement,
  ): HTMLDivElement {
    return buildPopoverHeader(
      this._doc,
      title,
      titleIcon,
      closeIcon,
      closeIcon === 'collapseLeft' ? this._config._strings.collapse : this._config._strings.close,
      onClose,
      'data-xcad-popover-close',
      extraAction,
    );
  }

  private _renderPopover(kind: Exclude<PopoverKind, null>): void {
    this._popoverEl?.remove();
    this._popoverEl = null;
    this._measureHintTextEl = null;
    const { _strings: s, _callbacks: cb } = this._config;
    const isRightPanel = kind === 'layer' || kind === 'layout';
    const popover = this._el(
      'div',
      `xcad-sdk-popover ${POPOVER_MODIFIER_CLASS[kind]}`,
      { 'data-xcad-popover': kind },
    );
    const close = () => this._closePopover();
    const radioGroup = (label?: string) => ({
      role: 'radiogroup',
      ...(label ? { 'aria-label': label } : {}),
    });

    if (kind === 'measures') {
      popover.appendChild(
        this._buildPopoverHeader(s.measures, 'measures', 'close', () => this._enterPanMode()),
      );
      const body = this._el('div', 'xcad-sdk-popover-body');
      const grid = this._el('div', 'xcad-sdk-grid-2', radioGroup(s.measures));
      const measureTools: ReadonlyArray<[XCadMeasureToolKind, string, RemixIconName]> = [
        ['length', s.measureLength, 'measureLength'],
        ['area', s.measureArea, 'measureArea'],
        ['coordinate', s.measureCoord, 'measureCoord'],
        ['arc', s.measureArc, 'measureArc'],
        ['angle', s.measureAngle, 'measureAngle'],
        ['setProportion', s.measureProportion, 'measureScale'],
      ];
      for (const [toolId, label, iconName] of measureTools) {
        if (this._isItemHidden('measures', toolId)) continue;
        const active =
          toolId === 'setProportion'
            ? this._scaleDrawerOpen
            : !this._scaleDrawerOpen && this._activeMeasureTool === toolId;
        grid.appendChild(
          this._radioBtn(
            'xcad-sdk-tool-tile',
            active,
            { 'data-xcad-cmd': toolId, 'data-xcad-measure-tool': toolId },
            [this._icon(iconName), label],
            () => {
              cb._onCommandTrigger('measures', toolId);
              if (toolId === 'setProportion') {
                this._scaleDrawerOpen = !this._scaleDrawerOpen;
                this._renderPopover('measures');
              } else {
                this._scaleDrawerOpen = false;
                this._setActiveMeasureTool(this._activeMeasureTool === toolId ? null : toolId);
              }
            },
          ),
        );
      }
      body.appendChild(grid);

      const hintTextEl = this._el(
        'span',
        undefined,
        { 'data-xcad-measure-hint-text': '1' },
        [this._resolveMeasureHint()],
      );
      this._measureHintTextEl = hintTextEl;
      body.appendChild(
        this._el('div', 'xcad-sdk-hint-strip', { 'data-xcad-measure-hint': '1' }, [
          this._icon('info'),
          hintTextEl,
        ]),
      );

      if (this._scaleDrawerOpen) {
        const input = this._el('input', 'xcad-sdk-scale-input', {
          'data-xcad-measure-scale-input': '1',
        });
        input.type = 'number';
        input.step = 'any';
        input.min = '0.0001';
        input.value = String(this._config._getProportion());
        const applyScale = () => {
          const parsed = Number.parseFloat(input.value);
          if (Number.isFinite(parsed) && parsed > 0) {
            cb._onSetProportion(parsed);
            this._scaleDrawerOpen = false;
            this._renderPopover('measures');
          }
        };
        input.addEventListener('keydown', (ev) => {
          if (ev.key === 'Enter') {
            ev.preventDefault();
            applyScale();
          }
        });
        body.appendChild(
          this._el('div', 'xcad-sdk-section-sep', { 'data-xcad-measure-scale-drawer': '1' }, [
            this._el('div', 'xcad-sdk-scale-row', [
              this._el('div', 'xcad-sdk-scale-box', [
                this._el('span', 'xcad-sdk-scale-prefix', ['1 :']),
                input,
              ]),
              this._btn(
                'xcad-sdk-btn',
                { 'data-xcad-measure-scale-apply': '1' },
                [s.measureProportionApply],
                applyScale,
              ),
            ]),
          ]),
        );
      }
      popover.appendChild(body);
    } else if (kind === 'annotations') {
      popover.appendChild(
        this._buildPopoverHeader(s.annotations, 'freehand', 'close', () => this._enterPanMode()),
      );
      const body = this._el('div', 'xcad-sdk-popover-body');
      const grid = this._el('div', 'xcad-sdk-grid-3', radioGroup(s.annotations));
      for (const [toolId, iconName, iconClass] of CORE_MARKUP_TOOLS) {
        if (this._isItemHidden('annotations', toolId)) continue;
        grid.appendChild(
          this._radioBtn(
            'xcad-sdk-tool-tile',
            this._activeAnnotationTool === toolId,
            { 'data-xcad-cmd': toolId, 'data-xcad-ann-tool': toolId },
            [this._icon(iconName, iconClass), s.annKinds[toolId] ?? toolId],
            () => {
              cb._onCommandTrigger('annotations', toolId);
              if (toolId === 'stamp') {
                if (this._activeAnnotationTool === 'stamp') {
                  this._stampPickerOpen = !this._stampPickerOpen;
                  if (this._stampPickerOpen) this._renderStampPopover();
                  else this._closeStampPopover();
                } else {
                  this._stampPickerOpen = true;
                  this._setActiveAnnotationTool('stamp');
                }
              } else {
                this._closeStampPopover();
                this._setActiveAnnotationTool(this._activeAnnotationTool === toolId ? null : toolId);
              }
            },
          ),
        );
      }
      if (!this._isItemHidden('annotations', 'toggleVisibility')) {
        const toggleLabel = this._annotationsVisible ? s.annHide : s.annShow;
        grid.appendChild(
          this._btn(
            'xcad-sdk-tool-tile',
            { 'data-xcad-cmd': 'toggleVisibility', 'aria-label': toggleLabel },
            [this._icon(this._annotationsVisible ? 'eyeOff' : 'eye'), toggleLabel],
            () => {
              this._annotationsVisible = cb._onToggleAnnotationsVisible();
              this._renderPopover('annotations');
            },
          ),
        );
      }
      if (grid.childElementCount > 0) body.appendChild(grid);

      // 8-color semantic palette + 4 stroke widths below the 3x4 grid and above hint strip
      const styleSection = this._el('div', 'xcad-sdk-section-sep');
      if (!this._isItemHidden('annotations', 'color')) {
        const colorRow = this._el('div', 'xcad-sdk-color-row', radioGroup(s.annColor));
        for (const colorKey of SDK_ANNOTATION_COLORS) {
          const dot = this._el('span', 'xcad-sdk-swatch-dot');
          dot.style.background = `var(--m-${colorKey})`;
          colorRow.appendChild(
            this._radioBtn(
              'xcad-sdk-swatch-btn',
              this._activeAnnotationColor === colorKey,
              {
                'aria-label': s.annColorLabels[colorKey] ?? colorKey,
                'data-xcad-ann-color': colorKey,
              },
              [dot],
              () => {
                this._activeAnnotationColor = colorKey;
                this._config._ann.setColor(colorKey);
                this._renderPopover('annotations');
              },
            ),
          );
        }
        styleSection.appendChild(colorRow);
      }
      if (!this._isItemHidden('annotations', 'lineWidth')) {
        const widthRow = this._el('div', 'xcad-sdk-grid-4', radioGroup(s.annLineWidth));
        for (const px of SDK_ANNOTATION_LINE_WIDTHS) {
          widthRow.appendChild(
            this._radioBtn(
              'xcad-sdk-width-btn',
              this._activeLineWidth === px,
              { 'data-xcad-ann-width': String(px) },
              [`${px}px`],
              () => {
                this._activeLineWidth = px;
                this._config._ann.setLineWidth(px);
                this._renderPopover('annotations');
              },
            ),
          );
        }
        styleSection.appendChild(widthRow);
      }
      if (styleSection.childElementCount > 0) body.appendChild(styleSection);

      if (this._activeAnnotationTool === 'rev-cloud-leader') {
        const shapeGrid = this._el('div', 'xcad-sdk-grid-3', radioGroup());
        for (const [shapeId, iconName, iconClass] of REVIEW_REGION_SHAPES) {
          shapeGrid.appendChild(
            this._radioBtn(
              'xcad-sdk-chip-btn',
              this._reviewShape === shapeId,
              { 'data-xcad-review-shape': shapeId },
              [this._icon(iconName, iconClass), s.annReviewShapes[shapeId] ?? shapeId],
              () => {
                this._reviewShape = shapeId;
                this._config._ann.setReviewShape(shapeId);
                this._renderPopover('annotations');
              },
            ),
          );
        }
        const borderGrid = this._el('div', 'xcad-sdk-grid-3', radioGroup());
        for (const borderStyle of REVIEW_BORDER_STYLES) {
          borderGrid.appendChild(
            this._radioBtn(
              'xcad-sdk-chip-btn',
              this._reviewBorder === borderStyle,
              { 'data-xcad-review-border': borderStyle },
              [s.annReviewBorders[borderStyle] ?? borderStyle],
              () => {
                this._reviewBorder = borderStyle;
                this._config._ann.setReviewBorderStyle(borderStyle);
                this._renderPopover('annotations');
              },
            ),
          );
        }
        body.appendChild(
          this._el('div', 'xcad-sdk-section-sep', { 'data-xcad-review-options': '1' }, [
            this._el('span', 'xcad-sdk-section-label', [s.annReviewShapeLabel]),
            shapeGrid,
            this._el('span', 'xcad-sdk-section-label', [s.annReviewBorderLabel]),
            borderGrid,
          ]),
        );
      }

      body.appendChild(
        this._el('div', 'xcad-sdk-hint-strip', { 'data-xcad-ann-hint': '1' }, [
          this._icon('info'),
          this._el('span', undefined, { 'data-xcad-ann-hint-text': '1' }, [
            this._resolveAnnotationHint(),
          ]),
        ]),
      );
      popover.appendChild(body);
    } else if (kind === 'save') {
      popover.appendChild(this._buildPopoverHeader(s.save, 'save', 'collapseLeft', close));
      const grid = this._el('div', 'xcad-sdk-grid-2');
      const saveActions: ReadonlyArray<[string, RemixIconName, string, () => void]> = [
        ['screenshot', 'camera', s.screenshot, () => cb._onScreenshot()],
        ['print', 'save', s.print, () => typeof window !== 'undefined' && window.print?.()],
      ];
      for (const [cmd, iconName, label, action] of saveActions) {
        if (!this._isItemHidden('save', cmd)) {
          grid.appendChild(
            this._btn('xcad-sdk-tool-tile', { 'data-xcad-cmd': cmd }, [this._icon(iconName), label], () => {
              cb._onCommandTrigger('save', cmd);
              action();
            }),
          );
        }
      }
      popover.appendChild(this._el('div', 'xcad-sdk-popover-body', [grid]));
    } else if (kind === 'tools') {
      popover.appendChild(this._buildPopoverHeader(s.tools, 'search', 'collapseLeft', close));
      const body = this._el('div', 'xcad-sdk-popover-body');
      if (!this._isItemHidden('tools', 'search')) {
        const searchInput = this._input(
          'xcad-sdk-input',
          { 'data-xcad-search-input': '1' },
          this._searchQuery,
          s.searchPlaceholder,
        );
        const resultsEl = this._el('div', undefined, { 'data-xcad-search-results': '1' });
        const drawMatches = (matches: TextSearchMatch[]) => {
          resultsEl.textContent = '';
          while (resultsEl.children.length > 0) resultsEl.children[resultsEl.children.length - 1]?.remove();
          if (this._searchQuery.trim() && !matches.length) {
            resultsEl.appendChild(this._el('div', 'xcad-sdk-row', [s.searchEmpty]));
            return;
          }
          for (const hit of matches.slice(0, 30)) {
            const row = this._el(
              'div',
              'xcad-sdk-row',
              { 'data-xcad-search-hit': String(hit.runIndex) },
              [hit.text],
            );
            row.addEventListener('click', () => {
              if (!this._disposed) {
                void this._config._viewer.flyToRteBbox(hit.runBboxRte, { durationMs: 160, padding: 2 });
              }
            });
            resultsEl.appendChild(row);
          }
        };
        searchInput.addEventListener('input', () => {
          const query = (this._searchQuery = searchInput.value);
          const gen = this._sceneGen;
          if (!query.trim()) {
            this._searchMatches = [];
            drawMatches([]);
            return;
          }
          void cb._onSearchText(query).then((matches) => {
            if (!this._disposed && this._sceneGen === gen && this._searchQuery === query) {
              this._searchMatches = matches;
              drawMatches(matches);
            }
          });
        });
        drawMatches(this._searchMatches);
        body.appendChild(searchInput);
        body.appendChild(resultsEl);
      }
      if (!this._isItemHidden('tools', 'bookmarks')) {
        const section = this._el('div', 'xcad-sdk-section-sep', [
          this._btn(
            'xcad-sdk-btn',
            { 'data-xcad-cmd': 'bookmarkAdd' },
            [this._icon('bookmark'), s.bookmarkAdd],
            () => {
              this._bookmarks.push(cb._onAddBookmark());
              this._renderPopover('tools');
            },
          ),
        ]);
        for (const bm of this._bookmarks) {
          const row = this._el('div', 'xcad-sdk-row', [bm.name]);
          row.addEventListener('click', () => {
            if (!this._disposed) {
              this._config._viewer.setCameraView(bm.centerX, bm.centerY, bm.scale);
            }
          });
          section.appendChild(row);
        }
        body.appendChild(section);
      }
      popover.appendChild(body);
    } else if (kind === 'layer') {
      popover.appendChild(
        this._buildPopoverHeader(`${s.layerListTitle} (${this._layers.length})`, null, 'close', close),
      );
      const allCheckbox = this._el('input', 'xcad-sdk-sr-only', {
        'aria-label': s.layerAll,
        'data-xcad-layer-all': '1',
      });
      allCheckbox.type = 'checkbox';
      allCheckbox.checked = this._layers.length > 0 && this._layers.every((l) => l.status);
      const toggleAll = (v: boolean) => {
        cb._onToggleAllLayers(v);
        this._renderPopover('layer');
      };
      allCheckbox.addEventListener('change', () => toggleAll(allCheckbox.checked));
      const filterInput = this._input(
        'xcad-sdk-input',
        { 'aria-label': s.layerFilterPlaceholder, 'data-xcad-layer-filter': '1' },
        this._layerFilterQuery,
        s.layerFilterPlaceholder,
      );
      popover.appendChild(
        this._el('div', 'xcad-sdk-layer-toolbar', [
          allCheckbox,
          this._el('div', 'xcad-sdk-layer-filter-wrap', [filterInput]),
          this._btn('xcad-sdk-btn', { 'data-xcad-layer-show-all': '1' }, [s.layerShowAll], () =>
            toggleAll(true),
          ),
          this._btn('xcad-sdk-btn', { 'data-xcad-layer-hide-all': '1' }, [s.layerHideAll], () =>
            toggleAll(false),
          ),
        ]),
      );
      const listEl = this._el('div', 'xcad-sdk-list');
      const drawLayers = () => {
        listEl.textContent = '';
        while (listEl.children.length > 0) listEl.children[listEl.children.length - 1]?.remove();
        const q = this._layerFilterQuery.trim().toLowerCase();
        const filtered = q
          ? this._layers.filter((l) => l.name.toLowerCase().includes(q))
          : this._layers;
        if (!filtered.length) {
          listEl.appendChild(this._el('div', 'xcad-sdk-row', [s.layerEmpty]));
          return;
        }
        for (const layer of filtered) {
          const swatch = this._el('span', 'xcad-sdk-swatch');
          swatch.style.background = `rgba(${layer.color[0]},${layer.color[1]},${layer.color[2]},${(layer.color[3] / 255).toFixed(2)})`;
          const nameEl = this._el('span', 'xcad-sdk-layer-name', [layer.name]);
          nameEl.title = layer.name;
          listEl.appendChild(
            this._btn(
              `xcad-sdk-layer-row${layer.status ? '' : ' is-hidden'}`,
              {
                'data-xcad-layer-id': String(layer.id),
                'data-xcad-layer-hidden': String(!layer.status),
                'aria-pressed': String(layer.status),
              },
              [
                this._el('span', 'xcad-sdk-layer-left', [swatch, nameEl]),
                this._icon(layer.status ? 'eye' : 'eyeOff', 'xcad-sdk-layer-eye'),
              ],
              () => cb._onToggleLayer(layer.id, !layer.status),
            ),
          );
        }
      };
      filterInput.addEventListener('input', () => {
        this._layerFilterQuery = filterInput.value;
        drawLayers();
      });
      drawLayers();
      popover.appendChild(listEl);
    } else if (kind === 'layout') {
      popover.appendChild(
        this._buildPopoverHeader(
          `${s.layoutListTitle} (${this._layouts.length})`,
          null,
          'close',
          close,
        ),
      );
      const listEl = this._el('div', 'xcad-sdk-list', {
        role: 'listbox',
        'aria-label': s.layoutListTitle,
      });
      if (!this._layouts.length) {
        listEl.appendChild(this._el('div', 'xcad-sdk-row', [s.layoutEmpty]));
      } else {
        for (const layout of this._layouts) {
          listEl.appendChild(
            this._btn(
              `xcad-sdk-layout-row${layout.isActive ? ' is-active' : ''}`,
              {
                role: 'option',
                'aria-selected': String(layout.isActive),
                'data-xcad-layout-global': layout.globalName,
                'data-xcad-layout-id': String(layout.id),
              },
              [
                this._el('span', 'xcad-sdk-layer-name', { title: layout.nickName }, [layout.nickName]),
                layout.isActive ? this._icon('check', 'xcad-sdk-layout-check') : null,
              ],
              () => {
                cb._onSelectLayout(layout);
                close();
              },
            ),
          );
        }
      }
      popover.appendChild(listEl);
    }

    this._stageEl.appendChild(popover);
    this._popoverEl = popover;
    if (!isRightPanel) this._updateRailAlignment();
    if (kind === 'annotations' && this._activeAnnotationTool === 'stamp' && this._stampPickerOpen) {
      this._renderStampPopover();
    } else {
      this._closeStampPopover();
    }
    this._syncActiveStates();
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this._closeContextMenu();
    this._doc.removeEventListener('keydown', this._onKeyDown);
    this._closePopover();
    this._railEl?.remove();
    this._topRightEl?.remove();
    this._railEl = null;
    this._topRightEl = null;
    this._measureHintTextEl = null;
    this._buttonRefs.clear();
  }
}
