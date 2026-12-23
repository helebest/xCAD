import { beforeAll, describe, expect, it } from 'vitest';
import { ensureCoreInitialized } from 'xcad-wasm-worker';
import {
  BookmarkManager,
  MarkupSessionManager,
  buildMarkupParams,
  computeDynamicCloudChordLen,
  computeDynamicWorldTextHeight,
  createLocalAnnotation,
  deriveDefaultAnchorWcs,
  isReviewLeaderV2Params,
} from './manager.js';
import {
  MARKUP_KINDS,
  MARKUP_REVIEW_REGION_SHAPES,
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  STAMP_PRESETS,
  type AnnotationItem,
} from './types.js';

describe('MarkupSessionManager & BookmarkManager (real WASM)', () => {
  beforeAll(async () => {
    await ensureCoreInitialized();
  });

  it('tessellates, hit-tests, and builds valid params for all 17 MarkupKinds via WasmMarkupEngine', () => {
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
      expect(mgr.list('Model').length).toBe(17);

      // Verify photo-pin grip drag moves anchor while preserving pin_radius
      const pinItem = mgr.get('ann-photo-pin')!;
      expect(pinItem.geometry.params.length).toBe(3);
      const origRadius = pinItem.geometry.params[2]!;
      mgr.select('ann-photo-pin');
      expect(mgr.beginGripDrag('ann-photo-pin', 0)).toBe(true);
      const dragged = mgr.updateGripDrag(512000.25, 3450000.75);
      expect(dragged).toEqual([512000.25, 3450000.75, origRadius]);
      mgr.cancelGripDrag();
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

  it('isolates undo/redo per scene scope, guards remote geometry edits, caches tessellation, clips viewport hit-tests, and derives non-scalar default anchorWcs', async () => {
    const mgr = new MarkupSessionManager();
    await mgr.ensureReady();
    try {
      // 1. Default anchorWcs skips leading scalar prefixes (chord_len / arrow_size / shoulder_len)
      const leader = createLocalAnnotation({
        annotationId: 'ann-leader-1',
        docId: 'doc-a',
        layoutName: 'Model',
        kind: 'leader-arrow',
        params: [2, 5, 110, 220, 150, 260],
      });
      expect(leader.anchor.anchorWcs).toEqual([110, 220]);

      const cloudLeader = createLocalAnnotation({
        annotationId: 'ann-cl-1',
        docId: 'doc-a',
        layoutName: 'Model',
        kind: 'rev-cloud-leader',
        params: [4, 2, 5, 30, 40, 80, 90, 120, 140],
      });
      expect(cloudLeader.anchor.anchorWcs).toEqual([30, 40]);

      // 2. Scene-scoped undo/redo: drawing A history does not leak into drawing B
      mgr.setActiveSceneScope('doc-a:Model');
      mgr.upsert(leader, true);
      expect(mgr.canUndo()).toBe(true);

      mgr.setActiveSceneScope('doc-b:Model');
      mgr.replaceAll([]);
      expect(mgr.canUndo()).toBe(false);
      expect(mgr.undo()).toBeNull();

      // 3. Rebind does not resurrect a locally deleted temp item
      mgr.setActiveSceneScope('doc-a:Model');
      mgr.remove('ann-leader-1', true);
      expect(mgr.rebindAnnotationId('ann-leader-1', { ...leader, annotationId: 'srv-1' })).toBe(false);
      expect(mgr.get('srv-1')).toBeUndefined();

      // 4. Undo preserves style/contentText AND refuses to clobber concurrent remote geometry edits
      const txt = createLocalAnnotation({
        annotationId: 'ann-txt-1',
        docId: 'doc-a',
        layoutName: 'Model',
        kind: 'text',
        params: [0, 0, 20, 10, 1],
        contentText: '初稿',
        style: { color: 'red', bordered: true },
      });
      mgr.upsert(txt, false);
      mgr.upsert(
        { ...txt, contentText: '修改后', style: { ...txt.style, color: 'emerald' }, geometry: { params: [5, 5, 25, 15, 1] } },
        true,
      );
      const t1 = mgr.tessellate(mgr.get('ann-txt-1')!);
      const t2 = mgr.tessellate(mgr.get('ann-txt-1')!);
      expect(t1).toBe(t2); // Cached reference!

      // Undo restores both params, style, and contentText
      const undone = mgr.undo();
      expect(undone?.kind).toBe('update');
      if (undone?.kind === 'update') {
        expect(undone.contentText).toBe('初稿');
        expect(undone.style?.color).toBe('red');
      }

      // Remote collaborator changes geometry before redo -> redo refuses to clobber remote geometry
      const cur = mgr.get('ann-txt-1')!;
      mgr.upsert({ ...cur, itemRev: 9, geometry: { params: [99, 99, 120, 110, 1] } }, false);
      expect(mgr.redo()).toBeNull();
      expect(mgr.get('ann-txt-1')!.geometry.params).toEqual([99, 99, 120, 110, 1]);

      // 5. Viewport clip predicate rejects picks outside paper-space viewport clip
      const vpLine = createLocalAnnotation({
        annotationId: 'ann-vp-1',
        docId: 'doc-a',
        layoutName: 'Sheet1',
        kind: 'line',
        params: [0, 0, 50, 0],
        anchor: {
          mode: 'entity',
          entityHandleHex: '00000000000000aa',
          viewportId: 2,
          entityGeomHash32: 1,
          entityBboxWcs: [0, 0, 50, 0],
          anchorWcs: [0, 0],
        },
      });
      mgr.upsert(vpLine, false);
      expect(
        mgr.hitTest(25, 0, 1, 'Sheet1', { isPointInViewport: (_vpId, wx) => wx <= 20 }),
      ).toBeNull();
      expect(
        mgr.hitTest(15, 0, 1, 'Sheet1', { isPointInViewport: (_vpId, wx) => wx <= 20 })?.annotationId,
      ).toBe('ann-vp-1');
      // 6. Create -> Undo -> Redo mints a fresh local ID so an in-flight POST #1 rebind never collides
      mgr.setActiveSceneScope('doc-c:Model');
      const tmp = createLocalAnnotation({
        annotationId: 'local-ann-99',
        docId: 'doc-c',
        layoutName: 'Model',
        kind: 'line',
        params: [0, 0, 10, 0],
      });
      mgr.upsert(tmp, true);
      const delOp = mgr.undo();
      expect(delOp).toMatchObject({ kind: 'delete', annotationId: 'local-ann-99' });
      const recreateOp = mgr.redo();
      expect(recreateOp?.kind).toBe('create');
      const freshId = recreateOp?.kind === 'create' ? recreateOp.item.annotationId : '';
      expect(freshId).toMatch(/^local-ann-r-/);
      expect(freshId).not.toBe('local-ann-99');
      // Late POST #1 resolving for 'local-ann-99' MUST NOT rebind or resurrect the old ID!
      expect(mgr.rebindAnnotationId('local-ann-99', { ...tmp, annotationId: 'server-1' })).toBe(
        false,
      );
      expect(mgr.get(freshId)).toBeDefined();
      expect(mgr.get('server-1')).toBeUndefined();

      // 7. Geometry-only update records ONLY params so concurrent remote text edit is preserved on undo
      const geomOnly = {
        ...createLocalAnnotation({
          annotationId: 'ann-geom-only',
          docId: 'doc-c',
          layoutName: 'Model',
          kind: 'text',
          params: [0, 0, 20, 10, 1],
          contentText: 'v1',
          style: { color: 'red', bordered: true },
        }),
        drift: {
          state: 'moved' as const,
          targetRevId: 'rev-2',
          driftPending: false,
          suggestedDeltaWcs: [1, 2] as [number, number],
          currentBboxWcs: [0, 0, 20, 10] as [number, number, number, number],
        },
      };
      mgr.upsert(geomOnly, false);
      // Verify deep-cloning of drift tuples
      geomOnly.drift!.suggestedDeltaWcs[0] = 999;
      geomOnly.drift!.currentBboxWcs![0] = 999;
      expect(mgr.get('ann-geom-only')!.drift!.suggestedDeltaWcs).toEqual([1, 2]);
      expect(mgr.get('ann-geom-only')!.drift!.currentBboxWcs).toEqual([0, 0, 20, 10]);

      mgr.upsert(
        {
          ...mgr.get('ann-geom-only')!,
          geometry: { params: [5, 5, 25, 15, 1] },
        },
        true,
      );
      // Remote collaborator updates contentText concurrently
      mgr.upsert(
        { ...mgr.get('ann-geom-only')!, itemRev: 4, contentText: 'remote-v2' },
        false,
      );
      const geomUndo = mgr.undo();
      expect(geomUndo?.kind).toBe('update');
      if (geomUndo?.kind === 'update') {
        expect(geomUndo.params).toEqual([0, 0, 20, 10, 1]);
        expect(geomUndo.contentText).toBeUndefined();
        expect(geomUndo.style).toBeUndefined();
      }
      expect(mgr.get('ann-geom-only')!.contentText).toBe('remote-v2');

      // 8. clearDocScopes evicts all scopes for the closed doc without touching other docs
      mgr.clearDocScopes('doc-c');
      expect(mgr.canUndo()).toBe(false);
      expect(mgr.canRedo()).toBe(false);
    } finally {
      mgr.dispose();
    }
  });

  it('packs 9-param rect rev-cloud-leader (<=3 pts) and >=11-param freehand rev-cloud-leader (>=4 pts) with valid anchor', () => {
    const rectParams = buildMarkupParams(
      'rev-cloud-leader',
      [
        [10, 20],
        [60, 50],
        [90, 70],
      ],
      { worldUnitScale: 2 },
    );
    expect(rectParams.length).toBe(9);
    expect(rectParams.slice(3)).toEqual([10, 20, 60, 50, 90, 70]);
    expect(deriveDefaultAnchorWcs('rev-cloud-leader', rectParams)).toEqual([10, 20]);

    const freeParams = buildMarkupParams(
      'rev-cloud-leader',
      [
        [100, 200],
        [160, 200],
        [160, 250],
        [100, 250],
        [210, 270],
      ],
      { worldUnitScale: 2 },
    );
    expect(freeParams.length).toBe(13);
    expect(freeParams[3]).toBe(210);
    expect(freeParams[4]).toBe(270);
    expect(freeParams.slice(5)).toEqual([100, 200, 160, 200, 160, 250, 100, 250]);
    expect(deriveDefaultAnchorWcs('rev-cloud-leader', freeParams)).toEqual([100, 200]);
  });

  it('supports 8-color palette, 4 stroke widths, aligned 6 stamps, open clouds, v2 5-shape review regions & dynamic WCS scaling', () => {
    expect(MARKUP_SEMANTIC_COLORS).toEqual([
      'red',
      'amber',
      'yellow',
      'emerald',
      'cyan',
      'blue',
      'violet',
      'contrast',
    ]);
    expect(MARKUP_STROKE_WIDTHS).toEqual([1, 2, 3, 5]);
    expect(STAMP_PRESETS.map((s) => `${s.id}:${s.label}`)).toEqual([
      'urgent:已审',
      'approved:合格',
      'revise:修改',
      'void:作废',
      'countersign:会签',
      'custom:旗帜',
    ]);

    // Dynamic WCS scaling across mm-scale (scale=0.02) vs m-scale (scale=50) drawings
    expect(computeDynamicWorldTextHeight(0.02, 18)).toBeCloseTo(900, 6);
    expect(computeDynamicWorldTextHeight(50, 18)).toBeCloseTo(0.36, 6);
    expect(computeDynamicCloudChordLen(0.02, 28)).toBeCloseTo(1400, 6);
    expect(computeDynamicCloudChordLen(50, 32)).toBeCloseTo(0.64, 6);

    const mgr = new MarkupSessionManager();
    try {
      // Open freehand cloud encodes negative chordLen and tessellates cleanly via real WASM
      const openCloudParams = buildMarkupParams(
        'rev-cloud-poly',
        [
          [0, 0],
          [10, 10],
          [20, 0],
        ],
        { worldUnitScale: 1, chordLen: 4, closed: false },
      );
      expect(openCloudParams[0]).toBe(-4);
      const openTess = mgr.tessellateRaw('rev-cloud-poly', openCloudParams);
      expect(openTess).not.toBeNull();
      expect(openTess!.lines.length).toBeGreaterThan(8 * 4);

      // All 5 v2 review region shapes tessellate with single-segment nearest-boundary arrow leader
      for (const shape of MARKUP_REVIEW_REGION_SHAPES) {
        const pts: Array<[number, number]> =
          shape === 'freehand-cloud'
            ? [
                [0, 0],
                [10, 12],
                [20, 0],
              ]
            : [
                [0, 0],
                [20, 16],
              ];
        const params = buildMarkupParams('rev-cloud-leader', pts, {
          worldUnitScale: 1,
          chordLen: 4,
          regionShape: shape,
          borderStyle: shape === 'ellipse' ? 'bottom-border' : 'all-border',
          closed: shape === 'freehand-cloud' ? false : true,
          textBoxWcs: [30, 4, 46, 12],
        });
        expect(isReviewLeaderV2Params(params)).toBe(true);
        expect(deriveDefaultAnchorWcs('rev-cloud-leader', params)).toEqual(
          shape === 'ellipse' ? [10, 8] : [0, 0],
        );
        const tess = mgr.tessellateRaw('rev-cloud-leader', params);
        expect(tess).not.toBeNull();
        expect(tess!.fills.length).toBe(6);
        const lastIdx = tess!.lines.length - 4;
        expect(tess!.lines[lastIdx]).toBeCloseTo(30, 5);
        // P1-5: bboxWcs must include full v2 text box corners [30, 4, 46, 12]
        expect(tess!.bboxWcs[2]).toBeGreaterThanOrEqual(46 - 1e-6);
        expect(tess!.bboxWcs[3]).toBeGreaterThanOrEqual(12 - 1e-6);
      }

      // P1-5: leader-arrow text box interior hit-test selects body cleanly
      const leaderAnn = createLocalAnnotation({
        annotationId: 'ann-leader-box-hit',
        docId: 'doc-p15',
        layoutName: 'Model',
        kind: 'leader-arrow',
        params: [2, 6, 0, 0, 20, 10],
        contentText: '梁截面复核',
        style: { color: 'red', lineWidthPx: 2, fontSizePx: 14, worldTextHeight: 14, borderStyle: 'all-border' },
      });
      mgr.upsert(leaderAnn, false);
      // Click well inside the callout text box to the right of landing (20, 10) at scale = 1
      const boxHit = mgr.hitTest(55, 10, 2, 'Model', { cameraScale: 1 });
      expect(boxHit).not.toBeNull();
      expect(boxHit!.annotationId).toBe('ann-leader-box-hit');
      expect(boxHit!.hitType).toBe('body');
      expect(boxHit!.dist).toBe(0);

      // Rotated view (180 deg = Math.PI): screen-right callout box lies in negative WCS X from (20, 10)
      const rotatedHit = mgr.hitTest(-15, 10, 2, 'Model', {
        cameraScale: 1,
        cameraRotationRad: Math.PI,
      });
      expect(rotatedHit).not.toBeNull();
      expect(rotatedHit!.annotationId).toBe('ann-leader-box-hit');
      expect(rotatedHit!.hitType).toBe('body');
      expect(rotatedHit!.dist).toBe(0);
      // Unrotated positive-X side misses when view is rotated 180 deg
      expect(
        mgr.hitTest(55, 10, 2, 'Model', { cameraScale: 1, cameraRotationRad: Math.PI }),
      ).toBeNull();
    } finally {
      mgr.dispose();
    }
  });

  it('peekUndo and peekRedo report exact resulting server mutation and author without mutating stacks', () => {
    const mgr = new MarkupSessionManager();
    try {
      mgr.setActiveSceneScope('doc-peek:Model');
      expect(mgr.peekUndo()).toBeNull();
      expect(mgr.peekRedo()).toBeNull();

      const item = createLocalAnnotation({
        annotationId: 'ann-peek-1',
        docId: 'doc-peek',
        layoutName: 'Model',
        kind: 'line',
        params: [0, 0, 10, 0],
        authorSub: 'author-a',
      });
      // Creating an item means undo -> delete, redo -> create
      mgr.upsert(item, true);
      expect(mgr.peekUndo()).toEqual({ opKind: 'delete', authorSub: 'author-a' });
      expect(mgr.canUndo()).toBe(true);
      mgr.undo();
      expect(mgr.peekUndo()).toBeNull();
      expect(mgr.peekRedo()).toEqual({ opKind: 'create', authorSub: 'author-a' });
      const recreated = mgr.redo();
      expect(recreated?.kind).toBe('create');
      const liveId = recreated?.kind === 'create' ? recreated.item.annotationId : '';

      // Updating an item means both undo and redo -> update
      const liveItem = mgr.get(liveId)!;
      mgr.upsert({ ...liveItem, contentText: 'edited' }, true);
      expect(mgr.peekUndo()).toEqual({ opKind: 'update', authorSub: 'author-a' });
      mgr.undo();
      expect(mgr.peekRedo()).toEqual({ opKind: 'update', authorSub: 'author-a' });

      // Deleting an item means undo -> create, redo -> delete
      mgr.remove(liveId, true);
      expect(mgr.peekUndo()).toEqual({ opKind: 'create', authorSub: 'author-a' });
      mgr.undo();
      expect(mgr.peekRedo()).toEqual({ opKind: 'delete', authorSub: 'author-a' });

      // Remote deletion of a later updated target B must not block peeking/undoing earlier valid edit A
      mgr.setActiveSceneScope('doc-peek-prune:Model');
      const itemA = createLocalAnnotation({
        annotationId: 'ann-a',
        docId: 'doc-peek-prune',
        layoutName: 'Model',
        kind: 'line',
        params: [0, 0, 10, 0],
        authorSub: 'author-a',
      });
      const itemB = createLocalAnnotation({
        annotationId: 'ann-b',
        docId: 'doc-peek-prune',
        layoutName: 'Model',
        kind: 'line',
        params: [0, 5, 10, 5],
        authorSub: 'author-b',
      });
      mgr.upsert(itemA, false);
      mgr.upsert(itemB, false);
      mgr.upsert({ ...itemA, contentText: 'A-edited' }, true);
      mgr.upsert({ ...itemB, contentText: 'B-edited' }, true);
      // Collaborator deletes B remotely (recordHistory = false)
      mgr.remove('ann-b', false);
      expect(mgr.peekUndo()).toEqual({ opKind: 'update', authorSub: 'author-a' });
      const opA = mgr.undo();
      expect(opA).toMatchObject({ kind: 'update', annotationId: 'ann-a', contentText: '' });
    } finally {
      mgr.dispose();
    }
  });
});
