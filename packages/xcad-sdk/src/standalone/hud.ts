import type { TextSearchMatch } from 'xcad-wasm-worker';
import { MARKUP_KINDS, type MarkupKind } from '../markup/types.js';
import {
  SDK_ANNOTATION_COLORS,
  SDK_ANNOTATION_LINE_WIDTHS,
  isStageActiveForDoc,
} from './annotations-engine.js';
import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadBackgroundMode,
  XCadLayerInfo,
  XCadLayoutInfo,
  XCadMeasureToolKind,
  XCadToolbarGroupKey,
  XCadToolbarHideItems,
} from './types.js';

export interface HudCallbacks {
  onFit(): void;
  onToggleWindowZoom(): boolean;
  onToggleFullscreen(): void;
  onCycleBackground(): XCadBackgroundMode;
  onSelectMeasureTool(tool: XCadMeasureToolKind | null): void;
  onApplyProportion(value: number): number;
  onClearMeasures(): void;
  onToggleAnnotationsVisible(): boolean;
  onSelectAnnotationTool(kind: MarkupKind | null): void;
  onSelectAnnotationColor(color: string): void;
  onSelectAnnotationLineWidth(px: number): void;
  onScreenshot(): void;
  onPrint(): void;
  onSearchText(query: string): Promise<TextSearchMatch[]>;
  onFlyToSearchMatch(match: TextSearchMatch): void;
  onAddBookmark(): { name: string; centerX: number; centerY: number; scale: number };
  onJumpBookmark(bm: { centerX: number; centerY: number; scale: number }): void;
  onToggleLayer(layerId: number, visible: boolean): void;
  onToggleAllLayers(visible: boolean): void;
  onSelectLayout(layout: XCadLayoutInfo): void;
  onCommandTrigger(group: XCadToolbarGroupKey, command: string): void;
}

export interface HudConfig {
  strings: XCadSdkStrings;
  toolbarHideItems: XCadToolbarHideItems;
  isHideMarks: boolean;
  isHideToolbar: boolean;
  getProportion: () => number;
  callbacks: HudCallbacks;
}

const SVG_NS = 'http://www.w3.org/2000/svg';

const ICONS: Record<string, string> = {
  fit: 'M3 8V3h5M21 8V3h-5M3 16v5h5M21 16v5h-5',
  zoomWindow: 'M4 4h10v10H4zM14 14l6 6',
  fullscreen: 'M8 3H3v5M16 3h5v5M8 21H3v-5M16 21h5v-5',
  bgColor: 'M12 3a9 9 0 1 0 9 9 9 9 0 0 0-9-9zm0 2v14',
  measures: 'M3 17L17 3l4 4L7 21H3v-4zM12 8l2 2M9 11l2 2',
  annotations: 'M4 20h4l10-10-4-4L4 16v4zM14 6l4 4',
  save: 'M5 4h11l3 3v13H5V4zm3 0v5h7V4M8 20v-6h8v6',
  tools: 'M11 4a7 7 0 1 0 4.9 12l4.1 4.1',
  layer: 'M12 3l9 5-9 5-9-5 9-5zm-9 9l9 5 9-5',
  layout: 'M4 4h16v16H4V4zm0 6h16M10 10v10',
};

function createSvgIcon(doc: Document, name: string): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  const path = doc.createElementNS(SVG_NS, 'path');
  path.setAttribute('d', ICONS[name] ?? ICONS.fit!);
  svg.appendChild(path);
  return svg;
}

export function isToolbarGroupHidden(
  group: XCadToolbarGroupKey,
  toolbarHideItems: XCadToolbarHideItems,
  isHideMarks: boolean,
  isHideToolbar: boolean,
): boolean {
  if (isHideToolbar) return true;
  if (group === 'tools' && isHideMarks) return true;
  const entry = toolbarHideItems[group];
  if (Array.isArray(entry) && entry.length === 0) return true;
  return false;
}

export function isToolbarItemHidden(
  group: XCadToolbarGroupKey,
  item: string,
  toolbarHideItems: XCadToolbarHideItems,
  isHideMarks: boolean,
  isHideToolbar: boolean,
): boolean {
  if (isToolbarGroupHidden(group, toolbarHideItems, isHideMarks, isHideToolbar)) {
    return true;
  }
  const entry = toolbarHideItems[group];
  return Array.isArray(entry) && entry.includes(item);
}

type ActivePopover = 'measures' | 'annotations' | 'save' | 'tools' | 'layer' | 'layout' | null;

/**
 * Zero-framework native DOM + inline SVG `6+2` HUD scoped strictly inside `.xcad-sdk-stage`.
 */
export class XCadSdkHud {
  private readonly stageEl: HTMLElement;
  private readonly doc: Document;
  private readonly cfg: HudConfig;

  private leftRailEl: HTMLDivElement | null = null;
  private topRightEl: HTMLDivElement | null = null;
  private popoverEl: HTMLDivElement | null = null;
  private activePopover: ActivePopover = null;
  private activeMeasureTool: XCadMeasureToolKind | null = null;
  private activeAnnotationTool: MarkupKind | null = null;
  private activeAnnotationColor: string = SDK_ANNOTATION_COLORS[0];
  private activeAnnotationLineWidth = 2;
  private annotationsVisible = true;
  private bgMode: XCadBackgroundMode = 'dark';
  private layers: XCadLayerInfo[] = [];
  private layouts: XCadLayoutInfo[] = [];
  private bookmarks: Array<{ name: string; centerX: number; centerY: number; scale: number }> = [];
  private lastSearchQuery = '';
  private lastSearchMatches: TextSearchMatch[] = [];
  private sceneGeneration = 0;
  private readonly buttonRefs = new Map<string, HTMLButtonElement>();
  private readonly onKeyDownBound: (ev: KeyboardEvent) => void;
  private disposed = false;

  constructor(stageEl: HTMLElement, cfg: HudConfig) {
    this.stageEl = stageEl;
    this.doc = stageEl.ownerDocument ?? document;
    this.cfg = cfg;
    this.onKeyDownBound = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && isStageActiveForDoc(this.stageEl, ev.target)) {
        if (this.activePopover !== null) {
          this.closePopover();
        }
        if (this.activeMeasureTool !== null) {
          this.setActiveMeasureTool(null);
        }
      }
    };
    this.doc.addEventListener('keydown', this.onKeyDownBound);
    this.mountBars();
  }

  private isGroupHidden(group: XCadToolbarGroupKey): boolean {
    return isToolbarGroupHidden(
      group,
      this.cfg.toolbarHideItems,
      this.cfg.isHideMarks,
      this.cfg.isHideToolbar,
    );
  }

  private isItemHidden(group: XCadToolbarGroupKey, item: string): boolean {
    return isToolbarItemHidden(
      group,
      item,
      this.cfg.toolbarHideItems,
      this.cfg.isHideMarks,
      this.cfg.isHideToolbar,
    );
  }

  private makeRailBtn(
    group: XCadToolbarGroupKey,
    cmd: string,
    iconName: string,
    title: string,
    onClick: () => void,
    isPrimaryEntry = true,
  ): HTMLButtonElement {
    const btn = this.doc.createElement('button');
    btn.type = 'button';
    btn.className = 'xcad-sdk-btn';
    btn.title = title;
    btn.setAttribute('aria-label', title);
    btn.setAttribute('data-xcad-group', group);
    btn.setAttribute('data-xcad-cmd', cmd);
    if (isPrimaryEntry) {
      btn.setAttribute('data-xcad-entry', cmd);
    }
    btn.appendChild(createSvgIcon(this.doc, iconName));
    btn.addEventListener('click', () => {
      if (this.disposed) return;
      this.cfg.callbacks.onCommandTrigger(group, cmd);
      onClick();
    });
    this.buttonRefs.set(`${group}:${cmd}`, btn);
    return btn;
  }

  private mountBars(): void {
    if (this.cfg.isHideToolbar) return;
    const s = this.cfg.strings;

    // 1. Left Rail
    const rail = this.doc.createElement('div');
    rail.className = 'xcad-sdk-left-rail';
    rail.setAttribute('data-xcad-bar', 'left');

    // Group: viewport (fit, zoomWindow, fullscreen, bgColor)
    if (!this.isGroupHidden('viewport')) {
      const grp = this.doc.createElement('div');
      grp.className = 'xcad-sdk-group';
      grp.setAttribute('data-xcad-group', 'viewport');
      if (!this.isItemHidden('viewport', 'fit')) {
        grp.appendChild(
          this.makeRailBtn('viewport', 'fit', 'fit', s.fit, () => {
            this.cfg.callbacks.onFit();
          }),
        );
      }
      if (!this.isItemHidden('viewport', 'zoomWindow')) {
        grp.appendChild(
          this.makeRailBtn('viewport', 'zoomWindow', 'zoomWindow', s.zoomWindow, () => {
            const active = this.cfg.callbacks.onToggleWindowZoom();
            this.buttonRefs.get('viewport:zoomWindow')?.classList.toggle('is-active', active);
          }),
        );
      }
      if (!this.isItemHidden('viewport', 'fullscreen')) {
        grp.appendChild(
          this.makeRailBtn('viewport', 'fullscreen', 'fullscreen', s.fullscreen, () => {
            this.cfg.callbacks.onToggleFullscreen();
          }),
        );
      }
      if (!this.isItemHidden('viewport', 'bgColor')) {
        grp.appendChild(
          this.makeRailBtn('viewport', 'bgColor', 'bgColor', s.bgColor, () => {
            this.bgMode = this.cfg.callbacks.onCycleBackground();
            const btn = this.buttonRefs.get('viewport:bgColor');
            if (btn) {
              const modeLabel =
                this.bgMode === 'dark'
                  ? s.bgDark
                  : this.bgMode === 'light'
                    ? s.bgLight
                    : s.bgMonochrome;
              btn.title = `${s.bgColor}: ${modeLabel}`;
              btn.setAttribute('data-xcad-bg-mode', this.bgMode);
            }
          }),
        );
      }
      if (grp.childElementCount > 0) {
        rail.appendChild(grp);
      }
    }

    // Group: measures
    if (!this.isGroupHidden('measures')) {
      const grp = this.doc.createElement('div');
      grp.className = 'xcad-sdk-group';
      grp.setAttribute('data-xcad-group', 'measures');
      grp.appendChild(
        this.makeRailBtn('measures', 'measures', 'measures', s.measures, () => {
          this.togglePopover('measures');
        }),
      );
      rail.appendChild(grp);
    }

    // Group: annotations
    if (!this.isGroupHidden('annotations')) {
      const grp = this.doc.createElement('div');
      grp.className = 'xcad-sdk-group';
      grp.setAttribute('data-xcad-group', 'annotations');
      grp.appendChild(
        this.makeRailBtn('annotations', 'annotations', 'annotations', s.annotations, () => {
          this.togglePopover('annotations');
        }),
      );
      rail.appendChild(grp);
    }

    // Group: save (optional; hidden when toolbarHideItems: { save: [] })
    if (!this.isGroupHidden('save')) {
      const grp = this.doc.createElement('div');
      grp.className = 'xcad-sdk-group';
      grp.setAttribute('data-xcad-group', 'save');
      grp.appendChild(
        this.makeRailBtn('save', 'save', 'save', s.save, () => {
          this.togglePopover('save');
        }),
      );
      rail.appendChild(grp);
    }

    // Group: tools (optional; hidden when isHideMarks: true or toolbarHideItems: { tools: [] })
    if (!this.isGroupHidden('tools')) {
      const grp = this.doc.createElement('div');
      grp.className = 'xcad-sdk-group';
      grp.setAttribute('data-xcad-group', 'tools');
      grp.appendChild(
        this.makeRailBtn('tools', 'tools', 'tools', s.tools, () => {
          this.togglePopover('tools');
        }),
      );
      rail.appendChild(grp);
    }

    if (rail.childElementCount > 0) {
      this.leftRailEl = rail;
      this.stageEl.appendChild(rail);
    }

    // 2. Top-Right 2 Capsules: layer & layout
    const topRight = this.doc.createElement('div');
    topRight.className = 'xcad-sdk-top-right';
    topRight.setAttribute('data-xcad-bar', 'top-right');

    if (!this.isGroupHidden('layer')) {
      const btn = this.doc.createElement('button');
      btn.type = 'button';
      btn.className = 'xcad-sdk-capsule';
      btn.setAttribute('data-xcad-group', 'layer');
      btn.setAttribute('data-xcad-capsule', 'layer');
      btn.appendChild(createSvgIcon(this.doc, 'layer'));
      const label = this.doc.createElement('span');
      label.textContent = s.layer;
      btn.appendChild(label);
      btn.addEventListener('click', () => {
        if (this.disposed) return;
        this.cfg.callbacks.onCommandTrigger('layer', 'layer');
        this.togglePopover('layer');
      });
      this.buttonRefs.set('layer:capsule', btn);
      topRight.appendChild(btn);
    }

    if (!this.isGroupHidden('layout')) {
      const btn = this.doc.createElement('button');
      btn.type = 'button';
      btn.className = 'xcad-sdk-capsule';
      btn.setAttribute('data-xcad-group', 'layout');
      btn.setAttribute('data-xcad-capsule', 'layout');
      btn.appendChild(createSvgIcon(this.doc, 'layout'));
      const label = this.doc.createElement('span');
      label.textContent = s.layout;
      btn.appendChild(label);
      btn.addEventListener('click', () => {
        if (this.disposed) return;
        this.cfg.callbacks.onCommandTrigger('layout', 'layout');
        this.togglePopover('layout');
      });
      this.buttonRefs.set('layout:capsule', btn);
      topRight.appendChild(btn);
    }

    if (topRight.childElementCount > 0) {
      this.topRightEl = topRight;
      this.stageEl.appendChild(topRight);
    }
  }

  setSceneData(layers: XCadLayerInfo[], layouts: XCadLayoutInfo[]): void {
    this.layers = layers;
    this.layouts = layouts;
    if (this.activePopover === 'layer' || this.activePopover === 'layout') {
      this.renderPopover(this.activePopover);
    }
  }

  /** Resets scene-scoped HUD state (search query/results, bookmarks, active measure tool) on hot `render()`. */
  resetSceneState(): void {
    this.sceneGeneration += 1;
    this.lastSearchQuery = '';
    this.lastSearchMatches = [];
    this.bookmarks = [];
    this.activeMeasureTool = null;
    this.activeAnnotationTool = null;
    if (this.activePopover === 'tools' || this.activePopover === 'measures' || this.activePopover === 'annotations') {
      this.renderPopover(this.activePopover);
    } else {
      this.syncActiveButtonStates();
    }
  }

  syncAnnotationTool(kind: MarkupKind | null): void {
    if (this.activeAnnotationTool === kind) return;
    this.activeAnnotationTool = kind;
    if (kind !== null && this.activeMeasureTool !== null) {
      this.activeMeasureTool = null;
    }
    if (this.activePopover === 'annotations') {
      this.renderPopover('annotations');
    } else if (this.activePopover === 'measures' && kind !== null) {
      this.renderPopover('measures');
    } else {
      this.syncActiveButtonStates();
    }
  }

  setActiveAnnotationTool(kind: MarkupKind | null): void {
    this.activeAnnotationTool = kind;
    if (kind !== null && this.activeMeasureTool !== null) {
      this.activeMeasureTool = null;
      this.cfg.callbacks.onSelectMeasureTool(null);
    }
    this.cfg.callbacks.onSelectAnnotationTool(kind);
    if (this.activePopover === 'annotations') {
      this.renderPopover('annotations');
    } else {
      this.syncActiveButtonStates();
    }
  }

  setActiveMeasureTool(tool: XCadMeasureToolKind | null): void {
    this.activeMeasureTool = tool;
    if (tool !== null && this.activeAnnotationTool !== null) {
      this.activeAnnotationTool = null;
      this.cfg.callbacks.onSelectAnnotationTool(null);
    }
    this.cfg.callbacks.onSelectMeasureTool(tool);
    if (this.activePopover === 'measures') {
      this.renderPopover('measures');
    } else {
      this.syncActiveButtonStates();
    }
  }

  private togglePopover(target: Exclude<ActivePopover, null>): void {
    if (this.activePopover === target) {
      this.closePopover();
      return;
    }
    this.activePopover = target;
    this.renderPopover(target);
  }

  closePopover(): void {
    this.activePopover = null;
    if (this.popoverEl) {
      this.popoverEl.remove();
      this.popoverEl = null;
    }
    this.syncActiveButtonStates();
  }

  private syncActiveButtonStates(): void {
    this.buttonRefs.get('measures:measures')?.classList.toggle('is-active', this.activePopover === 'measures' || this.activeMeasureTool !== null);
    this.buttonRefs.get('annotations:annotations')?.classList.toggle('is-active', this.activePopover === 'annotations' || this.activeAnnotationTool !== null);
    this.buttonRefs.get('save:save')?.classList.toggle('is-active', this.activePopover === 'save');
    this.buttonRefs.get('tools:tools')?.classList.toggle('is-active', this.activePopover === 'tools');
    this.buttonRefs.get('layer:capsule')?.classList.toggle('is-active', this.activePopover === 'layer');
    this.buttonRefs.get('layout:capsule')?.classList.toggle('is-active', this.activePopover === 'layout');
  }

  private renderPopover(kind: Exclude<ActivePopover, null>): void {
    if (this.popoverEl) {
      this.popoverEl.remove();
      this.popoverEl = null;
    }
    const pop = this.doc.createElement('div');
    const isRight = kind === 'layer' || kind === 'layout';
    pop.className = `xcad-sdk-popover ${isRight ? 'xcad-sdk-popover-right' : 'xcad-sdk-popover-left'}`;
    pop.setAttribute('data-xcad-popover', kind);

    const s = this.cfg.strings;
    const title = this.doc.createElement('div');
    title.className = 'xcad-sdk-popover-title';

    if (kind === 'measures') {
      title.textContent = s.measures;
      pop.appendChild(title);
      const subbar = this.doc.createElement('div');
      subbar.className = 'xcad-sdk-subbar';
      const items: Array<{ id: XCadMeasureToolKind; label: string }> = [
        { id: 'length', label: s.measureLength },
        { id: 'area', label: s.measureArea },
        { id: 'coordinate', label: s.measureCoord },
        { id: 'arc', label: s.measureArc },
        { id: 'angle', label: s.measureAngle },
        { id: 'setProportion', label: s.measureProportion },
      ];
      for (const item of items) {
        if (this.isItemHidden('measures', item.id)) continue;
        const b = this.doc.createElement('button');
        b.type = 'button';
        b.className = `xcad-sdk-btn${this.activeMeasureTool === item.id ? ' is-active' : ''}`;
        b.setAttribute('data-xcad-cmd', item.id);
        b.textContent = item.label;
        b.addEventListener('click', () => {
          this.cfg.callbacks.onCommandTrigger('measures', item.id);
          if (item.id === 'setProportion') {
            this.activeMeasureTool = 'setProportion';
            this.renderPopover('measures');
          } else {
            this.setActiveMeasureTool(this.activeMeasureTool === item.id ? null : item.id);
          }
        });
        subbar.appendChild(b);
      }
      const clearBtn = this.doc.createElement('button');
      clearBtn.type = 'button';
      clearBtn.className = 'xcad-sdk-btn';
      clearBtn.setAttribute('data-xcad-cmd', 'clearMeasures');
      clearBtn.textContent = s.measureClear;
      clearBtn.addEventListener('click', () => {
        this.cfg.callbacks.onClearMeasures();
      });
      subbar.appendChild(clearBtn);
      pop.appendChild(subbar);

      if (this.activeMeasureTool === 'setProportion') {
        const row = this.doc.createElement('div');
        row.className = 'xcad-sdk-row';
        const input = this.doc.createElement('input');
        input.type = 'number';
        input.step = 'any';
        input.min = '0.0001';
        input.className = 'xcad-sdk-input';
        input.value = String(this.cfg.getProportion());
        const applyBtn = this.doc.createElement('button');
        applyBtn.type = 'button';
        applyBtn.className = 'xcad-sdk-btn';
        applyBtn.textContent = s.measureProportionApply;
        applyBtn.addEventListener('click', () => {
          const parsed = Number.parseFloat(input.value);
          if (Number.isFinite(parsed) && parsed > 0) {
            this.cfg.callbacks.onApplyProportion(parsed);
            this.activeMeasureTool = null;
            this.renderPopover('measures');
          }
        });
        row.appendChild(input);
        row.appendChild(applyBtn);
        pop.appendChild(row);
      }
    } else if (kind === 'annotations') {
      title.textContent = s.annotations;
      pop.appendChild(title);

      const toolsBar = this.doc.createElement('div');
      toolsBar.className = 'xcad-sdk-subbar';
      for (const mk of MARKUP_KINDS) {
        if (this.isItemHidden('annotations', mk)) continue;
        const b = this.doc.createElement('button');
        b.type = 'button';
        b.className = `xcad-sdk-btn${this.activeAnnotationTool === mk ? ' is-active' : ''}`;
        b.setAttribute('data-xcad-cmd', mk);
        b.setAttribute('data-xcad-ann-tool', mk);
        b.textContent = s.annKinds[mk] ?? mk;
        b.addEventListener('click', () => {
          this.cfg.callbacks.onCommandTrigger('annotations', mk);
          this.setActiveAnnotationTool(this.activeAnnotationTool === mk ? null : mk);
        });
        toolsBar.appendChild(b);
      }
      if (toolsBar.childElementCount > 0) {
        pop.appendChild(toolsBar);
      }

      if (!this.isItemHidden('annotations', 'color')) {
        const colorRow = this.doc.createElement('div');
        colorRow.className = 'xcad-sdk-row';
        for (const hex of SDK_ANNOTATION_COLORS) {
          const sw = this.doc.createElement('button');
          sw.type = 'button';
          sw.className = `xcad-sdk-swatch-btn${this.activeAnnotationColor === hex ? ' is-active' : ''}`;
          sw.style.background = hex;
          sw.setAttribute('data-xcad-ann-color', hex);
          sw.addEventListener('click', () => {
            this.activeAnnotationColor = hex;
            this.cfg.callbacks.onSelectAnnotationColor(hex);
            this.renderPopover('annotations');
          });
          colorRow.appendChild(sw);
        }
        pop.appendChild(colorRow);
      }

      if (!this.isItemHidden('annotations', 'lineWidth')) {
        const lwRow = this.doc.createElement('div');
        lwRow.className = 'xcad-sdk-subbar';
        for (const px of SDK_ANNOTATION_LINE_WIDTHS) {
          const b = this.doc.createElement('button');
          b.type = 'button';
          b.className = `xcad-sdk-btn${this.activeAnnotationLineWidth === px ? ' is-active' : ''}`;
          b.setAttribute('data-xcad-ann-width', String(px));
          b.textContent = `${px}px`;
          b.addEventListener('click', () => {
            this.activeAnnotationLineWidth = px;
            this.cfg.callbacks.onSelectAnnotationLineWidth(px);
            this.renderPopover('annotations');
          });
          lwRow.appendChild(b);
        }
        pop.appendChild(lwRow);
      }

      if (!this.isItemHidden('annotations', 'toggleVisibility')) {
        const row = this.doc.createElement('label');
        row.className = 'xcad-sdk-row';
        const cb = this.doc.createElement('input');
        cb.type = 'checkbox';
        cb.checked = this.annotationsVisible;
        cb.setAttribute('data-xcad-cmd', 'toggleVisibility');
        cb.addEventListener('change', () => {
          this.annotationsVisible = this.cfg.callbacks.onToggleAnnotationsVisible();
          cb.checked = this.annotationsVisible;
        });
        const span = this.doc.createElement('span');
        span.textContent = s.annotationsToggle;
        row.appendChild(cb);
        row.appendChild(span);
        pop.appendChild(row);
      }
    } else if (kind === 'save') {
      title.textContent = s.save;
      pop.appendChild(title);
      const subbar = this.doc.createElement('div');
      subbar.className = 'xcad-sdk-subbar';
      if (!this.isItemHidden('save', 'screenshot')) {
        const btn = this.doc.createElement('button');
        btn.type = 'button';
        btn.className = 'xcad-sdk-btn';
        btn.setAttribute('data-xcad-cmd', 'screenshot');
        btn.textContent = s.screenshot;
        btn.addEventListener('click', () => {
          this.cfg.callbacks.onCommandTrigger('save', 'screenshot');
          this.cfg.callbacks.onScreenshot();
        });
        subbar.appendChild(btn);
      }
      if (!this.isItemHidden('save', 'print')) {
        const btn = this.doc.createElement('button');
        btn.type = 'button';
        btn.className = 'xcad-sdk-btn';
        btn.setAttribute('data-xcad-cmd', 'print');
        btn.textContent = s.print;
        btn.addEventListener('click', () => {
          this.cfg.callbacks.onCommandTrigger('save', 'print');
          this.cfg.callbacks.onPrint();
        });
        subbar.appendChild(btn);
      }
      pop.appendChild(subbar);
    } else if (kind === 'tools') {
      title.textContent = s.tools;
      pop.appendChild(title);
      if (!this.isItemHidden('tools', 'search')) {
        const input = this.doc.createElement('input');
        input.type = 'text';
        input.className = 'xcad-sdk-input';
        input.placeholder = s.searchPlaceholder;
        input.value = this.lastSearchQuery;
        input.setAttribute('data-xcad-search-input', '1');
        const resultsEl = this.doc.createElement('div');
        resultsEl.setAttribute('data-xcad-search-results', '1');

        const renderMatches = (matches: TextSearchMatch[]) => {
          resultsEl.textContent = '';
          if (this.lastSearchQuery.trim().length > 0 && matches.length === 0) {
            const empty = this.doc.createElement('div');
            empty.className = 'xcad-sdk-row';
            empty.textContent = s.searchEmpty;
            resultsEl.appendChild(empty);
            return;
          }
          for (const m of matches.slice(0, 30)) {
            const row = this.doc.createElement('div');
            row.className = 'xcad-sdk-row';
            row.setAttribute('data-xcad-search-hit', String(m.runIndex));
            row.textContent = m.text;
            row.addEventListener('click', () => {
              this.cfg.callbacks.onFlyToSearchMatch(m);
            });
            resultsEl.appendChild(row);
          }
        };

        input.addEventListener('input', () => {
          const q = input.value;
          const gen = this.sceneGeneration;
          this.lastSearchQuery = q;
          if (!q.trim()) {
            this.lastSearchMatches = [];
            renderMatches([]);
            return;
          }
          void this.cfg.callbacks.onSearchText(q).then((matches) => {
            if (this.disposed || this.sceneGeneration !== gen || this.lastSearchQuery !== q) {
              return;
            }
            this.lastSearchMatches = matches;
            renderMatches(matches);
          });
        });

        renderMatches(this.lastSearchMatches);
        pop.appendChild(input);
        pop.appendChild(resultsEl);
      }

      if (!this.isItemHidden('tools', 'bookmarks')) {
        const bmHeader = this.doc.createElement('div');
        bmHeader.className = 'xcad-sdk-row';
        const addBtn = this.doc.createElement('button');
        addBtn.type = 'button';
        addBtn.className = 'xcad-sdk-btn';
        addBtn.setAttribute('data-xcad-cmd', 'bookmarkAdd');
        addBtn.textContent = s.bookmarkAdd;
        addBtn.addEventListener('click', () => {
          this.bookmarks.push(this.cfg.callbacks.onAddBookmark());
          this.renderPopover('tools');
        });
        bmHeader.appendChild(addBtn);
        pop.appendChild(bmHeader);
        for (const bm of this.bookmarks) {
          const row = this.doc.createElement('div');
          row.className = 'xcad-sdk-row';
          row.textContent = bm.name;
          row.addEventListener('click', () => {
            this.cfg.callbacks.onJumpBookmark(bm);
          });
          pop.appendChild(row);
        }
      }
    } else if (kind === 'layer') {
      title.textContent = s.layer;
      pop.appendChild(title);
      const allVisible = this.layers.length > 0 && this.layers.every((l) => l.status);
      const allRow = this.doc.createElement('label');
      allRow.className = 'xcad-sdk-row';
      const allCb = this.doc.createElement('input');
      allCb.type = 'checkbox';
      allCb.checked = allVisible;
      allCb.setAttribute('data-xcad-layer-all', '1');
      allCb.addEventListener('change', () => {
        const next = allCb.checked;
        this.cfg.callbacks.onToggleAllLayers(next);
        this.renderPopover('layer');
      });
      const allLabel = this.doc.createElement('span');
      allLabel.textContent = s.layerAll;
      allRow.appendChild(allCb);
      allRow.appendChild(allLabel);
      pop.appendChild(allRow);

      for (const lyr of this.layers) {
        const row = this.doc.createElement('label');
        row.className = 'xcad-sdk-row';
        const cb = this.doc.createElement('input');
        cb.type = 'checkbox';
        cb.checked = lyr.status;
        cb.setAttribute('data-xcad-layer-id', String(lyr.id));
        cb.addEventListener('change', () => {
          this.cfg.callbacks.onToggleLayer(lyr.id, cb.checked);
          this.renderPopover('layer');
        });
        const swatch = this.doc.createElement('span');
        swatch.className = 'xcad-sdk-swatch';
        swatch.style.background = `rgba(${lyr.color[0]},${lyr.color[1]},${lyr.color[2]},${(lyr.color[3] / 255).toFixed(2)})`;
        const nameEl = this.doc.createElement('span');
        nameEl.textContent = lyr.name;
        row.appendChild(cb);
        row.appendChild(swatch);
        row.appendChild(nameEl);
        pop.appendChild(row);
      }
    } else if (kind === 'layout') {
      title.textContent = s.layout;
      pop.appendChild(title);
      if (this.layouts.length === 0) {
        const empty = this.doc.createElement('div');
        empty.className = 'xcad-sdk-row';
        empty.textContent = s.layoutEmpty;
        pop.appendChild(empty);
      } else {
        for (const lay of this.layouts) {
          const row = this.doc.createElement('div');
          row.className = `xcad-sdk-row${lay.isActive ? ' is-active' : ''}`;
          row.setAttribute('data-xcad-layout-global', lay.globalName);
          row.setAttribute('data-xcad-layout-id', String(lay.id));
          row.textContent = lay.nickName;
          row.addEventListener('click', () => {
            this.cfg.callbacks.onSelectLayout(lay);
            this.closePopover();
          });
          pop.appendChild(row);
        }
      }
    }

    this.popoverEl = pop;
    this.stageEl.appendChild(pop);
    this.syncActiveButtonStates();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.doc.removeEventListener('keydown', this.onKeyDownBound);
    this.closePopover();
    this.leftRailEl?.remove();
    this.leftRailEl = null;
    this.topRightEl?.remove();
    this.topRightEl = null;
    this.buttonRefs.clear();
  }
}
