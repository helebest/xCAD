import { WasmMarkupEngine, xcad_markup_hit_test } from 'xcad-wasm-worker';
import { ZERO_HANDLE_HEX } from './ent0-table.js';
import {
  DEFAULT_MARKUP_STYLE,
  MARKUP_KIND_CODE,
  STAMP_PRESET_CODE,
  type AnnotationItem,
  type BookmarkItem,
  type MarkupAnchor,
  type MarkupGripHandle,
  type MarkupGripKind,
  type MarkupHitTestResult,
  type MarkupKind,
  type MarkupStyle,
  type MarkupTessellationResult,
  type ReviewerRole,
  type StampPresetId,
} from './types.js';

export interface BuildMarkupParamsOptions {
  /** Approximate world units per ~12px UI scale (used to lock chord length, arrow size, stamp radius). */
  worldUnitScale: number;
  bordered?: boolean;
  stampPreset?: StampPresetId;
  stampRotationRad?: number;
}

/**
 * Constructs canonical Layout World `params` matching `xcad_core::markup` for all 16 `MarkupKind`s.
 */
export function buildMarkupParams(
  kind: MarkupKind,
  points: ReadonlyArray<readonly [number, number]>,
  options: BuildMarkupParamsOptions,
): number[] {
  const s = Math.max(1e-4, Math.abs(options.worldUnitScale) || 1);
  const p0: readonly [number, number] = points[0] ?? [0, 0];
  const p1: readonly [number, number] = points[1] ?? [p0[0] + s * 6, p0[1] + s * 3];

  switch (kind) {
    case 'text': {
      const x1 = points.length >= 2 ? p1[0] : p0[0] + s * 8;
      const y1 = points.length >= 2 ? p1[1] : p0[1] + s * 3;
      return [p0[0], p0[1], x1, y1, options.bordered ? 1 : 0];
    }
    case 'leader-arrow': {
      const arrowSize = s * 1.1;
      const shoulderLen = s * 3.2;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [arrowSize, shoulderLen];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'leader-ortho': {
      const arrowSize = s * 1.1;
      const shoulderLen = s * 3.2;
      return [arrowSize, shoulderLen, p0[0], p0[1], p1[0], p1[1]];
    }
    case 'rev-cloud-rect': {
      const chordLen = s * 1.4;
      return [chordLen, p0[0], p0[1], p1[0], p1[1]];
    }
    case 'rev-cloud-poly': {
      const chordLen = s * 1.4;
      const pts =
        points.length >= 3
          ? points
          : [p0, [p1[0], p0[1]] as const, p1];
      const flat: number[] = [chordLen];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'rev-cloud-leader': {
      const chordLen = s * 1.4;
      const arrowSize = s * 1.1;
      const shoulderLen = s * 3.2;
      const land: readonly [number, number] =
        points[2] ?? [Math.max(p0[0], p1[0]) + s * 4, Math.max(p0[1], p1[1]) + s * 2.5];
      return [chordLen, arrowSize, shoulderLen, p0[0], p0[1], p1[0], p1[1], land[0], land[1]];
    }
    case 'line':
      return [p0[0], p0[1], p1[0], p1[1]];
    case 'arrow':
      return [s * 1.1, p0[0], p0[1], p1[0], p1[1]];
    case 'polyline': {
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'rect':
      return [p0[0], p0[1], p1[0], p1[1]];
    case 'circle': {
      const r = Math.max(s * 0.5, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]));
      return [p0[0], p0[1], r];
    }
    case 'ellipse': {
      const rx = Math.max(s * 0.5, Math.abs(p1[0] - p0[0]));
      const ry = Math.max(s * 0.5, Math.abs(p1[1] - p0[1]));
      return [p0[0], p0[1], rx, ry];
    }
    case 'polygon': {
      const pts =
        points.length >= 3
          ? points
          : [p0, [p1[0], p0[1]] as const, p1];
      const flat: number[] = [];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'highlighter': {
      const width = s * 1.6;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [width];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'freehand': {
      const rdpEps = s * 0.12;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [rdpEps];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'stamp': {
      const radius =
        points.length >= 2
          ? Math.max(s * 2.5, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]))
          : s * 4.5;
      const presetCode = STAMP_PRESET_CODE[options.stampPreset ?? 'approved'];
      return [p0[0], p0[1], radius, options.stampRotationRad ?? 0, presetCode];
    }
  }
}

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
  authorSub?: string;
  authorName?: string;
  authorRole?: ReviewerRole;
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
    anchorWcs: [input.params[0] ?? 0, input.params[1] ?? 0],
  };
  return {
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
    authorName: input.authorName ?? '审图员',
    authorRole: input.authorRole ?? 'reviewer',
    snapshotHashHex: null,
    itemRev: 1,
    createdAtMs: now,
    updatedAtMs: now,
  };
}

export interface GripDragSession {
  annotationId: string;
  gripId: number;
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
      params: number[];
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

interface HistoryRecord {
  kind: 'create' | 'update' | 'delete';
  annotationId: string;
  beforeItem?: AnnotationItem;
  afterItem?: AnnotationItem;
  beforeParams?: number[];
  afterParams?: number[];
}

const MAX_UNDO_DEPTH = 64;

/**
 * Stateful SDK markup manager backed by `xcad-core` WASM (`WasmMarkupEngine` + `xcad_markup_hit_test`),
 * driving 60fps tessellation, blue Grip handle drag previews, hit-testing, and live-`itemRev` undo/redo.
 */
export class MarkupSessionManager {
  private engine: WasmMarkupEngine | null = null;
  private readonly items = new Map<string, AnnotationItem>();
  private selectedId: string | null = null;
  private visible = true;
  private dragSession: GripDragSession | null = null;
  private undoStack: HistoryRecord[] = [];
  private redoStack: HistoryRecord[] = [];
  private disposed = false;

  private ensureEngine(): WasmMarkupEngine {
    if (this.disposed) {
      throw new Error('MarkupSessionManager has been disposed');
    }
    if (!this.engine) {
      this.engine = new WasmMarkupEngine();
    }
    return this.engine;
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

  replaceAll(items: readonly AnnotationItem[]): void {
    this.items.clear();
    for (const item of items) {
      this.items.set(item.annotationId, cloneAnnotation(item));
    }
    if (this.selectedId && !this.items.has(this.selectedId)) {
      this.selectedId = null;
    }
    this.dragSession = null;
  }

  upsert(item: AnnotationItem, recordUndo = false): void {
    const cloned = cloneAnnotation(item);
    const existing = this.items.get(item.annotationId);
    this.items.set(item.annotationId, cloned);
    if (recordUndo) {
      if (!existing) {
        this.pushHistory({
          kind: 'create',
          annotationId: cloned.annotationId,
          afterItem: cloneAnnotation(cloned),
        });
      } else {
        this.pushHistory({
          kind: 'update',
          annotationId: cloned.annotationId,
          beforeParams: [...existing.geometry.params],
          afterParams: [...cloned.geometry.params],
        });
      }
    }
  }

  remove(annotationId: string, recordUndo = false): AnnotationItem | null {
    const existing = this.items.get(annotationId);
    if (!existing) return null;
    this.items.delete(annotationId);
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
   */
  rebindAnnotationId(localId: string, saved: AnnotationItem): void {
    const existing = this.items.get(localId);
    const merged = cloneAnnotation(saved);
    // Preserve any local geometry/text edit that occurred while POST was in flight.
    if (existing && existing.updatedAtMs > merged.updatedAtMs) {
      merged.geometry = { params: [...existing.geometry.params] };
      merged.contentText = existing.contentText;
    }
    this.items.delete(localId);
    this.items.set(merged.annotationId, merged);
    if (this.selectedId === localId) {
      this.selectedId = merged.annotationId;
    }
    if (this.dragSession?.annotationId === localId) {
      this.dragSession.annotationId = merged.annotationId;
    }
    const patchHistory = (stack: HistoryRecord[]) => {
      for (const rec of stack) {
        if (rec.annotationId === localId) {
          rec.annotationId = merged.annotationId;
        }
        if (rec.afterItem?.annotationId === localId) {
          rec.afterItem = { ...rec.afterItem, annotationId: merged.annotationId, itemRev: merged.itemRev };
        }
        if (rec.beforeItem?.annotationId === localId) {
          rec.beforeItem = { ...rec.beforeItem, annotationId: merged.annotationId, itemRev: merged.itemRev };
        }
      }
    };
    patchHistory(this.undoStack);
    patchHistory(this.redoStack);
  }

  clearLayout(layoutName: string): string[] {
    const removedIds: string[] = [];
    for (const [id, item] of this.items.entries()) {
      if (item.layoutName === layoutName) {
        this.items.delete(id);
        removedIds.push(id);
      }
    }
    if (this.selectedId && !this.items.has(this.selectedId)) {
      this.selectedId = null;
    }
    if (this.dragSession && !this.items.has(this.dragSession.annotationId)) {
      this.dragSession = null;
    }
    // Clear history for bulk clear so stale single-item undos don't target soft-deleted rows.
    this.undoStack = [];
    this.redoStack = [];
    return removedIds;
  }

  /** Tessellates an annotation (applying active grip drag preview if dragging this item). */
  tessellate(item: AnnotationItem): MarkupTessellationResult | null {
    const params =
      this.dragSession && this.dragSession.annotationId === item.annotationId
        ? this.dragSession.previewParams
        : item.geometry.params;
    return this.tessellateRaw(item.kind, params);
  }

  /** Directly tessellates a `(kind, params)` draft (e.g. live rubber-band creation preview). */
  tessellateRaw(kind: MarkupKind, params: readonly number[]): MarkupTessellationResult | null {
    const eng = this.ensureEngine();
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
    const bboxWcs = computeBboxFromBuffers(lines, fills, grips);
    return { lines, fills, grips, bboxWcs };
  }

  /**
   * Hit-tests all visible annotations in `layoutName`.
   * Checks the currently selected annotation's Grips first so blue handles always win.
   */
  hitTest(
    worldX: number,
    worldY: number,
    tolWorld: number,
    layoutName?: string,
  ): MarkupHitTestResult | null {
    if (!this.visible) return null;
    // 1. Priority: grips of the currently selected annotation
    if (this.selectedId) {
      const sel = this.items.get(this.selectedId);
      if (sel && (layoutName === undefined || sel.layoutName === layoutName)) {
        const res = xcad_markup_hit_test(
          MARKUP_KIND_CODE[sel.kind],
          new Float64Array(sel.geometry.params),
          worldX,
          worldY,
          tolWorld,
        );
        if (res.length >= 3 && res[0] === 1) {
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
      const res = xcad_markup_hit_test(
        MARKUP_KIND_CODE[item.kind],
        new Float64Array(item.geometry.params),
        worldX,
        worldY,
        tolWorld,
      );
      if (res.length < 3) continue;
      const hitType = res[0] === 1 ? 'grip' : 'body';
      const gripId = hitType === 'grip' ? Math.round(res[1]!) : -1;
      const dist = res[2]!;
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
      originalParams: [...item.geometry.params],
      previewParams: [...item.geometry.params],
    };
    return true;
  }

  updateGripDrag(targetWorldX: number, targetWorldY: number): number[] | null {
    if (!this.dragSession) return null;
    const item = this.items.get(this.dragSession.annotationId);
    if (!item) return null;
    const eng = this.ensureEngine();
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

    const changed =
      session.originalParams.length !== session.previewParams.length ||
      session.originalParams.some((v, idx) => Math.abs(v - (session.previewParams[idx] ?? 0)) > 1e-9);
    if (!changed) return null;

    const baseRev = item.itemRev;
    item.geometry = { params: [...session.previewParams] };
    item.updatedAtMs = Date.now();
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
    return this.undoStack.length > 0;
  }

  canRedo(): boolean {
    return this.redoStack.length > 0;
  }

  /**
   * Pops the latest undo record, mutates local state, and returns an `UndoRedoOperation`
   * carrying the LIVE `annotation.itemRev` so concurrent updates never cause stale `baseRev` 409s.
   */
  undo(): UndoRedoOperation | null {
    const rec = this.undoStack.pop();
    if (!rec) return null;
    this.redoStack.push(rec);

    if (rec.kind === 'update' && rec.beforeParams) {
      const current = this.items.get(rec.annotationId);
      if (!current) return null;
      const liveBaseRev = current.itemRev;
      current.geometry = { params: [...rec.beforeParams] };
      current.updatedAtMs = Date.now();
      return {
        kind: 'update',
        annotationId: rec.annotationId,
        baseRev: liveBaseRev,
        params: [...rec.beforeParams],
      };
    }
    if (rec.kind === 'create' && rec.afterItem) {
      const removed = this.items.get(rec.annotationId) ?? rec.afterItem;
      this.items.delete(rec.annotationId);
      if (this.selectedId === rec.annotationId) this.selectedId = null;
      return { kind: 'delete', annotationId: rec.annotationId, item: cloneAnnotation(removed) };
    }
    if (rec.kind === 'delete' && rec.beforeItem) {
      const restored = cloneAnnotation(rec.beforeItem);
      this.items.set(restored.annotationId, restored);
      return { kind: 'create', item: cloneAnnotation(restored) };
    }
    return null;
  }

  redo(): UndoRedoOperation | null {
    const rec = this.redoStack.pop();
    if (!rec) return null;
    this.undoStack.push(rec);

    if (rec.kind === 'update' && rec.afterParams) {
      const current = this.items.get(rec.annotationId);
      if (!current) return null;
      const liveBaseRev = current.itemRev;
      current.geometry = { params: [...rec.afterParams] };
      current.updatedAtMs = Date.now();
      return {
        kind: 'update',
        annotationId: rec.annotationId,
        baseRev: liveBaseRev,
        params: [...rec.afterParams],
      };
    }
    if (rec.kind === 'create' && rec.afterItem) {
      const restored = cloneAnnotation(rec.afterItem);
      this.items.set(restored.annotationId, restored);
      return { kind: 'create', item: cloneAnnotation(restored) };
    }
    if (rec.kind === 'delete' && rec.beforeItem) {
      const removed = this.items.get(rec.annotationId) ?? rec.beforeItem;
      this.items.delete(rec.annotationId);
      if (this.selectedId === rec.annotationId) this.selectedId = null;
      return { kind: 'delete', annotationId: rec.annotationId, item: cloneAnnotation(removed) };
    }
    return null;
  }

  private pushHistory(rec: HistoryRecord): void {
    this.undoStack.push(rec);
    if (this.undoStack.length > MAX_UNDO_DEPTH) {
      this.undoStack.shift();
    }
    this.redoStack = [];
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.engine) {
      this.engine.free();
      this.engine = null;
    }
    this.items.clear();
    this.dragSession = null;
    this.undoStack = [];
    this.redoStack = [];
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

  remove(bookmarkId: string): boolean {
    return this.bookmarks.delete(bookmarkId);
  }

  clear(): void {
    this.bookmarks.clear();
  }
}

function computeBboxFromBuffers(
  lines: Float64Array,
  fills: Float64Array,
  grips: readonly MarkupGripHandle[],
): [number, number, number, number] {
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;

  for (let i = 0; i + 1 < lines.length; i += 2) {
    const x = lines[i]!;
    const y = lines[i + 1]!;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  for (let i = 0; i + 1 < fills.length; i += 2) {
    const x = fills[i]!;
    const y = fills[i + 1]!;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  for (const g of grips) {
    if (g.x < minX) minX = g.x;
    if (g.x > maxX) maxX = g.x;
    if (g.y < minY) minY = g.y;
    if (g.y > maxY) maxY = g.y;
  }
  if (!Number.isFinite(minX)) {
    return [0, 0, 0, 0];
  }
  return [minX, minY, maxX, maxY];
}

function cloneAnnotation(item: AnnotationItem): AnnotationItem {
  return {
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
}
