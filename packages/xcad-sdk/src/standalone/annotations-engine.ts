import {
  WasmMarkupEngine,
  ensureCoreInitialized,
  xcad_markup_hit_test,
} from 'xcad-wasm-worker';
import { buildMarkupParams, isReviewLeaderV2Params } from '../markup/params.js';
import {
  MARKUP_KIND_CODE,
  STAMP_PRESETS,
  type MarkupGripHandle,
  type MarkupGripKind,
  type MarkupKind,
  type StampPresetId,
} from '../markup/types.js';
import type { XCadViewer } from '../viewer.js';
import {
  DEFAULT_SDK_STAMP_CATALOG,
  XCadAnnotationPopovers,
} from './annotation-popovers.js';
import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadAnnotationAttachment,
  XCadAnnotationChangeEvent,
  XCadAnnotationEnvelope,
  XCadAnnotationsController,
  XCadLayoutInfo,
  XCadPhotoPinHookContext,
  XCadPhotoPinHooks,
  XCadReviewHookContext,
  XCadReviewHooks,
  XCadStampData,
  XCadStampHookContext,
  XCadStampHooks,
  XCadTextHookContext,
  XCadTextHooks,
} from './types.js';

export const SDK_ANNOTATION_COLORS = [
  '#ef4444',
  '#f59e0b',
  '#22c55e',
  '#06b6d4',
  '#3b82f6',
  '#a855f7',
] as const;

export const SDK_ANNOTATION_LINE_WIDTHS = [1, 2, 4, 6] as const;

const FALLBACK_PNG_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

// Tracks last-interacted `.xcad-sdk-stage` per document so multi-instance pages never collide on Delete/Escape.
const activeStageByDoc = new WeakMap<Document, HTMLElement>();

export function markActiveSdkStage(stageEl: HTMLElement): void {
  const doc = stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (doc) activeStageByDoc.set(doc, stageEl);
}

export function isStageActiveForDoc(stageEl: HTMLElement, evTarget?: EventTarget | null): boolean {
  const doc = stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (evTarget && typeof evTarget === 'object' && 'closest' in evTarget && typeof (evTarget as Element).closest === 'function') {
    const targetStage = (evTarget as Element).closest('.xcad-sdk-stage');
    if (targetStage && targetStage !== stageEl) return false;
  }
  const active = doc ? activeStageByDoc.get(doc) : undefined;
  return !active || active === stageEl;
}

export function clearActiveSdkStage(stageEl: HTMLElement): void {
  const doc = stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (doc && activeStageByDoc.get(doc) === stageEl) {
    activeStageByDoc.delete(doc);
  }
}

function cloneDeep<T>(value: T): T {
  if (value === null || typeof value !== 'object') return value;
  if (Array.isArray(value)) return value.map((item) => cloneDeep(item)) as unknown as T;
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    out[k] = cloneDeep(v);
  }
  return out as T;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!target || typeof target !== 'object') return false;
  const el = target as { tagName?: string; isContentEditable?: boolean };
  const tag = (el.tagName ?? '').toUpperCase();
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || Boolean(el.isContentEditable);
}

function resolveColorHex(color: string | undefined): string {
  if (!color) return '#ef4444';
  const map: Record<string, string> = {
    red: '#ef4444',
    amber: '#f59e0b',
    emerald: '#22c55e',
    cyan: '#06b6d4',
    blue: '#3b82f6',
    violet: '#a855f7',
  };
  return map[color] ?? color;
}

function resolveEnvKind(env: XCadAnnotationEnvelope): MarkupKind {
  const raw = env.content?.kind ?? env.kind;
  return raw && MARKUP_KIND_CODE[raw] ? raw : 'rect';
}

function resolveEnvPhotos(env: XCadAnnotationEnvelope): XCadAnnotationAttachment[] {
  const list = env.content?.attachments ?? env.content?.photos;
  return Array.isArray(list) ? list : [];
}

function matchesActiveScene(
  env: XCadAnnotationEnvelope,
  active: XCadLayoutInfo | null,
  activeFileId: string | null,
): boolean {
  const envFileId = typeof env.fileId === 'string' ? env.fileId.trim() : '';
  if (envFileId && activeFileId && envFileId !== activeFileId) {
    return false;
  }
  if (!active) return true;
  const gName = (env.layoutGlobalName ?? env.content?.layoutGlobalName ?? '').trim();
  const handle = (env.layoutHandle ?? env.content?.layoutHandle ?? '').trim();
  const name = (env.layoutName ?? env.content?.layoutName ?? '').trim();
  if (!gName && !handle && !name) return true;
  if (gName && gName.toLowerCase() === active.globalName.toLowerCase()) return true;
  if (handle && active.handle && active.handle !== '0' && handle.toUpperCase() === active.handle.toUpperCase()) {
    return true;
  }
  if (name && (name === active.nickName || name.toLowerCase() === active.globalName.toLowerCase())) {
    return true;
  }
  return false;
}

function computeParamsBbox(params: readonly number[], kind: MarkupKind): [number, number, number, number] {
  if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    let minX = Math.min(params[4]!, params[6]!);
    let minY = Math.min(params[5]!, params[7]!);
    let maxX = Math.max(params[4]!, params[6]!);
    let maxY = Math.max(params[5]!, params[7]!);
    const shapeCode = Math.round(params[2] ?? 1);
    if ((shapeCode === 5 || shapeCode === 6) && params.length === 12) {
      const cx = params[8]!;
      const cy = params[9]!;
      const rx = Math.abs(params[10]!);
      const ry = Math.abs(params[11]!);
      minX = Math.min(minX, cx - rx);
      maxX = Math.max(maxX, cx + rx);
      minY = Math.min(minY, cy - ry);
      maxY = Math.max(maxY, cy + ry);
    } else {
      for (let i = 8; i + 1 < params.length; i += 2) {
        const x = params[i]!;
        const y = params[i + 1]!;
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
      }
    }
    return [minX, minY, maxX, maxY];
  }
  if (kind === 'rev-cloud-leader' && params.length >= 7 && params.length < 11) {
    return [
      Math.min(params[3]!, params[5]!),
      Math.min(params[4]!, params[6]!),
      Math.max(params[3]!, params[5]!),
      Math.max(params[4]!, params[6]!),
    ];
  }
  if ((kind === 'circle' || kind === 'photo-pin') && params.length >= 3) {
    const r = Math.abs(params[2]!);
    return [params[0]! - r, params[1]! - r, params[0]! + r, params[1]! + r * (kind === 'photo-pin' ? 2.55 : 1)];
  }
  if (kind === 'ellipse' && params.length >= 4) {
    const rx = Math.abs(params[2]!);
    const ry = Math.abs(params[3]!);
    return [params[0]! - rx, params[1]! - ry, params[0]! + rx, params[1]! + ry];
  }
  if (kind === 'stamp' && params.length >= 3) {
    const r = Math.abs(params[2]!);
    return [params[0]! - r, params[1]! - r, params[0]! + r, params[1]! + r];
  }
  let skip = 0;
  if (kind === 'rev-cloud-rect' || kind === 'rev-cloud-poly' || kind === 'arrow' || kind === 'highlighter' || kind === 'freehand') {
    skip = 1;
  } else if (kind === 'leader-arrow' || kind === 'leader-ortho') {
    skip = 2;
  } else if (kind === 'rev-cloud-leader') {
    skip = params.length >= 11 ? 5 : 3;
  }
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  const end = kind === 'text' ? Math.min(params.length, 4) : params.length;
  for (let i = skip; i + 1 < end; i += 2) {
    const x = params[i]!;
    const y = params[i + 1]!;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return Number.isFinite(minX) ? [minX, minY, maxX, maxY] : [0, 0, 0, 0];
}

export interface AnnotationsEngineDeps {
  stageEl: HTMLElement;
  canvasEl: HTMLCanvasElement;
  overlayEl: HTMLCanvasElement;
  viewer: XCadViewer;
  strings: XCadSdkStrings;
  allowAnnotationModify: boolean;
  getActiveLayout: () => XCadLayoutInfo | null;
  getActiveFileId: () => string | null;
  onEmitChange: (ev: XCadAnnotationChangeEvent) => void;
  onRedraw: () => void;
  onShowToast: (msg: string) => void;
  onActiveToolChange?: (kind: MarkupKind | null) => void;
}

interface SimpleTess {
  lines: Float64Array;
  fills: Float64Array;
  grips: MarkupGripHandle[];
}

interface GripDragState {
  localId: string;
  gripId: number;
  origParams: number[];
  previewParams: number[];
}

/**
 * Stateless, decoupled 17-kind parametric annotation engine backing `sdk.annotations`.
 */
export class XCadAnnotationsEngine implements XCadAnnotationsController {
  private readonly deps: AnnotationsEngineDeps;
  private wasmEngine: WasmMarkupEngine | null = null;
  private dragState: GripDragState | null = null;
  private readonly popovers: XCadAnnotationPopovers;
  private readonly store: XCadAnnotationEnvelope[] = [];
  private readonly byId = new Map<string, XCadAnnotationEnvelope>();

  private visible = true;
  private activeTool: MarkupKind | null = null;
  private activeColor: string = SDK_ANNOTATION_COLORS[0];
  private activeLineWidth = 2;
  private selectedId: string | null = null;
  private localSeq = 0;
  private flowGen = 0;

  private draftPoints: Array<[number, number]> = [];
  private draftCursor: [number, number] | null = null;
  private freehandPointerId: number | null = null;
  private cloudDrag: { id: number; sx: number; sy: number; on: boolean; pts: Array<[number, number]> } | null = null;
  private pendingCloudLoop: Array<[number, number]> | null = null;
  private gripPointerId: number | null = null;
  private suppressNextClick = false;
  private disposed = false;

  private pendingTextSetter: ((text: string) => void) | null = null;
  private pendingReviewSetter: ((text: string) => void) | null = null;
  private pendingStampSetter: ((data: XCadStampData) => void) | null = null;

  canSelectAnnotation?: (item: XCadAnnotationEnvelope) => boolean;
  readonly textHooks: XCadTextHooks;
  readonly reviewHooks: XCadReviewHooks;
  readonly stampHooks: XCadStampHooks;
  readonly photoPinHooks: XCadPhotoPinHooks;

  private readonly onStageActivateBound: () => void;
  private readonly onPointerDownBound: (ev: PointerEvent) => void;
  private readonly onPointerMoveBound: (ev: PointerEvent) => void;
  private readonly onPointerUpBound: (ev: PointerEvent) => void;
  private readonly onPointerCancelBound: (ev: PointerEvent) => void;
  private readonly onClickBound: (ev: MouseEvent) => void;
  private readonly onDblClickBound: (ev: MouseEvent) => void;
  private readonly onKeyDownBound: (ev: KeyboardEvent) => void;

  constructor(deps: AnnotationsEngineDeps) {
    this.deps = deps;
    this.popovers = new XCadAnnotationPopovers(deps.stageEl, deps.strings);

    this.textHooks = { setText: (text) => this.pendingTextSetter?.(text) };
    this.reviewHooks = { setText: (text) => this.pendingReviewSetter?.(text) };
    this.stampHooks = { setStampData: (data) => this.pendingStampSetter?.(data) };
    this.photoPinHooks = {};

    this.onStageActivateBound = () => markActiveSdkStage(deps.stageEl);
    this.onPointerDownBound = (ev) => this.handlePointerDown(ev);
    this.onPointerMoveBound = (ev) => this.handlePointerMove(ev);
    this.onPointerUpBound = (ev) => this.handlePointerUp(ev);
    this.onPointerCancelBound = (ev) => this.handlePointerCancel(ev);
    this.onClickBound = (ev) => this.handleClick(ev);
    this.onDblClickBound = (ev) => this.handleDblClick(ev);
    this.onKeyDownBound = (ev) => this.handleKeyDown(ev);

    deps.stageEl.addEventListener('pointerdown', this.onStageActivateBound, { capture: true });
    deps.stageEl.addEventListener('focusin', this.onStageActivateBound, { capture: true });
    const c = deps.canvasEl;
    c.addEventListener('pointerdown', this.onPointerDownBound, { capture: true });
    c.addEventListener('pointermove', this.onPointerMoveBound, { capture: true });
    c.addEventListener('pointerup', this.onPointerUpBound, { capture: true });
    c.addEventListener('pointercancel', this.onPointerCancelBound, { capture: true });
    c.addEventListener('click', this.onClickBound, { capture: true });
    c.addEventListener('dblclick', this.onDblClickBound, { capture: true });
    (deps.stageEl.ownerDocument ?? document).addEventListener('keydown', this.onKeyDownBound);

    void ensureCoreInitialized().then(() => {
      if (this.disposed) return;
      this.getWasmEngine();
      this.deps.onRedraw();
    });
  }

  private resetDraft(): void {
    this.draftPoints = [];
    this.draftCursor = null;
    this.freehandPointerId = null;
    this.cloudDrag = null;
    this.pendingCloudLoop = null;
  }

  private invalidatePendingFlows(): void {
    this.flowGen += 1;
    this.pendingTextSetter = null;
    this.pendingReviewSetter = null;
    this.pendingStampSetter = null;
    this.popovers.closeCard();
  }

  private getWasmEngine(): WasmMarkupEngine | null {
    if (this.disposed) return null;
    if (!this.wasmEngine) {
      try {
        this.wasmEngine = new WasmMarkupEngine();
      } catch {
        return null;
      }
    }
    return this.wasmEngine;
  }

  private tessellate(kind: MarkupKind, params: readonly number[]): SimpleTess | null {
    const eng = this.getWasmEngine();
    if (!eng) return null;
    const code = MARKUP_KIND_CODE[kind];
    if (!code || !eng.tessellate(code, new Float64Array(params))) return null;
    const lines = eng.take_lines();
    const fills = eng.take_fills();
    const rawGrips = eng.take_grips();
    const grips: MarkupGripHandle[] = [];
    for (let i = 0; i + 3 < rawGrips.length; i += 4) {
      grips.push({
        x: rawGrips[i]!,
        y: rawGrips[i + 1]!,
        id: Math.round(rawGrips[i + 2]!),
        kind: Math.round(rawGrips[i + 3]!) as MarkupGripKind,
      });
    }
    return { lines, fills, grips };
  }

  get data(): XCadAnnotationEnvelope[] {
    return this.store.map((item) => cloneDeep(item));
  }

  show(list: readonly XCadAnnotationEnvelope[]): void {
    this.store.length = 0;
    this.byId.clear();
    this.selectedId = null;
    this.dragState = null;
    this.popovers.hideCapsule();
    this.invalidatePendingFlows();
    for (const raw of list) {
      const normalized = this.normalizeIncoming(raw);
      this.store.push(normalized);
      this.byId.set(normalized.localId, normalized);
    }
    this.deps.onRedraw();
  }

  showIncrement(item: XCadAnnotationEnvelope): void {
    const normalized = this.normalizeIncoming(item);
    const existingIdx = this.store.findIndex((x) => x.localId === normalized.localId);
    if (existingIdx >= 0) this.store[existingIdx] = normalized;
    else this.store.push(normalized);
    this.byId.set(normalized.localId, normalized);
    this.deps.onRedraw();
  }

  clear(): void {
    this.store.length = 0;
    this.byId.clear();
    this.selectedId = null;
    this.dragState = null;
    this.resetDraft();
    this.popovers.hideCapsule();
    this.invalidatePendingFlows();
    this.deps.onRedraw();
  }

  deleteAnnotation(localId: string): boolean {
    const idx = this.store.findIndex(
      (item) => item.localId === localId || item['annotationId'] === localId,
    );
    if (idx < 0) return false;
    const removed = this.store.splice(idx, 1)[0]!;
    this.byId.delete(removed.localId);
    if (this.dragState?.localId === removed.localId) this.dragState = null;
    if (this.selectedId === removed.localId) {
      this.selectedId = null;
      this.popovers.hideCapsule();
    }
    this.deps.onRedraw();
    return true;
  }

  setVisible(visible: boolean): void {
    this.visible = Boolean(visible);
    if (!this.visible) {
      this.selectedId = null;
      this.dragState = null;
      this.popovers.hideCapsule();
    }
    this.deps.onRedraw();
  }

  isVisible(): boolean {
    return this.visible;
  }

  setActiveTool(kind: MarkupKind | null): void {
    if (kind !== null) markActiveSdkStage(this.deps.stageEl);
    this.activeTool = kind;
    this.suppressNextClick = false;
    this.resetDraft();
    this.invalidatePendingFlows();
    this.deps.onActiveToolChange?.(kind);
    this.deps.onRedraw();
  }

  getActiveTool(): MarkupKind | null {
    return this.activeTool;
  }

  setColor(color: string): void {
    if (typeof color === 'string' && color.trim().length > 0) this.activeColor = color.trim();
  }

  getColor(): string {
    return this.activeColor;
  }

  setLineWidth(px: number): void {
    if (Number.isFinite(px) && px > 0) this.activeLineWidth = Math.max(1, Math.min(12, px));
  }

  getLineWidth(): number {
    return this.activeLineWidth;
  }

  getSelectedId(): string | null {
    return this.selectedId;
  }

  select(localId: string | null): boolean {
    if (localId === null) {
      this.selectedId = null;
      this.dragState = null;
      this.popovers.hideCapsule();
      this.deps.onRedraw();
      return true;
    }
    const env = this.byId.get(localId);
    if (!env || !matchesActiveScene(env, this.deps.getActiveLayout(), this.deps.getActiveFileId())) {
      return false;
    }
    if (this.canSelectAnnotation && !this.canSelectAnnotation(cloneDeep(env))) {
      this.selectedId = null;
      this.dragState = null;
      this.popovers.hideCapsule();
      this.deps.onRedraw();
      return false;
    }
    markActiveSdkStage(this.deps.stageEl);
    this.selectedId = env.localId;
    this.positionCapsuleForEnvelope(env);
    this.deps.onRedraw();
    return true;
  }

  onLayoutChanged(): void {
    this.resetDraft();
    this.selectedId = null;
    this.dragState = null;
    this.popovers.hideCapsule();
    this.invalidatePendingFlows();
    this.deps.onRedraw();
  }

  onCameraChanged(): void {
    if (!this.selectedId) return;
    const env = this.byId.get(this.selectedId);
    if (env && matchesActiveScene(env, this.deps.getActiveLayout(), this.deps.getActiveFileId())) {
      this.positionCapsuleForEnvelope(env);
    } else {
      this.popovers.hideCapsule();
    }
  }

  private mintLocalId(): string {
    this.localSeq += 1;
    return `xcad-ann-${Date.now()}-${this.localSeq}`;
  }

  private normalizeIncoming(raw: XCadAnnotationEnvelope): XCadAnnotationEnvelope {
    const cloned = cloneDeep(raw);
    if (!cloned.localId || typeof cloned.localId !== 'string') {
      cloned.localId =
        typeof cloned['annotationId'] === 'string' && cloned['annotationId'].length > 0
          ? String(cloned['annotationId'])
          : this.mintLocalId();
    }
    if (!cloned.content || typeof cloned.content !== 'object') {
      cloned.content = { kind: cloned.kind ?? 'rect', params: [0, 0, 10, 10] };
    }
    if (!Array.isArray(cloned.content.params)) {
      cloned.content.params = [];
    }
    return cloned;
  }

  private currentWorldScale(): number {
    return Math.max(1e-4, 12 / Math.max(1e-6, this.deps.viewer.getCamera().scale));
  }

  private screenToWcs(ev: { clientX: number; clientY: number }): {
    world: [number, number];
    screen: [number, number];
  } {
    const rect = this.deps.canvasEl.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    const w = this.deps.viewer.screenToWcs(sx, sy);
    return { world: [w.x, w.y], screen: [sx, sy] };
  }

  private createEnvelopeAndEmit(
    kind: MarkupKind,
    params: number[],
    extras: Partial<XCadAnnotationEnvelope['content']> = {},
    localId?: string,
  ): XCadAnnotationEnvelope {
    const active = this.deps.getActiveLayout();
    const activeFileId = this.deps.getActiveFileId();
    const layoutFields = active
      ? {
          layoutName: active.nickName,
          layoutGlobalName: active.globalName,
          layoutHandle: active.handle,
        }
      : {};
    const env: XCadAnnotationEnvelope = {
      localId: localId ?? this.mintLocalId(),
      ...(activeFileId ? { fileId: activeFileId } : {}),
      kind,
      ...layoutFields,
      content: {
        kind,
        ...layoutFields,
        params: [...params],
        color: this.activeColor,
        lineWidthPx: this.activeLineWidth,
        ...extras,
      },
    };
    this.store.push(env);
    this.byId.set(env.localId, env);
    this.deps.onRedraw();
    this.deps.onEmitChange({ action: 'add', data: cloneDeep(env) });
    return env;
  }

  private deleteInteractive(localId: string): boolean {
    const env = this.byId.get(localId);
    if (!env) return false;
    if (this.canSelectAnnotation && !this.canSelectAnnotation(cloneDeep(env))) return false;
    const snapshot = cloneDeep(env);
    const idx = this.store.findIndex((x) => x.localId === localId);
    if (idx >= 0) this.store.splice(idx, 1);
    this.byId.delete(localId);
    if (this.dragState?.localId === localId) this.dragState = null;
    if (this.selectedId === localId) {
      this.selectedId = null;
      this.popovers.hideCapsule();
    }
    this.deps.onRedraw();
    this.deps.onEmitChange({ action: 'delete', data: snapshot });
    return true;
  }

  private cropWcsBboxToPngDataUrl(bboxWcs: [number, number, number, number]): string {
    try {
      const pTL = this.deps.viewer.wcsToScreen(bboxWcs[0], bboxWcs[3]);
      const pBR = this.deps.viewer.wcsToScreen(bboxWcs[2], bboxWcs[1]);
      const pad = 16;
      const cssW = Math.max(1, this.deps.canvasEl.clientWidth || this.deps.canvasEl.width || 1);
      const cssH = Math.max(1, this.deps.canvasEl.clientHeight || this.deps.canvasEl.height || 1);
      const scaleX = (this.deps.canvasEl.width || cssW) / cssW;
      const scaleY = (this.deps.canvasEl.height || cssH) / cssH;
      const x0 = Math.max(0, Math.floor((Math.min(pTL.x, pBR.x) - pad) * scaleX));
      const y0 = Math.max(0, Math.floor((Math.min(pTL.y, pBR.y) - pad) * scaleY));
      const x1 = Math.min(this.deps.canvasEl.width || cssW, Math.ceil((Math.max(pTL.x, pBR.x) + pad) * scaleX));
      const y1 = Math.min(this.deps.canvasEl.height || cssH, Math.ceil((Math.max(pTL.y, pBR.y) + pad) * scaleY));
      const w = Math.max(1, x1 - x0);
      const h = Math.max(1, y1 - y0);
      const off = (this.deps.stageEl.ownerDocument ?? document).createElement('canvas');
      off.width = Math.min(640, w);
      off.height = Math.min(480, h);
      const ctx = off.getContext?.('2d');
      if (!ctx || typeof off.toDataURL !== 'function') return FALLBACK_PNG_DATA_URL;
      ctx.drawImage(this.deps.canvasEl, x0, y0, w, h, 0, 0, off.width, off.height);
      const dataUrl = off.toDataURL('image/png');
      return dataUrl && dataUrl.startsWith('data:image/png') ? dataUrl : FALLBACK_PNG_DATA_URL;
    } catch {
      return FALLBACK_PNG_DATA_URL;
    }
  }

  private hitTestActive(worldX: number, worldY: number): {
    localId: string;
    hitType: 'grip' | 'body';
    gripId: number;
  } | null {
    if (!this.visible) return null;
    const tolWorld = Math.max(1e-4, 10 / Math.max(1e-6, this.deps.viewer.getCamera().scale));
    const active = this.deps.getActiveLayout();
    const activeFileId = this.deps.getActiveFileId();

    const runOne = (env: XCadAnnotationEnvelope): Float64Array | null => {
      const code = MARKUP_KIND_CODE[resolveEnvKind(env)];
      if (!code) return null;
      try {
        return xcad_markup_hit_test(code, new Float64Array(env.content.params), worldX, worldY, tolWorld);
      } catch {
        return null;
      }
    };

    if (this.selectedId) {
      const sel = this.byId.get(this.selectedId);
      if (sel && matchesActiveScene(sel, active, activeFileId)) {
        const res = runOne(sel);
        if (res && res.length >= 3 && res[0] === 1) {
          return { localId: sel.localId, hitType: 'grip', gripId: Math.round(res[1]!) };
        }
      }
    }

    let best: { localId: string; hitType: 'grip' | 'body'; gripId: number; dist: number } | null = null;
    for (let i = this.store.length - 1; i >= 0; i -= 1) {
      const env = this.store[i]!;
      if (!matchesActiveScene(env, active, activeFileId)) continue;
      const res = runOne(env);
      if (res !== null) {
        if (res.length >= 3) {
          const hitType = res[0] === 1 ? 'grip' : 'body';
          const gripId = hitType === 'grip' ? Math.round(res[1]!) : -1;
          const dist = res[2]!;
          if (!best || (hitType === 'grip' && best.hitType !== 'grip') || (hitType === best.hitType && dist < best.dist)) {
            best = { localId: env.localId, hitType, gripId, dist };
          }
        }
        // res.length === 0 is a genuine WASM miss; NEVER fall through to loose AABB!
        continue;
      }
      const [x0, y0, x1, y1] = computeParamsBbox(env.content.params, resolveEnvKind(env));
      if (
        !best &&
        worldX >= x0 - tolWorld &&
        worldX <= x1 + tolWorld &&
        worldY >= y0 - tolWorld &&
        worldY <= y1 + tolWorld
      ) {
        best = { localId: env.localId, hitType: 'body', gripId: -1, dist: tolWorld };
      }
    }
    return best ? { localId: best.localId, hitType: best.hitType, gripId: best.gripId } : null;
  }

  private capturePointerSafe(pointerId: number): void {
    try {
      this.deps.canvasEl.setPointerCapture?.(pointerId);
    } catch {
      // Ignore synthetic PointerEvents without active browser pointer id.
    }
  }

  private releasePointerSafe(pointerId: number): void {
    try {
      this.deps.canvasEl.releasePointerCapture?.(pointerId);
    } catch {
      // Ignore synthetic PointerEvents.
    }
  }

  private handlePointerDown(ev: PointerEvent): void {
    if (this.disposed || ev.button !== 0) return;
    this.suppressNextClick = false;
    const { world, screen } = this.screenToWcs(ev);

    if (this.activeTool === 'freehand' || this.activeTool === 'highlighter') {
      ev.stopImmediatePropagation?.();
      this.freehandPointerId = ev.pointerId;
      this.capturePointerSafe(ev.pointerId);
      this.draftPoints = [world];
      this.draftCursor = world;
      this.deps.onRedraw();
      return;
    }

    if (
      (this.activeTool === 'rev-cloud-poly' ||
        (this.activeTool === 'rev-cloud-leader' && !this.pendingCloudLoop)) &&
      this.draftPoints.length === 0
    ) {
      ev.stopImmediatePropagation?.();
      this.capturePointerSafe(ev.pointerId);
      this.cloudDrag = { id: ev.pointerId, sx: screen[0], sy: screen[1], on: false, pts: [world] };
      return;
    }

    if (this.deps.allowAnnotationModify && this.selectedId && !this.activeTool) {
      const hit = this.hitTestActive(world[0], world[1]);
      if (hit && hit.localId === this.selectedId && hit.hitType === 'grip') {
        const env = this.byId.get(hit.localId);
        if (env && (!this.canSelectAnnotation || this.canSelectAnnotation(cloneDeep(env)))) {
          ev.stopImmediatePropagation?.();
          this.dragState = {
            localId: env.localId,
            gripId: hit.gripId,
            origParams: [...env.content.params],
            previewParams: [...env.content.params],
          };
          this.gripPointerId = ev.pointerId;
          this.capturePointerSafe(ev.pointerId);
          this.suppressNextClick = true;
          this.deps.onRedraw();
        }
      }
    }
  }

  private handlePointerMove(ev: PointerEvent): void {
    if (this.disposed) return;
    const { world, screen } = this.screenToWcs(ev);

    if (this.cloudDrag && ev.pointerId === this.cloudDrag.id) {
      ev.stopImmediatePropagation?.();
      const cd = this.cloudDrag;
      if (!cd.on && Math.hypot(screen[0] - cd.sx, screen[1] - cd.sy) >= 5) cd.on = true;
      if (cd.on) {
        const last = cd.pts[cd.pts.length - 1];
        if (!last || Math.hypot(world[0] - last[0], world[1] - last[1]) >= this.currentWorldScale() * 0.25) {
          cd.pts.push(world);
        }
        this.draftCursor = world;
        this.deps.onRedraw();
      }
      return;
    }

    if (this.freehandPointerId !== null && ev.pointerId === this.freehandPointerId) {
      ev.stopImmediatePropagation?.();
      const last = this.draftPoints[this.draftPoints.length - 1];
      if (!last || Math.hypot(world[0] - last[0], world[1] - last[1]) > this.currentWorldScale() * 0.15) {
        this.draftPoints.push(world);
      }
      this.draftCursor = world;
      this.deps.onRedraw();
      return;
    }

    if (this.gripPointerId !== null && ev.pointerId === this.gripPointerId && this.dragState) {
      ev.stopImmediatePropagation?.();
      const env = this.byId.get(this.dragState.localId);
      const eng = this.getWasmEngine();
      if (env && eng) {
        const updated = eng.apply_grip_drag(
          MARKUP_KIND_CODE[resolveEnvKind(env)],
          new Float64Array(this.dragState.origParams),
          this.dragState.gripId,
          world[0],
          world[1],
        );
        this.dragState.previewParams = Array.from(updated);
      }
      this.deps.onRedraw();
      return;
    }

    if (this.activeTool && (this.draftPoints.length > 0 || this.pendingCloudLoop)) {
      this.draftCursor = world;
      this.deps.onRedraw();
    }
  }

  private handlePointerUp(ev: PointerEvent): void {
    if (this.disposed) return;

    if (this.cloudDrag && ev.pointerId === this.cloudDrag.id) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      const cd = this.cloudDrag;
      this.cloudDrag = null;
      if (!cd.on) return;
      this.suppressNextClick = true;
      const { world } = this.screenToWcs(ev);
      const last = cd.pts[cd.pts.length - 1];
      if (!last || Math.hypot(world[0] - last[0], world[1] - last[1]) > 1e-6) cd.pts.push(world);
      if (cd.pts.length >= 3) {
        if (this.activeTool === 'rev-cloud-poly') {
          this.draftCursor = null;
          this.createEnvelopeAndEmit(
            'rev-cloud-poly',
            buildMarkupParams('rev-cloud-poly', cd.pts, { worldUnitScale: this.currentWorldScale() }),
          );
          return;
        }
        if (this.activeTool === 'rev-cloud-leader') {
          this.pendingCloudLoop = cd.pts;
          this.draftCursor = world;
          this.deps.onRedraw();
          return;
        }
      }
      this.draftCursor = null;
      this.deps.onRedraw();
      return;
    }

    if (this.freehandPointerId !== null && ev.pointerId === this.freehandPointerId) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      const kind = this.activeTool;
      const pts = [...this.draftPoints];
      this.freehandPointerId = null;
      this.draftPoints = [];
      this.draftCursor = null;
      this.suppressNextClick = true;
      if ((kind === 'freehand' || kind === 'highlighter') && pts.length >= 2) {
        this.createEnvelopeAndEmit(kind, buildMarkupParams(kind, pts, { worldUnitScale: this.currentWorldScale() }));
      } else {
        this.deps.onRedraw();
      }
      return;
    }

    if (this.gripPointerId !== null && ev.pointerId === this.gripPointerId) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      this.gripPointerId = null;
      const drag = this.dragState;
      this.dragState = null;
      if (drag && this.deps.allowAnnotationModify) {
        const changed =
          drag.origParams.length !== drag.previewParams.length ||
          drag.origParams.some((v, i) => Math.abs(v - (drag.previewParams[i] ?? 0)) > 1e-9);
        const env = this.byId.get(drag.localId);
        if (env && changed) {
          env.content.params = [...drag.previewParams];
          this.positionCapsuleForEnvelope(env);
          this.deps.onRedraw();
          this.deps.onEmitChange({ action: 'modify', data: cloneDeep(env) });
          return;
        }
      }
      this.deps.onRedraw();
    }
  }

  private handlePointerCancel(ev: PointerEvent): void {
    if (this.disposed) return;
    if (this.cloudDrag && ev.pointerId === this.cloudDrag.id) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      this.cloudDrag = null;
      this.draftCursor = null;
      this.deps.onRedraw();
      return;
    }
    if (this.freehandPointerId !== null && ev.pointerId === this.freehandPointerId) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      this.freehandPointerId = null;
      this.draftPoints = [];
      this.draftCursor = null;
      this.deps.onRedraw();
      return;
    }
    if (this.gripPointerId !== null && ev.pointerId === this.gripPointerId) {
      ev.stopImmediatePropagation?.();
      this.releasePointerSafe(ev.pointerId);
      this.gripPointerId = null;
      this.dragState = null;
      this.deps.onRedraw();
    }
  }

  private handleClick(ev: MouseEvent): void {
    if (this.disposed) return;
    if (this.suppressNextClick) {
      this.suppressNextClick = false;
      return;
    }
    const { world, screen } = this.screenToWcs(ev);

    if (!this.activeTool) {
      const hit = this.hitTestActive(world[0], world[1]);
      if (!hit) {
        if (this.selectedId) this.select(null);
        return;
      }
      ev.stopImmediatePropagation?.();
      const env = this.byId.get(hit.localId);
      if (!env) return;
      if (this.canSelectAnnotation && !this.canSelectAnnotation(cloneDeep(env))) {
        this.select(null);
        return;
      }
      const alreadySelected = this.selectedId === env.localId;
      this.select(env.localId);
      if (alreadySelected && resolveEnvKind(env) === 'photo-pin') {
        this.inspectEnvelope(env);
      }
      return;
    }

    if (this.activeTool === 'freehand' || this.activeTool === 'highlighter') return;

    ev.stopImmediatePropagation?.();
    const kind = this.activeTool;

    if (kind === 'text') {
      this.triggerTextFlow('text', buildMarkupParams('text', [world], { worldUnitScale: this.currentWorldScale() }), world, screen);
      return;
    }
    if (kind === 'stamp') {
      this.triggerStampFlow(world, screen);
      return;
    }
    if (kind === 'photo-pin') {
      this.triggerPhotoPinFlow(world, screen);
      return;
    }
    if (kind === 'rev-cloud-leader' && this.pendingCloudLoop) {
      const loop = this.pendingCloudLoop;
      this.pendingCloudLoop = null;
      this.draftCursor = null;
      this.deps.onRedraw();
      this.triggerReviewFlow(
        buildMarkupParams('rev-cloud-leader', [...loop, world], { worldUnitScale: this.currentWorldScale() }),
        world,
        screen,
      );
      return;
    }

    if (this.draftPoints.length === 0) {
      this.draftPoints = [world];
      this.draftCursor = world;
      this.deps.onRedraw();
      return;
    }

    if (kind === 'polyline' || kind === 'polygon' || kind === 'rev-cloud-poly') {
      if (ev.detail < 2) {
        this.draftPoints.push(world);
        this.draftCursor = world;
        this.deps.onRedraw();
      }
      return;
    }

    const pts: Array<[number, number]> = [...this.draftPoints, world];
    if (kind === 'rev-cloud-leader') {
      if (pts.length < 3) {
        this.draftPoints = pts;
        this.draftCursor = world;
        this.deps.onRedraw();
        return;
      }
      this.draftPoints = [];
      this.draftCursor = null;
      this.triggerReviewFlow(buildMarkupParams('rev-cloud-leader', pts, { worldUnitScale: this.currentWorldScale() }), world, screen);
      return;
    }

    this.draftPoints = [];
    this.draftCursor = null;
    const params = buildMarkupParams(kind, pts, { worldUnitScale: this.currentWorldScale() });
    if (kind === 'leader-arrow' || kind === 'leader-ortho') {
      this.triggerTextFlow(kind, params, world, screen);
      return;
    }
    this.createEnvelopeAndEmit(kind, params);
  }

  private handleDblClick(ev: MouseEvent): void {
    if (this.disposed || !this.activeTool) return;
    const kind = this.activeTool;
    if (kind !== 'polyline' && kind !== 'polygon' && kind !== 'rev-cloud-poly') return;
    if (this.draftPoints.length < (kind === 'polyline' ? 2 : 3)) return;
    ev.preventDefault();
    ev.stopImmediatePropagation?.();
    const pts = [...this.draftPoints];
    this.draftPoints = [];
    this.draftCursor = null;
    this.createEnvelopeAndEmit(kind, buildMarkupParams(kind, pts, { worldUnitScale: this.currentWorldScale() }));
  }

  private handleKeyDown(ev: KeyboardEvent): void {
    if (this.disposed || !isStageActiveForDoc(this.deps.stageEl, ev.target)) return;
    if (ev.key === 'Escape') {
      if (this.popovers.hasOpenLightbox()) {
        this.popovers.closeLightbox();
        return;
      }
      if (this.popovers.hasOpenCard()) {
        this.invalidatePendingFlows();
        return;
      }
      if (this.draftPoints.length > 0 || this.pendingCloudLoop || this.cloudDrag) {
        if (this.cloudDrag) {
          this.releasePointerSafe(this.cloudDrag.id);
          if (this.cloudDrag.on) this.suppressNextClick = true;
        }
        this.resetDraft();
        this.deps.onRedraw();
        return;
      }
      if (this.activeTool) {
        this.setActiveTool(null);
        return;
      }
      if (this.selectedId) this.select(null);
      return;
    }

    if ((ev.key === 'Delete' || ev.key === 'Backspace') && this.selectedId) {
      if (isEditableElement(ev.target) || isEditableElement(this.deps.stageEl.ownerDocument?.activeElement ?? null)) {
        return;
      }
      ev.preventDefault();
      this.deleteInteractive(this.selectedId);
    }
  }

  private triggerTextFlow(kind: MarkupKind, params: number[], worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this.mintLocalId();
    const gen = this.flowGen;
    let settled = false;
    const complete = (text: string) => {
      if (settled || this.disposed || this.flowGen !== gen) return;
      settled = true;
      if (this.pendingTextSetter === complete) this.pendingTextSetter = null;
      this.popovers.closeCard();
      const trimmed = text.trim();
      if (kind === 'text' && !trimmed) return;
      this.createEnvelopeAndEmit(kind, params, { text: trimmed }, localId);
    };
    const cancel = () => {
      if (settled) return;
      settled = true;
      if (this.pendingTextSetter === complete) this.pendingTextSetter = null;
      this.popovers.closeCard();
    };
    this.pendingTextSetter = complete;

    if (typeof this.textHooks.onInputText === 'function') {
      const ctx: XCadTextHookContext = { localId, kind, worldPos, screenPos, defaultText: '', setText: complete, cancel };
      this.textHooks.onInputText(ctx);
      return;
    }
    this.popovers.openTextCard({
      kind: 'text',
      anchorPx: screenPos,
      title: this.deps.strings.annKinds[kind] ?? this.deps.strings.annotations,
      placeholder: this.deps.strings.annTextPlaceholder,
      onConfirm: complete,
      onCancel: cancel,
    });
  }

  private triggerReviewFlow(params: number[], worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this.mintLocalId();
    const gen = this.flowGen;
    const bboxWcs = computeParamsBbox(params, 'rev-cloud-leader');
    const screenshotDataUrl = this.cropWcsBboxToPngDataUrl(bboxWcs);
    let settled = false;
    const complete = (text: string) => {
      if (settled || this.disposed || this.flowGen !== gen) return;
      settled = true;
      if (this.pendingReviewSetter === complete) this.pendingReviewSetter = null;
      this.popovers.closeCard();
      this.createEnvelopeAndEmit('rev-cloud-leader', params, { text: text.trim(), screenshotDataUrl }, localId);
    };
    const cancel = () => {
      if (settled) return;
      settled = true;
      if (this.pendingReviewSetter === complete) this.pendingReviewSetter = null;
      this.popovers.closeCard();
    };
    this.pendingReviewSetter = complete;

    const ctx: XCadReviewHookContext = {
      localId,
      kind: 'rev-cloud-leader',
      worldPos,
      screenPos,
      defaultText: '',
      screenshotDataUrl,
      bboxWcs,
      setText: complete,
      cancel,
    };
    this.reviewHooks.onScreenshot?.(screenshotDataUrl, ctx);
    if (settled || this.disposed || this.flowGen !== gen) return;
    if (typeof this.reviewHooks.onInputText === 'function') {
      this.reviewHooks.onInputText(ctx);
      return;
    }
    this.popovers.openTextCard({
      kind: 'review',
      anchorPx: screenPos,
      title: this.deps.strings.annReviewTitle,
      placeholder: this.deps.strings.annTextPlaceholder,
      screenshotDataUrl,
      onConfirm: complete,
      onCancel: cancel,
    });
  }

  private triggerStampFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this.mintLocalId();
    const gen = this.flowGen;
    let settled = false;
    const complete = (data: XCadStampData) => {
      if (settled || this.disposed || this.flowGen !== gen) return;
      settled = true;
      if (this.pendingStampSetter === complete) this.pendingStampSetter = null;
      this.popovers.closeCard();
      const preset: StampPresetId = data.stampPreset ?? 'approved';
      const params = buildMarkupParams('stamp', [worldPos], {
        worldUnitScale: this.currentWorldScale(),
        stampPreset: preset,
      });
      this.createEnvelopeAndEmit(
        'stamp',
        params,
        {
          stampPreset: preset,
          stampTitle: data.stampTitle ?? STAMP_PRESETS.find((p) => p.id === preset)?.label ?? '合格',
          ...(data.stampAuthor ? { stampAuthor: data.stampAuthor } : {}),
          ...(data.stampDate ? { stampDate: data.stampDate } : {}),
          ...(data.color ? { color: data.color } : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      if (settled) return;
      settled = true;
      if (this.pendingStampSetter === complete) this.pendingStampSetter = null;
      this.popovers.closeCard();
    };
    this.pendingStampSetter = complete;

    if (typeof this.stampHooks.onStampPlaced === 'function') {
      const ctx: XCadStampHookContext = { localId, worldPos, screenPos, setStampData: complete, cancel };
      this.stampHooks.onStampPlaced(ctx);
      return;
    }
    this.popovers.openStampPicker({
      anchorPx: screenPos,
      catalog: this.stampHooks.catalog ?? DEFAULT_SDK_STAMP_CATALOG,
      onPick: complete,
      onCancel: cancel,
    });
  }

  private triggerPhotoPinFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this.mintLocalId();
    const gen = this.flowGen;
    let settled = false;
    const complete = (attachments: XCadAnnotationAttachment[], caption?: string) => {
      if (settled || this.disposed || this.flowGen !== gen) return;
      settled = true;
      const params = buildMarkupParams('photo-pin', [worldPos], { worldUnitScale: this.currentWorldScale() });
      this.createEnvelopeAndEmit(
        'photo-pin',
        params,
        {
          attachments: attachments.map((a) => cloneDeep(a)),
          ...(caption ? { text: caption } : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      settled = true;
      this.popovers.closeCard();
    };

    if (typeof this.photoPinHooks.onSelectPhotos === 'function') {
      const ctx: XCadPhotoPinHookContext = { localId, worldPos, screenPos, setPhotos: complete, cancel };
      this.photoPinHooks.onSelectPhotos(ctx);
      return;
    }
    this.popovers.openPhotoPinPicker({ anchorPx: screenPos, onConfirm: complete, onCancel: cancel });
  }

  private inspectEnvelope(env: XCadAnnotationEnvelope): void {
    const kind = resolveEnvKind(env);
    if (kind === 'photo-pin') {
      if (typeof this.photoPinHooks.onClickPhotoPin === 'function') {
        this.photoPinHooks.onClickPhotoPin(cloneDeep(env));
        return;
      }
      const atts = resolveEnvPhotos(env);
      if (atts.length > 0) {
        this.popovers.openPhotoLightbox(atts, 0, env.content.text ?? '');
        return;
      }
    }
    const label = env.content.text || env.content.stampTitle || this.deps.strings.annKinds[kind] || kind;
    this.deps.onShowToast(label);
  }

  private positionCapsuleForEnvelope(env: XCadAnnotationEnvelope): void {
    const kind = resolveEnvKind(env);
    const [x0, , x1, y1] = computeParamsBbox(env.content.params, kind);
    const s = this.deps.viewer.wcsToScreen((x0 + x1) * 0.5, y1);
    const hasDetails = kind === 'photo-pin' || Boolean(env.content.text) || Boolean(env.content.stampTitle);
    this.popovers.showSelectionCapsule({
      anchorPx: [s.x, s.y],
      showInspect: hasDetails,
      onInspect: () => this.inspectEnvelope(env),
      onDelete: () => this.deleteInteractive(env.localId),
    });
  }

  private strokeSegs(
    ctx: CanvasRenderingContext2D,
    segs: Float64Array,
    color: string,
    lw: number,
    dashed: boolean,
    alpha = 1,
  ): void {
    ctx.save();
    ctx.strokeStyle = color;
    ctx.lineWidth = lw;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    ctx.globalAlpha = alpha;
    if (dashed) ctx.setLineDash([6, 4]);
    ctx.beginPath();
    for (let i = 0; i + 3 < segs.length; i += 4) {
      const a = this.deps.viewer.wcsToScreen(segs[i]!, segs[i + 1]!);
      const b = this.deps.viewer.wcsToScreen(segs[i + 2]!, segs[i + 3]!);
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
    }
    ctx.stroke();
    ctx.restore();
  }

  private drawLabel(
    ctx: CanvasRenderingContext2D,
    color: string,
    text: string,
    x: number,
    y: number,
    align: CanvasTextAlign = 'left',
  ): void {
    ctx.save();
    ctx.font = '500 13px sans-serif';
    ctx.fillStyle = color;
    ctx.textAlign = align;
    ctx.fillText(text, x, y);
    ctx.restore();
  }

  renderOverlay(ctx: CanvasRenderingContext2D): void {
    if (this.disposed) return;
    const active = this.deps.getActiveLayout();
    const activeFileId = this.deps.getActiveFileId();
    let selectedGrips: MarkupGripHandle[] | null = null;

    if (this.visible) {
      const drag = this.dragState;
      for (const env of this.store) {
        if (!matchesActiveScene(env, active, activeFileId)) continue;
        const kind = resolveEnvKind(env);
        const isSelected = env.localId === this.selectedId;
        const effectiveParams = drag && drag.localId === env.localId ? drag.previewParams : env.content.params;
        const tess = this.tessellate(kind, effectiveParams);
        this.drawOne(ctx, kind, effectiveParams, tess, {
          color: resolveColorHex(env.content.color),
          lineWidthPx: env.content.lineWidthPx ?? 2,
          text: env.content.text ?? '',
          stampTitle: env.content.stampTitle,
          attachmentCount: resolveEnvPhotos(env).length,
          isSelected,
          isDraft: false,
        });
        if (isSelected && tess && this.deps.allowAnnotationModify) {
          selectedGrips = tess.grips;
        }
      }
    }

    if (this.cloudDrag?.on && this.cloudDrag.pts.length >= 2) {
      const pts = this.draftCursor ? [...this.cloudDrag.pts, this.draftCursor] : this.cloudDrag.pts;
      const flat = new Float64Array(pts.length * 2);
      for (let i = 0; i < pts.length; i += 1) {
        flat[i * 2] = pts[i]![0];
        flat[i * 2 + 1] = pts[i]![1];
      }
      const lines = this.getWasmEngine()?.tessellate_rev_cloud_draft(this.currentWorldScale() * 1.4, flat, false);
      if (lines && lines.length >= 4) {
        this.strokeSegs(
          ctx,
          lines,
          resolveColorHex(this.activeColor),
          Math.max(1, Math.min(10, this.activeLineWidth)),
          false,
          0.88,
        );
      }
    } else if (this.activeTool === 'rev-cloud-leader' && this.pendingCloudLoop) {
      const k: MarkupKind = this.draftCursor ? 'rev-cloud-leader' : 'rev-cloud-poly';
      const pts = this.draftCursor ? [...this.pendingCloudLoop, this.draftCursor] : this.pendingCloudLoop;
      const params = buildMarkupParams(k, pts, { worldUnitScale: this.currentWorldScale() });
      this.drawOne(ctx, k, params, this.tessellate(k, params), {
        color: resolveColorHex(this.activeColor),
        lineWidthPx: this.activeLineWidth,
        text: '',
        attachmentCount: 0,
        isSelected: false,
        isDraft: true,
      });
    } else if (this.activeTool && this.draftPoints.length > 0) {
      const pts = this.draftCursor ? [...this.draftPoints, this.draftCursor] : [...this.draftPoints];
      if (pts.length >= 2) {
        const params = buildMarkupParams(this.activeTool, pts, {
          worldUnitScale: this.currentWorldScale(),
          stampPreset: 'approved',
        });
        this.drawOne(ctx, this.activeTool, params, this.tessellate(this.activeTool, params), {
          color: resolveColorHex(this.activeColor),
          lineWidthPx: this.activeLineWidth,
          text: '',
          attachmentCount: 0,
          isSelected: false,
          isDraft: true,
        });
      }
    }

    if (selectedGrips && selectedGrips.length > 0) {
      ctx.save();
      ctx.fillStyle = '#3b82f6';
      ctx.strokeStyle = '#ffffff';
      ctx.lineWidth = 1.5;
      for (const g of selectedGrips) {
        const s = this.deps.viewer.wcsToScreen(g.x, g.y);
        ctx.fillRect(s.x - 4, s.y - 4, 8, 8);
        ctx.strokeRect(s.x - 4, s.y - 4, 8, 8);
      }
      ctx.restore();
    }
  }

  private drawOne(
    ctx: CanvasRenderingContext2D,
    kind: MarkupKind,
    params: readonly number[],
    tess: SimpleTess | null,
    opts: {
      color: string;
      lineWidthPx: number;
      text: string;
      stampTitle?: string | undefined;
      attachmentCount: number;
      isSelected: boolean;
      isDraft: boolean;
    },
  ): void {
    const lw = Math.max(1, Math.min(10, opts.lineWidthPx)) + (opts.isSelected ? 0.8 : 0);

    if (tess) {
      if (tess.fills.length >= 6) {
        ctx.save();
        ctx.fillStyle = opts.color;
        ctx.globalAlpha = kind === 'highlighter' ? 0.28 : kind === 'text' ? 0.14 : opts.isDraft ? 0.65 : 0.92;
        ctx.beginPath();
        for (let i = 0; i + 5 < tess.fills.length; i += 6) {
          const a = this.deps.viewer.wcsToScreen(tess.fills[i]!, tess.fills[i + 1]!);
          const b = this.deps.viewer.wcsToScreen(tess.fills[i + 2]!, tess.fills[i + 3]!);
          const c = this.deps.viewer.wcsToScreen(tess.fills[i + 4]!, tess.fills[i + 5]!);
          ctx.moveTo(a.x, a.y);
          ctx.lineTo(b.x, b.y);
          ctx.lineTo(c.x, c.y);
          ctx.closePath();
        }
        ctx.fill();
        ctx.restore();
      }
      if (tess.lines.length >= 4 && kind !== 'highlighter') {
        this.strokeSegs(ctx, tess.lines, opts.color, lw, opts.isDraft);
      }
    }

    if (kind === 'text' && params.length >= 4) {
      const tl = this.deps.viewer.wcsToScreen(Math.min(params[0]!, params[2]!), Math.max(params[1]!, params[3]!));
      this.drawLabel(ctx, opts.color, opts.text || 'Text', tl.x + 4, tl.y + 14);
    } else if ((kind === 'leader-arrow' || kind === 'leader-ortho') && params.length >= 6 && opts.text) {
      const land = this.deps.viewer.wcsToScreen(params[params.length - 2]!, params[params.length - 1]!);
      this.drawLabel(ctx, opts.color, opts.text, land.x + 6, land.y - 4);
    } else if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
      const tbMinX = Math.min(params[4]!, params[6]!);
      const tbMaxX = Math.max(params[4]!, params[6]!);
      const tbMinY = Math.min(params[5]!, params[7]!);
      const tbMaxY = Math.max(params[5]!, params[7]!);
      const borderCode = Math.round(params[3] ?? 0);
      const c00 = this.deps.viewer.wcsToScreen(tbMinX, tbMinY);
      const c10 = this.deps.viewer.wcsToScreen(tbMaxX, tbMinY);
      const c11 = this.deps.viewer.wcsToScreen(tbMaxX, tbMaxY);
      const c01 = this.deps.viewer.wcsToScreen(tbMinX, tbMaxY);
      if (borderCode === 0 || borderCode === 1) {
        ctx.save();
        ctx.strokeStyle = opts.color;
        ctx.lineWidth = lw;
        ctx.lineJoin = 'round';
        ctx.lineCap = 'round';
        ctx.beginPath();
        ctx.moveTo(c00.x, c00.y);
        ctx.lineTo(c10.x, c10.y);
        if (borderCode === 0) {
          ctx.lineTo(c11.x, c11.y);
          ctx.lineTo(c01.x, c01.y);
          ctx.closePath();
        }
        ctx.stroke();
        ctx.restore();
      }
      if (opts.text) {
        this.drawLabel(
          ctx,
          opts.color,
          opts.text,
          (c00.x + c10.x + c11.x + c01.x) * 0.25,
          (c00.y + c10.y + c11.y + c01.y) * 0.25,
          'center',
        );
      }
    } else if (kind === 'rev-cloud-leader' && params.length >= 9 && opts.text) {
      let cx: number;
      let lx: number;
      let ly: number;
      if (params.length >= 11) {
        lx = params[3]!;
        ly = params[4]!;
        let sumX = 0;
        let n = 0;
        for (let i = 5; i + 1 < params.length; i += 2) {
          sumX += params[i]!;
          n += 1;
        }
        cx = n > 0 ? sumX / n : lx;
      } else {
        cx = 0.5 * (params[3]! + params[5]!);
        lx = params[7]!;
        ly = params[8]!;
      }
      const dirX = lx >= cx ? 1 : -1;
      const land = this.deps.viewer.wcsToScreen(lx, ly);
      this.drawLabel(ctx, opts.color, opts.text, land.x + dirX * 6, land.y - 4, dirX >= 0 ? 'left' : 'right');
    } else if (kind === 'stamp' && params.length >= 5) {
      const c = this.deps.viewer.wcsToScreen(params[0]!, params[1]!);
      const title =
        opts.stampTitle ||
        opts.text ||
        STAMP_PRESETS.find((p) => p.code === Math.round(params[4]!))?.label ||
        '合格';
      ctx.save();
      ctx.fillStyle = opts.color;
      ctx.font = '600 14px sans-serif';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(title, c.x, c.y);
      ctx.restore();
    } else if (kind === 'photo-pin' && params.length >= 3) {
      const r = Math.max(1e-4, Math.abs(params[2]!));
      const head = this.deps.viewer.wcsToScreen(params[0]!, params[1]! + 1.55 * r);
      const rPx = Math.max(10, Math.min(28, r * this.deps.viewer.getCamera().scale));
      ctx.save();
      ctx.strokeStyle = opts.color;
      ctx.lineWidth = 1.4;
      const cw = Math.max(8, rPx * 0.85);
      const ch = cw * 0.68;
      ctx.strokeRect(head.x - cw * 0.5, head.y - ch * 0.5, cw, ch);
      if (opts.attachmentCount > 0) {
        const bx = head.x + rPx * 0.75;
        const by = head.y - rPx * 0.75;
        ctx.beginPath();
        ctx.arc(bx, by, 8, 0, Math.PI * 2);
        ctx.fillStyle = opts.color;
        ctx.fill();
        ctx.fillStyle = '#ffffff';
        ctx.font = '600 10px sans-serif';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(String(opts.attachmentCount), bx, by + 0.5);
      }
      if (opts.text) {
        ctx.fillStyle = opts.color;
        ctx.font = '500 12px sans-serif';
        ctx.fillText(opts.text, head.x + rPx + 6, head.y + 4);
      }
      ctx.restore();
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.invalidatePendingFlows();
    clearActiveSdkStage(this.deps.stageEl);
    this.deps.stageEl.removeEventListener('pointerdown', this.onStageActivateBound, { capture: true });
    this.deps.stageEl.removeEventListener('focusin', this.onStageActivateBound, { capture: true });
    const c = this.deps.canvasEl;
    c.removeEventListener('pointerdown', this.onPointerDownBound, { capture: true });
    c.removeEventListener('pointermove', this.onPointerMoveBound, { capture: true });
    c.removeEventListener('pointerup', this.onPointerUpBound, { capture: true });
    c.removeEventListener('pointercancel', this.onPointerCancelBound, { capture: true });
    c.removeEventListener('click', this.onClickBound, { capture: true });
    c.removeEventListener('dblclick', this.onDblClickBound, { capture: true });
    (this.deps.stageEl.ownerDocument ?? document).removeEventListener('keydown', this.onKeyDownBound);
    this.popovers.dispose();
    if (this.wasmEngine) {
      this.wasmEngine.free();
      this.wasmEngine = null;
    }
    this.store.length = 0;
    this.byId.clear();
  }
}
