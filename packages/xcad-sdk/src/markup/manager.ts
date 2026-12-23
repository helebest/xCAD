import {
  WasmMarkupEngine,
  ensureCoreInitialized,
  xcad_markup_hit_test,
} from 'xcad-wasm-worker';
import { ZERO_HANDLE_HEX } from './ent0-table.js';
import {
  REVIEW_REGION_SHAPE_CODE,
  TEXT_BORDER_STYLE_CODE,
  buildMarkupParams,
  computeDynamicCloudChordLen,
  computeDynamicWorldTextHeight,
  deriveDefaultAnchorWcs,
  isReviewLeaderV2Params,
  type BuildMarkupParamsOptions,
} from './params.js';
import {
  DEFAULT_MARKUP_STYLE,
  MARKUP_KIND_CODE,
  type AnnotationAttachment,
  type AnnotationItem,
  type BookmarkItem,
  type MarkupAnchor,
  type MarkupGripHandle,
  type MarkupGripKind,
  type MarkupHitTestResult,
  type MarkupKind,
  type MarkupStyle,
  type MarkupTessellationResult,
} from './types.js';

export {
  REVIEW_REGION_SHAPE_CODE,
  TEXT_BORDER_STYLE_CODE,
  buildMarkupParams,
  computeDynamicCloudChordLen,
  computeDynamicWorldTextHeight,
  deriveDefaultAnchorWcs,
  isReviewLeaderV2Params,
  type BuildMarkupParamsOptions,
};

export interface CreateLocalAnnotationInput {
  annotationId: string;
  docId: string;
  createdRevId?: string;
  anchoredRevId?: string;
  layoutName: string;
  kind: MarkupKind;
  params: number[];
  anchor?: MarkupAnchor;
  style?: Partial<MarkupStyle>;
  contentText?: string;
  attachments?: AnnotationAttachment[];
  authorSub?: string;
  authorName?: string;
  authorRole?: string;
  nowMs?: number;
}

export function createLocalAnnotation(input: CreateLocalAnnotationInput): AnnotationItem {
  const now = input.nowMs ?? Date.now();
  const style: MarkupStyle = { ...DEFAULT_MARKUP_STYLE, ...input.style };
  const anchor: MarkupAnchor = input.anchor ?? {
    mode: 'manual_wcs',
    entityHandleHex: ZERO_HANDLE_HEX,
    viewportId: 0,
    entityGeomHash32: 0,
    entityBboxWcs: null,
    anchorWcs: deriveDefaultAnchorWcs(input.kind, input.params),
  };
  const out: AnnotationItem = {
    annotationId: input.annotationId,
    docId: input.docId,
    createdRevId: input.createdRevId ?? 'local',
    anchoredRevId: input.anchoredRevId ?? input.createdRevId ?? 'local',
    layoutName: input.layoutName,
    kind: input.kind,
    anchor,
    geometry: { params: [...input.params] },
    style,
    contentText: input.contentText ?? '',
    status: 'open',
    severity: 'minor',
    assignee: '',
    authorSub: input.authorSub ?? 'local-reviewer',
    authorName: input.authorName ?? '演示用户',
    authorRole: input.authorRole ?? '',
    snapshotHashHex: null,
    itemRev: 1,
    createdAtMs: now,
    updatedAtMs: now,
  };
  if (input.attachments && input.attachments.length > 0) {
    out.attachments = input.attachments.map((a) => ({ ...a }));
  }
  return out;
}

export interface GripDragSession {
  annotationId: string;
  gripId: number;
  startItemRev: number;
  originalParams: number[];
  previewParams: number[];
}

export interface GripDragCommit {
  annotationId: string;
  baseRev: number;
  previousParams: number[];
  nextParams: number[];
}

export type UndoRedoOperation =
  | {
      kind: 'update';
      annotationId: string;
      baseRev: number;
      params?: number[];
      style?: MarkupStyle;
      contentText?: string;
    }
  | {
      kind: 'create';
      item: AnnotationItem;
    }
  | {
      kind: 'delete';
      annotationId: string;
      item: AnnotationItem;
    };

export interface MarkupHitTestOptions {
  /** Optional paper-space viewport clip predicate: returns `false` if `(worldX, worldY)` lies outside `viewportId`. */
  isPointInViewport?: (viewportId: number, worldX: number, worldY: number) => boolean;
  /** Optional camera scale (CSS px per world unit) used for exact screen-space callout box hit-testing. */
  cameraScale?: number;
  /** Optional camera view rotation in radians (matching `CadCamera.rotationRad`) for rotated callout box hit-testing. */
  cameraRotationRad?: number;
}

interface HistoryRecord {
  kind: 'create' | 'update' | 'delete';
  annotationId: string;
  beforeItem?: AnnotationItem;
  afterItem?: AnnotationItem;
  beforeParams?: number[];
  afterParams?: number[];
  beforeStyle?: MarkupStyle;
  afterStyle?: MarkupStyle;
  beforeContentText?: string;
  afterContentText?: string;
}

interface ScopedHistory {
  undo: HistoryRecord[];
  redo: HistoryRecord[];
}

interface TessCacheEntry {
  kind: MarkupKind;
  itemRev: number;
  paramsKey: string;
  result: MarkupTessellationResult;
}

const MAX_UNDO_DEPTH = 64;
const DEFAULT_SCOPE_KEY = '__default__';

function paramsEqual(a: readonly number[], b: readonly number[], eps = 1e-6): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (Math.abs((a[i] ?? 0) - (b[i] ?? 0)) > eps) return false;
  }
  return true;
}

function stylesEqual(a: MarkupStyle, b: MarkupStyle): boolean {
  return (
    a.color === b.color &&
    a.lineWidthPx === b.lineWidthPx &&
    a.opacity === b.opacity &&
    a.fontSizePx === b.fontSizePx &&
    a.bordered === b.bordered &&
    a.stampPreset === b.stampPreset &&
    a.stampTitle === b.stampTitle &&
    a.stampAuthor === b.stampAuthor &&
    a.stampDate === b.stampDate &&
    a.regionShape === b.regionShape &&
    a.borderStyle === b.borderStyle &&
    a.textColor === b.textColor &&
    a.closed === b.closed &&
    a.worldTextHeight === b.worldTextHeight
  );
}

function makeParamsCacheKey(params: readonly number[]): string {
  return params.join(',');
}

/**
 * Stateful SDK markup manager backed by `xcad-core` WASM (`WasmMarkupEngine` + `xcad_markup_hit_test`),
 * driving cached 60fps tessellation, blue Grip handle drag previews, viewport-aware hit-testing,
 * and scene-scoped live-`itemRev` undo/redo.
 */
export class MarkupSessionManager {
  private engine: WasmMarkupEngine | null = null;
  private readonly items = new Map<string, AnnotationItem>();
  private readonly tessCache = new Map<string, TessCacheEntry>();
  private readonly historyByScope = new Map<string, ScopedHistory>();
  private activeScopeKey = DEFAULT_SCOPE_KEY;
  private selectedId: string | null = null;
  private visible = true;
  private dragSession: GripDragSession | null = null;
  private disposed = false;
  private recreateLocalSeq = 0;

  /** Ensures the underlying `xcad-core` WASM module is initialized before synchronous calls. */
  async ensureReady(): Promise<void> {
    if (this.disposed) return;
    await ensureCoreInitialized();
    if (this.disposed) return;
    this.tryEnsureEngine();
  }

  private tryEnsureEngine(): WasmMarkupEngine | null {
    if (this.disposed) {
      throw new Error('MarkupSessionManager has been disposed');
    }
    if (!this.engine) {
      try {
        this.engine = new WasmMarkupEngine();
      } catch {
        return null;
      }
    }
    return this.engine;
  }

  private getScopeHistory(): ScopedHistory {
    let bucket = this.historyByScope.get(this.activeScopeKey);
    if (!bucket) {
      bucket = { undo: [], redo: [] };
      this.historyByScope.set(this.activeScopeKey, bucket);
    }
    return bucket;
  }

  /**
   * Switches the active scene scope (`${docId}:${layoutName}`) so undo/redo stacks are strictly
   * isolated per document & layout and never leak edits across drawings.
   */
  setActiveSceneScope(scopeKey: string): void {
    const normalized = scopeKey.trim() || DEFAULT_SCOPE_KEY;
    if (this.activeScopeKey !== normalized) {
      this.activeScopeKey = normalized;
      this.dragSession = null;
      this.selectedId = null;
    }
  }

  getActiveSceneScope(): string {
    return this.activeScopeKey;
  }

  clearScopeHistory(scopeKey = this.activeScopeKey): void {
    this.historyByScope.delete(scopeKey);
  }

  /** Evicts all history scopes belonging to `docId` (prefixed `${docId}:`) when closing a drawing tab. */
  clearDocScopes(docId: string): void {
    const prefix = `${docId}:`;
    for (const key of Array.from(this.historyByScope.keys())) {
      if (key === docId || key.startsWith(prefix)) {
        this.historyByScope.delete(key);
      }
    }
  }

  isVisible(): boolean {
    return this.visible;
  }

  setVisible(visible: boolean): void {
    this.visible = visible;
    if (!visible) {
      this.cancelGripDrag();
    }
  }

  getSelectedId(): string | null {
    return this.selectedId;
  }

  select(annotationId: string | null): void {
    if (annotationId !== null && !this.items.has(annotationId)) {
      this.selectedId = null;
      return;
    }
    this.selectedId = annotationId;
  }

  get(annotationId: string): AnnotationItem | undefined {
    return this.items.get(annotationId);
  }

  list(layoutName?: string): AnnotationItem[] {
    const out: AnnotationItem[] = [];
    for (const item of this.items.values()) {
      if (layoutName === undefined || item.layoutName === layoutName) {
        out.push(item);
      }
    }
    return out;
  }

  replaceAll(items: readonly AnnotationItem[], options: { clearHistory?: boolean } = {}): void {
    this.items.clear();
    this.tessCache.clear();
    for (const item of items) {
      this.items.set(item.annotationId, cloneAnnotation(item));
    }
    if (this.selectedId && !this.items.has(this.selectedId)) {
      this.selectedId = null;
    }
    this.dragSession = null;
    if (options.clearHistory) {
      this.clearScopeHistory();
    }
  }

  upsert(item: AnnotationItem, recordUndo = false): void {
    const cloned = cloneAnnotation(item);
    const existing = this.items.get(item.annotationId);
    this.items.set(item.annotationId, cloned);
    this.tessCache.delete(item.annotationId);
    if (recordUndo) {
      if (!existing) {
        this.pushHistory({
          kind: 'create',
          annotationId: cloned.annotationId,
          afterItem: cloneAnnotation(cloned),
        });
      } else {
        const paramsChanged = !paramsEqual(existing.geometry.params, cloned.geometry.params, 1e-9);
        const styleChanged = !stylesEqual(existing.style, cloned.style);
        const textChanged = existing.contentText !== cloned.contentText;
        if (paramsChanged || styleChanged || textChanged) {
          const rec: HistoryRecord = {
            kind: 'update',
            annotationId: cloned.annotationId,
          };
          if (paramsChanged) {
            rec.beforeParams = [...existing.geometry.params];
            rec.afterParams = [...cloned.geometry.params];
          }
          if (styleChanged) {
            rec.beforeStyle = { ...existing.style };
            rec.afterStyle = { ...cloned.style };
          }
          if (textChanged) {
            rec.beforeContentText = existing.contentText;
            rec.afterContentText = cloned.contentText;
          }
          this.pushHistory(rec);
        }
      }
    }
  }

  remove(annotationId: string, recordUndo = false): AnnotationItem | null {
    const existing = this.items.get(annotationId);
    if (!existing) return null;
    this.items.delete(annotationId);
    this.tessCache.delete(annotationId);
    if (this.selectedId === annotationId) {
      this.selectedId = null;
    }
    if (this.dragSession?.annotationId === annotationId) {
      this.dragSession = null;
    }
    if (recordUndo) {
      this.pushHistory({
        kind: 'delete',
        annotationId,
        beforeItem: cloneAnnotation(existing),
      });
    }
    return existing;
  }

  /**
   * Replaces a temporary optimistic `localId` with the persisted server `saved` item,
   * updating `selectedId`, active grip drag session, and undo/redo history atomically.
   * Returns `false` if `localId` was already deleted locally before `POST` completed (does NOT resurrect).
   */
  rebindAnnotationId(localId: string, saved: AnnotationItem): boolean {
    const existing = this.items.get(localId);
    const patchHistory = (stack: HistoryRecord[]) => {
      for (const rec of stack) {
        if (rec.annotationId === localId) {
          rec.annotationId = saved.annotationId;
        }
        if (rec.afterItem?.annotationId === localId) {
          rec.afterItem = {
            ...rec.afterItem,
            annotationId: saved.annotationId,
            itemRev: saved.itemRev,
          };
        }
        if (rec.beforeItem?.annotationId === localId) {
          rec.beforeItem = {
            ...rec.beforeItem,
            annotationId: saved.annotationId,
            itemRev: saved.itemRev,
          };
        }
      }
    };
    for (const scope of this.historyByScope.values()) {
      patchHistory(scope.undo);
      patchHistory(scope.redo);
    }

    if (!existing) {
      // Item was already removed/undone locally while POST was in flight; never resurrect.
      return false;
    }

    const merged = cloneAnnotation(saved);
    if (existing.updatedAtMs > merged.updatedAtMs) {
      merged.geometry = { params: [...existing.geometry.params] };
      merged.contentText = existing.contentText;
      merged.style = { ...existing.style };
    }
    this.items.delete(localId);
    this.tessCache.delete(localId);
    this.items.set(merged.annotationId, merged);
    if (this.selectedId === localId) {
      this.selectedId = merged.annotationId;
    }
    if (this.dragSession?.annotationId === localId) {
      this.dragSession.annotationId = merged.annotationId;
    }
    return true;
  }

  clearLayout(layoutName: string): string[] {
    const removedIds: string[] = [];
    for (const [id, item] of this.items.entries()) {
      if (item.layoutName === layoutName) {
        this.items.delete(id);
        this.tessCache.delete(id);
        removedIds.push(id);
      }
    }
    if (this.selectedId && !this.items.has(this.selectedId)) {
      this.selectedId = null;
    }
    if (this.dragSession && !this.items.has(this.dragSession.annotationId)) {
      this.dragSession = null;
    }
    this.clearScopeHistory();
    return removedIds;
  }

  /**
   * Tessellates an annotation with per-`(annotationId, kind, itemRev, params)` caching so
   * 60fps pan/zoom redraws avoid re-running WASM tessellation for unchanged markups.
   */
  tessellate(item: AnnotationItem): MarkupTessellationResult | null {
    const isDraggingThis =
      this.dragSession !== null && this.dragSession.annotationId === item.annotationId;
    if (isDraggingThis) {
      return this.tessellateRaw(item.kind, this.dragSession!.previewParams);
    }
    const paramsKey = makeParamsCacheKey(item.geometry.params);
    const cached = this.tessCache.get(item.annotationId);
    if (
      cached &&
      cached.kind === item.kind &&
      cached.itemRev === item.itemRev &&
      cached.paramsKey === paramsKey
    ) {
      return cached.result;
    }
    const result = this.tessellateRaw(item.kind, item.geometry.params);
    if (result) {
      this.tessCache.set(item.annotationId, {
        kind: item.kind,
        itemRev: item.itemRev,
        paramsKey,
        result,
      });
    }
    return result;
  }

  /** Directly tessellates a `(kind, params)` draft (e.g. live rubber-band creation preview). */
  tessellateRaw(kind: MarkupKind, params: readonly number[]): MarkupTessellationResult | null {
    const eng = this.tryEnsureEngine();
    if (!eng) return null;
    const code = MARKUP_KIND_CODE[kind];
    const ok = eng.tessellate(code, new Float64Array(params));
    if (!ok) return null;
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
    const bboxWcs = computeBboxFromBuffers(lines, fills, grips, kind, params);
    return { lines, fills, grips, bboxWcs };
  }

  /** Tessellates an open or closed freehand rev-cloud draft path via WASM outward-normalized geometry. */
  tessellateRevCloudDraft(
    chordLen: number,
    flatPts: Float64Array,
    closed: boolean,
  ): Float64Array | null {
    const eng = this.tryEnsureEngine();
    return eng ? eng.tessellate_rev_cloud_draft(chordLen, flatPts, closed) : null;
  }

  /**
   * Hit-tests all visible annotations in `layoutName`.
   * Checks the currently selected annotation's Grips first, and honors optional `isPointInViewport`
   * clipping for paper-space viewport markups (`viewportId > 0`).
   */
  hitTest(
    worldX: number,
    worldY: number,
    tolWorld: number,
    layoutName?: string,
    options: MarkupHitTestOptions = {},
  ): MarkupHitTestResult | null {
    if (!this.visible) return null;
    const passesViewport = (item: AnnotationItem): boolean => {
      if (item.anchor.viewportId > 0 && options.isPointInViewport) {
        return options.isPointInViewport(item.anchor.viewportId, worldX, worldY);
      }
      return true;
    };

    const runHitTest = (item: AnnotationItem): Float64Array | null => {
      try {
        return xcad_markup_hit_test(
          MARKUP_KIND_CODE[item.kind],
          new Float64Array(item.geometry.params),
          worldX,
          worldY,
          tolWorld,
        );
      } catch {
        return null;
      }
    };

    // 1. Priority: grips of the currently selected annotation
    if (this.selectedId) {
      const sel = this.items.get(this.selectedId);
      if (sel && (layoutName === undefined || sel.layoutName === layoutName) && passesViewport(sel)) {
        const res = runHitTest(sel);
        if (res && res.length >= 3 && res[0] === 1) {
          return {
            annotationId: sel.annotationId,
            hitType: 'grip',
            gripId: Math.round(res[1]!),
            dist: res[2]!,
          };
        }
      }
    }

    // 2. Scan remaining items in reverse creation order (topmost wins on ties)
    const list = this.list(layoutName);
    let best: MarkupHitTestResult | null = null;
    for (let i = list.length - 1; i >= 0; i -= 1) {
      const item = list[i]!;
      if (!passesViewport(item)) continue;
      const res = runHitTest(item);
      let hitType: 'grip' | 'body' | null = null;
      let gripId = -1;
      let dist = Number.POSITIVE_INFINITY;
      if (res && res.length >= 3) {
        hitType = res[0] === 1 ? 'grip' : 'body';
        gripId = hitType === 'grip' ? Math.round(res[1]!) : -1;
        dist = res[2]!;
      }
      // Include leader callout text box interior in hit-testing (rotation-aware) so clicking
      // anywhere inside a `leader-arrow` / `leader-ortho` text box selects the annotation cleanly.
      if (
        hitTestLeaderCalloutBox(
          item,
          worldX,
          worldY,
          tolWorld,
          options.cameraScale,
          options.cameraRotationRad ?? 0,
        )
      ) {
        if (hitType !== 'grip') {
          hitType = 'body';
          gripId = -1;
          dist = 0;
        }
      }
      if (!hitType) continue;
      if (
        best === null ||
        (hitType === 'grip' && best.hitType !== 'grip') ||
        (hitType === best.hitType && dist < best.dist)
      ) {
        best = {
          annotationId: item.annotationId,
          hitType,
          gripId,
          dist,
        };
      }
    }
    return best;
  }

  getActiveGripDrag(): GripDragSession | null {
    return this.dragSession;
  }

  beginGripDrag(annotationId: string, gripId: number): boolean {
    const item = this.items.get(annotationId);
    if (!item) return false;
    this.selectedId = annotationId;
    this.dragSession = {
      annotationId,
      gripId,
      startItemRev: item.itemRev,
      originalParams: [...item.geometry.params],
      previewParams: [...item.geometry.params],
    };
    return true;
  }

  updateGripDrag(targetWorldX: number, targetWorldY: number): number[] | null {
    if (!this.dragSession) return null;
    const item = this.items.get(this.dragSession.annotationId);
    if (!item) return null;
    const eng = this.tryEnsureEngine();
    if (!eng) return null;
    const updated = eng.apply_grip_drag(
      MARKUP_KIND_CODE[item.kind],
      new Float64Array(this.dragSession.originalParams),
      this.dragSession.gripId,
      targetWorldX,
      targetWorldY,
    );
    this.dragSession.previewParams = Array.from(updated);
    return [...this.dragSession.previewParams];
  }

  commitGripDrag(): GripDragCommit | null {
    if (!this.dragSession) return null;
    const session = this.dragSession;
    this.dragSession = null;
    const item = this.items.get(session.annotationId);
    if (!item) return null;

    if (paramsEqual(session.originalParams, session.previewParams, 1e-9)) {
      return null;
    }

    const baseRev = session.startItemRev;
    item.geometry = { params: [...session.previewParams] };
    item.updatedAtMs = Date.now();
    this.tessCache.delete(item.annotationId);
    this.pushHistory({
      kind: 'update',
      annotationId: item.annotationId,
      beforeParams: [...session.originalParams],
      afterParams: [...session.previewParams],
    });
    return {
      annotationId: item.annotationId,
      baseRev,
      previousParams: session.originalParams,
      nextParams: session.previewParams,
    };
  }

  cancelGripDrag(): boolean {
    if (!this.dragSession) return false;
    this.dragSession = null;
    return true;
  }

  canUndo(): boolean {
    return (this.historyByScope.get(this.activeScopeKey)?.undo.length ?? 0) > 0;
  }

  canRedo(): boolean {
    return (this.historyByScope.get(this.activeScopeKey)?.redo.length ?? 0) > 0;
  }

  /**
   * Peeks the resulting server mutation (`create` | `delete` | `update`) and annotation author
   * for the top live undo entry in the active scene scope without mutating stacks.
   * Skips obsolete `update` entries whose target annotation was deleted remotely so deleted items
   * never permanently block earlier valid history.
   */
  peekUndo(): { opKind: 'create' | 'delete' | 'update'; authorSub: string } | null {
    const stack = this.historyByScope.get(this.activeScopeKey)?.undo;
    if (!stack || stack.length === 0) return null;
    for (let i = stack.length - 1; i >= 0; i -= 1) {
      const rec = stack[i]!;
      if (rec.kind === 'update') {
        const current = this.items.get(rec.annotationId);
        if (!current) continue;
        return { opKind: 'update', authorSub: current.authorSub };
      }
      if (rec.kind === 'create' && rec.afterItem) {
        const target = this.items.get(rec.annotationId) ?? rec.afterItem;
        return { opKind: 'delete', authorSub: target.authorSub };
      }
      if (rec.kind === 'delete' && rec.beforeItem) {
        return { opKind: 'create', authorSub: rec.beforeItem.authorSub };
      }
    }
    return null;
  }

  /**
   * Peeks the resulting server mutation (`create` | `delete` | `update`) and annotation author
   * for the top live redo entry in the active scene scope without mutating stacks.
   * Skips obsolete `update` entries whose target annotation was deleted remotely.
   */
  peekRedo(): { opKind: 'create' | 'delete' | 'update'; authorSub: string } | null {
    const stack = this.historyByScope.get(this.activeScopeKey)?.redo;
    if (!stack || stack.length === 0) return null;
    for (let i = stack.length - 1; i >= 0; i -= 1) {
      const rec = stack[i]!;
      if (rec.kind === 'update') {
        const current = this.items.get(rec.annotationId);
        if (!current) continue;
        return { opKind: 'update', authorSub: current.authorSub };
      }
      if (rec.kind === 'create' && rec.afterItem) {
        return { opKind: 'create', authorSub: rec.afterItem.authorSub };
      }
      if (rec.kind === 'delete' && rec.beforeItem) {
        const target = this.items.get(rec.annotationId) ?? rec.beforeItem;
        return { opKind: 'delete', authorSub: target.authorSub };
      }
    }
    return null;
  }

  private mintRecreatedLocalId(): string {
    this.recreateLocalSeq += 1;
    return `local-ann-r-${Date.now()}-${this.recreateLocalSeq}`;
  }

  private rewriteScopeAnnotationId(scope: ScopedHistory, oldId: string, newId: string): void {
    const rewriteStack = (stack: HistoryRecord[]) => {
      for (const rec of stack) {
        if (rec.annotationId === oldId) {
          rec.annotationId = newId;
        }
        if (rec.afterItem?.annotationId === oldId) {
          rec.afterItem = { ...rec.afterItem, annotationId: newId, itemRev: 1 };
        }
        if (rec.beforeItem?.annotationId === oldId) {
          rec.beforeItem = { ...rec.beforeItem, annotationId: newId, itemRev: 1 };
        }
      }
    };
    rewriteStack(scope.undo);
    rewriteStack(scope.redo);
  }

  /**
   * Pops the latest undo record in the active scene scope, guards against overwriting concurrent
   * remote edits on recorded fields, mints fresh temp IDs on re-create to avoid in-flight POST/DELETE
   * collisions, and returns an `UndoRedoOperation` carrying the LIVE `annotation.itemRev`.
   */
  undo(): UndoRedoOperation | null {
    const scope = this.getScopeHistory();
    let rec: HistoryRecord | undefined;
    while ((rec = scope.undo.pop()) !== undefined) {
      if (rec.kind === 'update' && !this.items.has(rec.annotationId)) {
        continue;
      }
      break;
    }
    if (!rec) return null;

    if (rec.kind === 'update') {
      const current = this.items.get(rec.annotationId);
      if (!current) return null;
      // Guard: if a concurrent remote collaborator already altered any recorded field,
      // do not blindly overwrite their edit with our stale undo snapshot.
      if (rec.afterParams && !paramsEqual(current.geometry.params, rec.afterParams, 1e-5)) {
        return null;
      }
      if (rec.afterStyle && !stylesEqual(current.style, rec.afterStyle)) {
        return null;
      }
      if (rec.afterContentText !== undefined && current.contentText !== rec.afterContentText) {
        return null;
      }
      scope.redo.push(rec);
      const liveBaseRev = current.itemRev;
      const op: UndoRedoOperation = {
        kind: 'update',
        annotationId: rec.annotationId,
        baseRev: liveBaseRev,
      };
      if (rec.beforeParams) {
        current.geometry = { params: [...rec.beforeParams] };
        op.params = [...rec.beforeParams];
      }
      if (rec.beforeStyle) {
        current.style = { ...rec.beforeStyle };
        op.style = { ...rec.beforeStyle };
      }
      if (rec.beforeContentText !== undefined) {
        current.contentText = rec.beforeContentText;
        op.contentText = rec.beforeContentText;
      }
      current.updatedAtMs = Date.now();
      this.tessCache.delete(rec.annotationId);
      return op;
    }
    scope.redo.push(rec);
    if (rec.kind === 'create' && rec.afterItem) {
      const removed = this.items.get(rec.annotationId) ?? rec.afterItem;
      this.items.delete(rec.annotationId);
      this.tessCache.delete(rec.annotationId);
      if (this.selectedId === rec.annotationId) this.selectedId = null;
      return { kind: 'delete', annotationId: rec.annotationId, item: cloneAnnotation(removed) };
    }
    if (rec.kind === 'delete' && rec.beforeItem) {
      const oldId = rec.annotationId;
      const freshId = this.mintRecreatedLocalId();
      this.rewriteScopeAnnotationId(scope, oldId, freshId);
      const restored = cloneAnnotation(rec.beforeItem);
      restored.annotationId = freshId;
      restored.itemRev = 1;
      restored.updatedAtMs = Date.now();
      this.items.set(freshId, restored);
      this.tessCache.delete(freshId);
      return { kind: 'create', item: cloneAnnotation(restored) };
    }
    return null;
  }

  redo(): UndoRedoOperation | null {
    const scope = this.getScopeHistory();
    let rec: HistoryRecord | undefined;
    while ((rec = scope.redo.pop()) !== undefined) {
      if (rec.kind === 'update' && !this.items.has(rec.annotationId)) {
        continue;
      }
      break;
    }
    if (!rec) return null;

    if (rec.kind === 'update') {
      const current = this.items.get(rec.annotationId);
      if (!current) return null;
      if (rec.beforeParams && !paramsEqual(current.geometry.params, rec.beforeParams, 1e-5)) {
        return null;
      }
      if (rec.beforeStyle && !stylesEqual(current.style, rec.beforeStyle)) {
        return null;
      }
      if (rec.beforeContentText !== undefined && current.contentText !== rec.beforeContentText) {
        return null;
      }
      scope.undo.push(rec);
      const liveBaseRev = current.itemRev;
      const op: UndoRedoOperation = {
        kind: 'update',
        annotationId: rec.annotationId,
        baseRev: liveBaseRev,
      };
      if (rec.afterParams) {
        current.geometry = { params: [...rec.afterParams] };
        op.params = [...rec.afterParams];
      }
      if (rec.afterStyle) {
        current.style = { ...rec.afterStyle };
        op.style = { ...rec.afterStyle };
      }
      if (rec.afterContentText !== undefined) {
        current.contentText = rec.afterContentText;
        op.contentText = rec.afterContentText;
      }
      current.updatedAtMs = Date.now();
      this.tessCache.delete(rec.annotationId);
      return op;
    }
    scope.undo.push(rec);
    if (rec.kind === 'create' && rec.afterItem) {
      const oldId = rec.annotationId;
      const freshId = this.mintRecreatedLocalId();
      this.rewriteScopeAnnotationId(scope, oldId, freshId);
      const restored = cloneAnnotation(rec.afterItem);
      restored.annotationId = freshId;
      restored.itemRev = 1;
      restored.updatedAtMs = Date.now();
      this.items.set(freshId, restored);
      this.tessCache.delete(freshId);
      return { kind: 'create', item: cloneAnnotation(restored) };
    }
    if (rec.kind === 'delete' && rec.beforeItem) {
      const removed = this.items.get(rec.annotationId) ?? rec.beforeItem;
      this.items.delete(rec.annotationId);
      this.tessCache.delete(rec.annotationId);
      if (this.selectedId === rec.annotationId) this.selectedId = null;
      return { kind: 'delete', annotationId: rec.annotationId, item: cloneAnnotation(removed) };
    }
    return null;
  }

  private pushHistory(rec: HistoryRecord): void {
    const scope = this.getScopeHistory();
    scope.undo.push(rec);
    if (scope.undo.length > MAX_UNDO_DEPTH) {
      scope.undo.shift();
    }
    scope.redo = [];
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.engine) {
      this.engine.free();
      this.engine = null;
    }
    this.items.clear();
    this.tessCache.clear();
    this.historyByScope.clear();
    this.dragSession = null;
  }
}

/**
 * Viewport Bookmark controller (`A-13`) storing saved Layout World camera extents per document/layout.
 */
export class BookmarkManager {
  private readonly bookmarks = new Map<string, BookmarkItem>();

  replaceAll(items: readonly BookmarkItem[]): void {
    this.bookmarks.clear();
    for (const item of items) {
      this.bookmarks.set(item.bookmarkId, {
        ...item,
        bboxWcs: [...item.bboxWcs] as [number, number, number, number],
      });
    }
  }

  add(item: BookmarkItem): BookmarkItem {
    const copy: BookmarkItem = {
      ...item,
      bboxWcs: [...item.bboxWcs] as [number, number, number, number],
    };
    this.bookmarks.set(copy.bookmarkId, copy);
    return copy;
  }

  get(bookmarkId: string): BookmarkItem | undefined {
    return this.bookmarks.get(bookmarkId);
  }

  list(layoutName?: string): BookmarkItem[] {
    const out: BookmarkItem[] = [];
    for (const item of this.bookmarks.values()) {
      if (layoutName === undefined || item.layoutName === layoutName) {
        out.push(item);
      }
    }
    return out.sort((a, b) => b.createdAtMs - a.createdAtMs);
  }

  rename(bookmarkId: string, title: string): boolean {
    const item = this.bookmarks.get(bookmarkId);
    const trimmed = title.trim();
    if (!item || !trimmed) return false;
    item.title = trimmed;
    return true;
  }

  /**
   * Rebinds a temporary optimistic `localId` to the server-assigned `saved` bookmark without
   * resurrecting it if it was already removed locally while `POST` was in flight.
   */
  rebindBookmarkId(localId: string, saved: BookmarkItem): boolean {
    const existing = this.bookmarks.get(localId);
    if (!existing) return false;
    const copy: BookmarkItem = {
      ...saved,
      title: existing.title || saved.title,
      bboxWcs: [...saved.bboxWcs] as [number, number, number, number],
    };
    this.bookmarks.delete(localId);
    this.bookmarks.set(copy.bookmarkId, copy);
    return true;
  }

  remove(bookmarkId: string): boolean {
    return this.bookmarks.delete(bookmarkId);
  }

  clear(): void {
    this.bookmarks.clear();
  }
}

function hitTestLeaderCalloutBox(
  item: AnnotationItem,
  worldX: number,
  worldY: number,
  tolWorld: number,
  cameraScale?: number,
  cameraRotationRad = 0,
): boolean {
  if (item.kind !== 'leader-arrow' && item.kind !== 'leader-ortho') return false;
  const label = item.contentText.trim();
  const params = item.geometry.params;
  if (!label || params.length < 6) return false;
  const n = params.length;
  const lastX = params[n - 2]!;
  const lastY = params[n - 1]!;
  const prevX = params[n - 4]!;
  const dirX = lastX >= prevX ? 1 : -1;
  const lines = label.split(/\r?\n/);

  let scale = cameraScale && Number.isFinite(cameraScale) && cameraScale > 1e-9 ? cameraScale : 0;
  let fontPx = item.style.fontSizePx || 14;
  if (scale > 0) {
    if (
      typeof item.style.worldTextHeight === 'number' &&
      Number.isFinite(item.style.worldTextHeight) &&
      item.style.worldTextHeight > 0
    ) {
      fontPx = Math.max(10, Math.min(48, Math.round(item.style.worldTextHeight * scale)));
    }
  } else {
    const worldH =
      typeof item.style.worldTextHeight === 'number' &&
      Number.isFinite(item.style.worldTextHeight) &&
      item.style.worldTextHeight > 0
        ? item.style.worldTextHeight
        : Math.max(1e-4, tolWorld * 1.6);
    scale = fontPx / Math.max(1e-6, worldH);
  }

  let maxW = 0;
  for (const line of lines) {
    let est = 0;
    for (const ch of line) {
      est += ch.charCodeAt(0) > 0x7f ? fontPx * 1.02 : fontPx * 0.62;
    }
    if (est > maxW) maxW = est;
  }
  const lineHeightPx = Math.max(14, Math.round(fontPx * 1.32));
  const widthPx = Math.max(fontPx * 2, Math.ceil(maxW)) + 16;
  const heightPx = Math.max(lineHeightPx, lines.length * lineHeightPx) + 10;
  const gapWcs = 4 / scale;
  const boxW = widthPx / scale;
  const boxH = heightPx / scale;

  // Transform cursor offset relative to landing point into camera-rotated view axes
  // matching CadCamera.worldToScreen: vx = dx*cos - dy*sin, vy = dx*sin + dy*cos.
  const dx = worldX - lastX;
  const dy = worldY - lastY;
  let vx = dx;
  let vy = dy;
  if (Number.isFinite(cameraRotationRad) && Math.abs(cameraRotationRad) >= 1e-12) {
    const c = Math.cos(cameraRotationRad);
    const s = Math.sin(cameraRotationRad);
    vx = dx * c - dy * s;
    vy = dx * s + dy * c;
  }
  const minVx = dirX >= 0 ? gapWcs : -(gapWcs + boxW);
  const maxVx = dirX >= 0 ? gapWcs + boxW : -gapWcs;
  return (
    vx >= minVx - tolWorld &&
    vx <= maxVx + tolWorld &&
    vy >= -boxH * 0.5 - tolWorld &&
    vy <= boxH * 0.5 + tolWorld
  );
}

function computeBboxFromBuffers(
  lines: Float64Array,
  fills: Float64Array,
  grips: readonly MarkupGripHandle[],
  kind?: MarkupKind,
  params?: readonly number[],
): [number, number, number, number] {
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;

  const includePt = (x: number, y: number): void => {
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  };

  for (let i = 0; i + 1 < lines.length; i += 2) {
    includePt(lines[i]!, lines[i + 1]!);
  }
  for (let i = 0; i + 1 < fills.length; i += 2) {
    includePt(fills[i]!, fills[i + 1]!);
  }
  for (const g of grips) {
    includePt(g.x, g.y);
  }
  if (kind === 'rev-cloud-leader' && params && isReviewLeaderV2Params(params)) {
    includePt(params[4]!, params[5]!);
    includePt(params[6]!, params[7]!);
  } else if (kind === 'text' && params && params.length >= 4) {
    includePt(params[0]!, params[1]!);
    includePt(params[2]!, params[3]!);
  }
  if (!Number.isFinite(minX)) {
    return [0, 0, 0, 0];
  }
  return [minX, minY, maxX, maxY];
}

function cloneAnnotation(item: AnnotationItem): AnnotationItem {
  const cloned: AnnotationItem = {
    ...item,
    anchor: {
      ...item.anchor,
      entityBboxWcs: item.anchor.entityBboxWcs
        ? ([...item.anchor.entityBboxWcs] as [number, number, number, number])
        : null,
      anchorWcs: [item.anchor.anchorWcs[0], item.anchor.anchorWcs[1]],
    },
    geometry: {
      params: [...item.geometry.params],
    },
    style: { ...item.style },
  };
  if (item.attachments) {
    cloned.attachments = item.attachments.map((a) => ({ ...a }));
  }
  if (item.replies) {
    cloned.replies = item.replies.map((r) => ({ ...r }));
  }
  if (item.drift !== undefined) {
    cloned.drift = item.drift
      ? {
          ...item.drift,
          suggestedDeltaWcs: item.drift.suggestedDeltaWcs
            ? ([item.drift.suggestedDeltaWcs[0], item.drift.suggestedDeltaWcs[1]] as [
                number,
                number,
              ])
            : null,
          currentBboxWcs: item.drift.currentBboxWcs
            ? ([...item.drift.currentBboxWcs] as [number, number, number, number])
            : null,
        }
      : null;
  }
  return cloned;
}
