import { beforeAll, describe, expect, it } from 'vitest';
import { ensureCoreInitialized } from 'xcad-wasm-worker';
import {
  BookmarkManager,
  MarkupSessionManager,
  buildMarkupParams,
  createLocalAnnotation,
} from './manager.js';
import { MARKUP_KINDS, type AnnotationItem } from './types.js';

describe('MarkupSessionManager & BookmarkManager (real WASM)', () => {
  beforeAll(async () => {
    await ensureCoreInitialized();
  });

  it('tessellates, hit-tests, and builds valid params for all 16 MarkupKinds via WasmMarkupEngine', () => {
    const mgr = new MarkupSessionManager();
    try {
      for (const kind of MARKUP_KINDS) {
        const pts: Array<[number, number]> =
          kind === 'rev-cloud-poly' || kind === 'polygon' || kind === 'polyline' || kind === 'freehand' || kind === 'highlighter'
            ? [
                [0, 0],
                [20, 0],
                [10, 15],
              ]
            : kind === 'rev-cloud-leader'
              ? [
                  [0, 0],
                  [16, 12],
                  [28, 18],
                ]
              : [
                  [0, 0],
                  [20, 12],
                ];
        const params = buildMarkupParams(kind, pts, {
          worldUnitScale: 1,
          bordered: kind === 'text',
          stampPreset: 'approved',
        });
        const item = createLocalAnnotation({
          annotationId: `ann-${kind}`,
          docId: 'doc-1',
          layoutName: 'Model',
          kind,
          params,
          contentText: kind === 'text' ? 'Check clearance' : '',
        });
        mgr.upsert(item);
        const tess = mgr.tessellate(item);
        expect(tess).not.toBeNull();
        expect(tess!.grips.length).toBeGreaterThan(0);

        // Hit-testing first grip returns exact grip hit
        const g0 = tess!.grips[0]!;
        const hit = mgr.hitTest(g0.x, g0.y, 0.5, 'Model');
        expect(hit).not.toBeNull();
        expect(hit!.hitType).toBe('grip');
        expect(hit!.gripId).toBe(g0.id);
      }
      expect(mgr.list('Model').length).toBe(16);
    } finally {
      mgr.dispose();
    }
  });

  it('runs blue Grips drag state machine and uses live itemRev on undo/redo to avoid stale baseRev conflicts', () => {
    const mgr = new MarkupSessionManager();
    try {
      const rect = createLocalAnnotation({
        annotationId: 'ann-rect-1',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'rect',
        params: [0, 0, 10, 8],
      });
      mgr.upsert(rect);
      mgr.select('ann-rect-1');

      // Begin dragging right-edge grip (id=5) to x=25
      expect(mgr.beginGripDrag('ann-rect-1', 5)).toBe(true);
      const preview = mgr.updateGripDrag(25, 4);
      expect(preview).toEqual([0, 0, 25, 8]);
      const commit = mgr.commitGripDrag();
      expect(commit).not.toBeNull();
      expect(commit!.nextParams).toEqual([0, 0, 25, 8]);
      expect(commit!.baseRev).toBe(1);

      // Simulate server incrementing itemRev to 4 (e.g., concurrent status/snapshot update)
      const current = mgr.get('ann-rect-1')!;
      mgr.upsert({ ...current, itemRev: 4 } as AnnotationItem);

      // Undo must dynamically read live itemRev === 4, NOT stale rev 1!
      const undoAction = mgr.undo();
      expect(undoAction).not.toBeNull();
      expect(undoAction!.kind).toBe('update');
      if (undoAction!.kind === 'update') {
        expect(undoAction!.baseRev).toBe(4);
        expect(undoAction!.params).toEqual([0, 0, 10, 8]);
      }

      // Simulate server incrementing itemRev to 5 after undo commit
      mgr.upsert({ ...mgr.get('ann-rect-1')!, itemRev: 5 });

      const redoAction = mgr.redo();
      expect(redoAction).not.toBeNull();
      expect(redoAction!.kind).toBe('update');
      if (redoAction!.kind === 'update') {
        expect(redoAction!.baseRev).toBe(5);
        expect(redoAction!.params).toEqual([0, 0, 25, 8]);
      }
    } finally {
      mgr.dispose();
    }
  });

  it('manages viewport bookmarks CRUD and filtering by layout', () => {
    const bm = new BookmarkManager();
    const b1 = bm.add({
      bookmarkId: 'bm-1',
      docId: 'doc-1',
      layoutName: 'Model',
      title: '楼梯间节点',
      bboxWcs: [10, 20, 110, 95],
      authorName: '审图员',
      createdAtMs: 1000,
    });
    expect(bm.list('Model')).toEqual([b1]);
    expect(bm.rename('bm-1', '楼梯间详图 A')).toBe(true);
    expect(bm.get('bm-1')?.title).toBe('楼梯间详图 A');
    expect(bm.remove('bm-1')).toBe(true);
    expect(bm.list('Model')).toEqual([]);
  });
});
