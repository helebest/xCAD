import {
  CadCamera,
  MeasurementSessionStore,
  XCadClient,
  type EvaluatedMeasurement,
  type MeasureSpaceDescriptor,
} from '@xcad/sdk';
import { mount } from '@vue/test-utils';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import MeasureCalibrationDialog from './components/MeasureCalibrationDialog.vue';
import MeasureCanvasOverlay from './components/MeasureCanvasOverlay.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import MeasureSelectionCapsule from './components/MeasureSelectionCapsule.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';
import {
  computeMeasurementAnchorRte,
  computeMeasurementFocusRteBbox,
  drawMeasurementOverlay,
  formatMeasureSpaceBadge,
} from './measure-overlay';

beforeAll(async () => {
  const client = new XCadClient({ baseUrl: '' });
  await client.getCoreHandshake();
  client.dispose();
});

const MODEL_SPACE: MeasureSpaceDescriptor = {
  kind: 'model',
  spaceCode: -1,
  viewportId: null,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};

const VP_1_100_TILTED: MeasureSpaceDescriptor = {
  kind: 'viewport',
  spaceCode: 2,
  viewportId: 2,
  viewportScale: 0.01,
  linearScale: 100,
  isTilted3dProjection: true,
};

function makeMockCanvas(width = 800, height = 600) {
  const calls: Array<{ method: string; args: unknown[] }> = [];
  const ctx = {
    strokeStyle: '',
    fillStyle: '',
    lineWidth: 1,
    lineJoin: 'miter',
    lineCap: 'butt',
    globalAlpha: 1,
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
    save: vi.fn(() => calls.push({ method: 'save', args: [] })),
    restore: vi.fn(() => calls.push({ method: 'restore', args: [] })),
    setTransform: vi.fn((...args: unknown[]) => calls.push({ method: 'setTransform', args })),
    scale: vi.fn((...args: unknown[]) => calls.push({ method: 'scale', args })),
    clearRect: vi.fn((...args: unknown[]) => calls.push({ method: 'clearRect', args })),
    beginPath: vi.fn(() => calls.push({ method: 'beginPath', args: [] })),
    closePath: vi.fn(() => calls.push({ method: 'closePath', args: [] })),
    moveTo: vi.fn((...args: unknown[]) => calls.push({ method: 'moveTo', args })),
    lineTo: vi.fn((...args: unknown[]) => calls.push({ method: 'lineTo', args })),
    arc: vi.fn((...args: unknown[]) => calls.push({ method: 'arc', args })),
    rect: vi.fn((...args: unknown[]) => calls.push({ method: 'rect', args })),
    stroke: vi.fn(() => calls.push({ method: 'stroke', args: [] })),
    fill: vi.fn((...args: unknown[]) => calls.push({ method: 'fill', args })),
    clip: vi.fn((...args: unknown[]) => calls.push({ method: 'clip', args })),
    setLineDash: vi.fn((...args: unknown[]) => calls.push({ method: 'setLineDash', args })),
  };
  const canvas = {
    width,
    height,
    getContext: vi.fn(() => ctx),
  } as unknown as HTMLCanvasElement;
  return { canvas, ctx, calls };
}

function makeSampleEvaluations(): EvaluatedMeasurement[] {
  const store = new MeasurementSessionStore();
  const sKey = 'doc-1:lay-model';
  const meta = { insUnits: 4, measurement: 1 };

  store.addItem(sKey, {
    kind: 'length',
    space: MODEL_SPACE,
    spaceKey: 'model',
    rawLength: 100,
    rawDx: 100,
    rawDy: 0,
    angleDeg: 0,
    p0Rte: [0, 0],
    p1Rte: [100, 0],
    p0True: [0, 0],
    p1True: [100, 0],
  });

  store.addItem(sKey, {
    kind: 'area',
    mode: 'ring',
    space: VP_1_100_TILTED,
    spaceKey: 'vp:2',
    rawArea: 4500,
    rawPerimeter: 300,
    isSelfIntersecting: true,
    pointsRte: [],
    ringLoopsRte: [
      [
        [0, 0],
        [100, 0],
        [100, 50],
        [0, 50],
      ],
      [
        [20, 10],
        [30, 10],
        [30, 20],
        [20, 20],
      ],
    ],
    centroidRte: [50, 25],
    bboxRte: [0, 0, 100, 50],
  });

  store.addItem(sKey, {
    kind: 'angle',
    mode: 'two-line',
    space: MODEL_SPACE,
    spaceKey: 'model',
    angleDeg: 0,
    supplementaryDeg: 180,
    isParallel: true,
    vertexRte: [10, 10],
    vertexTrue: [10, 10],
    ray1AngleRad: 0,
    ray2AngleRad: 0,
    pointsRte: [
      [0, 0],
      [50, 0],
      [0, 10],
      [50, 10],
    ],
  });

  return store.evaluateSession(sKey, meta);
}

describe('M3c MeasureOverlay & MeasureCanvasOverlay (TDD Cycle 1)', () => {
  it('formats space badges, computes RTE anchors/bboxes, and renders evenodd ring areas on 2D canvas', () => {
    expect(formatMeasureSpaceBadge(MODEL_SPACE)).toBe('模型空间');
    expect(
      formatMeasureSpaceBadge({
        kind: 'paper',
        spaceCode: 0,
        viewportId: 0,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      }),
    ).toBe('图纸空间 1:1');
    expect(formatMeasureSpaceBadge(VP_1_100_TILTED)).toBe('视口 #2 (1:100)');

    const items = makeSampleEvaluations();
    expect(computeMeasurementAnchorRte(items[0]!.record)).toEqual([50, 0]);
    expect(computeMeasurementAnchorRte(items[1]!.record)).toEqual([50, 25]);
    expect(computeMeasurementFocusRteBbox(items[0]!.record)).toEqual([0, 0, 100, 0]);
    expect(computeMeasurementFocusRteBbox(items[1]!.record)).toEqual([0, 0, 100, 50]);

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 50]);

    const { canvas, calls } = makeMockCanvas(800, 600);
    const drawn = drawMeasurementOverlay(canvas, cam, items, items[0]!.record.id, {
      tool: 'length',
      areaMode: 'ring',
      angleMode: 'two-line',
      pointsRte: [[0, 0]],
      firstLineRte: null,
      cursorRte: [40, 20],
      livePreviewText: '44.72 mm',
      twoPointCalActive: false,
      twoPointCalPointsRte: [],
    });

    expect(drawn).toBe(3);
    // Ring area with holes must fill using evenodd rule
    expect(calls.some((c) => c.method === 'fill' && c.args[0] === 'evenodd')).toBe(true);
    // Dashed rubber-band preview must set line dash
    expect(calls.some((c) => c.method === 'setLineDash' && Array.isArray(c.args[0]) && c.args[0].length > 0)).toBe(true);
  });

  it('renders draggable callout pills with 3D tilted, self-intersecting, and parallel badges and emits offset updates', async () => {
    const items = makeSampleEvaluations();
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 50]);

    const wrapper = mount(MeasureCanvasOverlay, {
      props: {
        camera: cam,
        cameraVersion: 1,
        items,
        selectedId: items[0]!.record.id,
        draft: null,
      },
    });

    const firstId = items[0]!.record.id;
    const areaId = items[1]!.record.id;
    const angleId = items[2]!.record.id;

    expect(wrapper.get(`[data-testid="measure-callout-${firstId}"]`).text()).toContain('100.00 mm');
    const primaryReadout = wrapper
      .get(`[data-testid="measure-callout-${firstId}"]`)
      .get('[data-testid="measure-callout-primary"]');
    expect(primaryReadout.classes()).toContain('font-sans');
    expect(primaryReadout.classes()).toContain('tabular-nums');
    expect(primaryReadout.classes()).not.toContain('font-mono');
    expect(wrapper.get(`[data-testid="measure-callout-${firstId}"]`).find('.font-mono').exists()).toBe(false);
    expect(wrapper.get(`[data-testid="measure-callout-${areaId}"]`).text()).toContain(
      '三维斜视口（投影尺寸）',
    );
    expect(wrapper.get(`[data-testid="measure-callout-${areaId}"]`).text()).toContain('自交净面积');
    expect(wrapper.get(`[data-testid="measure-callout-${angleId}"]`).text()).toContain('0.00°（平行）');

    // Drag callout pill by (+32, -18) px
    const pill = wrapper.get(`[data-testid="measure-callout-${firstId}"]`);
    await pill.trigger('pointerdown', { button: 0, pointerId: 1, clientX: 200, clientY: 200 });
    window.dispatchEvent(new PointerEvent('pointermove', { pointerId: 1, clientX: 232, clientY: 182 }));
    window.dispatchEvent(new PointerEvent('pointerup', { pointerId: 1, clientX: 232, clientY: 182 }));

    const emittedOffsets = wrapper.emitted('update:calloutOffset');
    expect(emittedOffsets).toBeTruthy();
    const lastOffset = emittedOffsets![emittedOffsets!.length - 1]!;
    expect(lastOffset[0]).toBe(firstId);
    expect(lastOffset[1]).toEqual([32, -18]);
  });

  it('renders MeasureSelectionCapsule with type label and danger delete trigger', async () => {
    const items = makeSampleEvaluations();
    const wrapper = mount(MeasureSelectionCapsule, {
      props: {
        open: true,
        item: items[0]!,
        leftPx: 320,
        topPx: 180,
      },
    });
    const capsule = wrapper.get('[data-testid="measure-selection-capsule"]');
    expect(capsule.classes()).toContain('bg-surface-elevated');
    expect(capsule.classes()).toContain('shadow-capsule');
    expect(capsule.text()).toContain('长度');
    const delBtn = wrapper.get('[data-testid="btn-measure-capsule-delete"]');
    expect(delBtn.classes()).toContain('text-status-danger');
    await delBtn.trigger('click');
    expect(wrapper.emitted('delete')?.[0]).toEqual([items[0]!.record.id]);
    wrapper.unmount();
  });
});

describe('M3c MeasureToolSubPanel & MeasureCalibrationDialog (TDD Cycle 2)', () => {
  it('switches Stitch 2x3 measurement modes without length/angle sub-mode toggles, scale drawer, close button, and ledger switch', async () => {
    const wrapper = mount(MeasureToolSubPanel, {
      props: {
        open: true,
        activeMode: 'length',
        scaleDrawerOpen: false,
        calibrationFactor: 1,
        ledgerOpen: false,
        itemCount: 3,
      },
    });

    for (const mode of ['length', 'area', 'coordinate', 'arc', 'angle', 'scale'] as const) {
      expect(wrapper.find(`[data-testid="measure-mode-${mode}"]`).exists()).toBe(true);
    }

    // Length sub-mode toggle (单段 | 连续) is removed; default single-segment hint is fixed
    expect(wrapper.find('[data-testid="measure-length-mode-single"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-mode-polyline"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '点击图纸两点，测量直线段净距',
    );

    await wrapper.get('[data-testid="measure-mode-area"]').trigger('click');
    expect(wrapper.emitted('update:activeMode')?.[0]).toEqual(['area']);

    await wrapper.setProps({ activeMode: 'area' });
    expect(wrapper.find('[data-testid="measure-area-mode-polygon"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-area-mode-ring"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '依次拾取多边形顶点，双击或右键闭合计算面积',
    );

    // Angle sub-mode toggle (三点 | 两线) is removed; defaults to three-point hint
    await wrapper.setProps({ activeMode: 'angle' });
    expect(wrapper.find('[data-testid="measure-angle-mode-three-point"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-angle-mode-two-line"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '依次拾取角顶点与两条边方向点，测量夹角',
    );

    await wrapper.get('[data-testid="measure-mode-scale"]').trigger('click');
    expect(wrapper.emitted('update:scaleDrawerOpen')?.[0]).toEqual([true]);

    await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
    expect(wrapper.emitted('update:ledgerOpen')?.[0]).toEqual([true]);
    const countEl = wrapper.get('[data-testid="measure-subpanel-ledger-count"]');
    expect(countEl.text()).toBe('3');
    expect(countEl.classes()).toContain('font-sans');
    expect(countEl.classes()).toContain('tabular-nums');
    expect(countEl.classes()).not.toContain('font-mono');

    const closeBtn = wrapper.get('[data-testid="btn-measure-subpanel-collapse"]');
    expect(closeBtn.attributes('aria-label')).toBe('关闭测量面板');
    await closeBtn.trigger('click');
    expect(wrapper.emitted('collapse')).toBeTruthy();
  });

  it('supports space-scoped preset/custom calibration, 2-point reference calibration, and INSUNITS override (omitting duplicate precision selector)', async () => {
    const wrapper = mount(MeasureCalibrationDialog, {
      props: {
        open: true,
        activeSpace: VP_1_100_TILTED,
        calibrationFactor: 1,
        sourceUnitOverride: null,
        detectedInsUnits: 4,
        twoPointRawLength: 50,
      },
    });

    expect(wrapper.get('#measure-calibration-title').text().trim()).toBe('比例校准与源单位');
    expect(wrapper.find('[data-testid="cal-precision-select"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="cal-active-space"]').text()).toContain('视口 #2 (1:100)');
    expect(wrapper.get('[data-testid="cal-raw-distance"]').text()).toContain('50');

    await wrapper.get('[data-testid="cal-preset-select"]').setValue('1:100');
    expect(wrapper.emitted('applyPreset')?.[0]).toEqual(['1:100']);

    await wrapper.get('[data-testid="cal-factor-input"]').setValue('2.5');
    await wrapper.get('[data-testid="btn-cal-apply-factor"]').trigger('click');
    expect(wrapper.emitted('applyFactor')?.[0]).toEqual([2.5]);

    await wrapper.get('[data-testid="btn-cal-pick-two-points"]').trigger('click');
    expect(wrapper.emitted('startTwoPointPick')).toBeTruthy();

    await wrapper.get('[data-testid="cal-real-length-input"]').setValue('1000');
    await wrapper.get('[data-testid="cal-real-unit-select"]').setValue('mm');
    await wrapper.get('[data-testid="btn-cal-apply-two-point"]').trigger('click');
    expect(wrapper.emitted('applyTwoPointCalibration')?.[0]).toEqual([1000, 'mm']);

    await wrapper.get('[data-testid="cal-source-unit-select"]').setValue('21');
    expect(wrapper.emitted('update:sourceUnitOverride')?.[0]).toEqual([21]);

    await wrapper.get('[data-testid="btn-cal-reset"]').trigger('click');
    expect(wrapper.emitted('resetCalibration')).toBeTruthy();
  });
});

describe('M3c MeasureLedgerPanel (TDD Cycle 3)', () => {
  it('renders session measurement items with sans tabular-nums typography, omits CSV export, updates empty state copy, and handles focus, 1-click copy, delete, and clear', async () => {
    const emptyWrapper = mount(MeasureLedgerPanel, {
      props: {
        open: true,
        items: [],
        selectedId: null,
      },
    });
    expect(emptyWrapper.get('[data-testid="measure-ledger-empty"]').text().trim()).toBe(
      '暂无测量记录，请在画布拾取测量点',
    );
    expect(emptyWrapper.find('[data-testid="btn-measure-export-csv"]').exists()).toBe(false);
    emptyWrapper.unmount();

    const items = makeSampleEvaluations();
    const wrapper = mount(MeasureLedgerPanel, {
      props: {
        open: true,
        items,
        selectedId: items[0]!.record.id,
      },
    });

    const firstId = items[0]!.record.id;
    const areaId = items[1]!.record.id;
    const angleId = items[2]!.record.id;

    expect(wrapper.find('[data-testid="btn-measure-export-csv"]').exists()).toBe(false);
    expect(wrapper.find('.font-mono').exists()).toBe(false);

    const countEl = wrapper.get('[data-testid="measure-ledger-count"]');
    expect(countEl.text().trim()).toBe('3');
    expect(countEl.classes()).toContain('font-sans');
    expect(countEl.classes()).toContain('text-control');
    expect(countEl.classes()).toContain('leading-none');
    expect(countEl.classes()).toContain('text-text-secondary');
    expect(countEl.classes()).toContain('tabular-nums');
    expect(countEl.classes()).not.toContain('font-mono');

    expect(wrapper.get(`[data-testid="measure-ledger-item-${firstId}"]`).text()).toContain(
      '100.00 mm',
    );
    expect(wrapper.get(`[data-testid="measure-ledger-item-${areaId}"]`).text()).toContain(
      '三维斜视口（投影尺寸）',
    );
    expect(wrapper.get(`[data-testid="measure-ledger-item-${areaId}"]`).text()).toContain(
      '自交净面积',
    );
    expect(wrapper.get(`[data-testid="measure-ledger-item-${angleId}"]`).text()).toContain(
      '0.00°（平行）',
    );

    await wrapper.get(`[data-testid="measure-ledger-item-${areaId}"]`).trigger('click');
    expect(wrapper.emitted('focus')?.[0]?.[0]).toEqual(items[1]);

    await wrapper.get(`[data-testid="btn-measure-copy-${firstId}"]`).trigger('click');
    expect(wrapper.emitted('copy')?.[0]?.[0]).toEqual(items[0]);

    await wrapper.get(`[data-testid="btn-measure-delete-${firstId}"]`).trigger('click');
    expect(wrapper.emitted('remove')?.[0]).toEqual([firstId]);

    await wrapper.get('[data-testid="btn-measure-clear-all"]').trigger('click');
    expect(wrapper.emitted('clear')).toBeTruthy();
  });
});

describe('M3c App.vue Workbench Integration (TDD Cycle 4)', () => {
  function createStubClient(): XCadClient {
    return new XCadClient({
      baseUrl: 'http://stub.local',
      fetchImpl: async (input, init) => {
        const stub = handleStubDrawingFetch(input, init);
        if (stub) return stub;
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', service: 'xcad-server', xcfVersion: 1, engine: 'stub' }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response('Not Found', { status: 404 });
      },
    });
  }

  it('adds 5th measure tool to left-tool-rail, guards M shortcut in inputs/modals, opens sub-toolbar/ledger/calibration, and exits via Escape', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    expect(wrapper.findAll('[data-testid="left-tool-rail"] button')).toHaveLength(8);
    const measureBtn = wrapper.get('[data-testid="tool-measure"]');
    expect(measureBtn.attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

    // Pressing M toggles measurement mode ON (sub-panel opens, right ledger defaults closed)
    const mOn = new KeyboardEvent('keydown', { key: 'm', cancelable: true });
    window.dispatchEvent(mOn);
    await nextTick();
    expect(mOn.defaultPrevented).toBe(true);
    expect(measureBtn.attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-overlay-canvas"]').exists()).toBe(true);

    // Repeated M keydown is ignored
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'm', repeat: true, cancelable: true }));
    await nextTick();
    expect(measureBtn.attributes('aria-pressed')).toBe('true');

    // Toggle ledger ON -> open calibration dialog -> M shortcut must be shielded while modal dialog is open
    await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
    await wrapper.get('[data-testid="btn-measure-calibration"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-calibration-dialog"]').exists()).toBe(true);
    const mInModal = new KeyboardEvent('keydown', { key: 'm', cancelable: true });
    window.dispatchEvent(mInModal);
    await nextTick();
    expect(measureBtn.attributes('aria-pressed')).toBe('true');

    // Close calibration dialog
    await wrapper.get('[data-testid="measure-calibration-close"]').trigger('click');
    await nextTick();

    // Opening LayerPanel replaces right MeasureLedgerPanel while keeping left MeasureToolSubPanel; closing LayerPanel restores MeasureLedgerPanel
    await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    await wrapper.get('[data-testid="layers-close"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);

    // M inside editable input is ignored
    const tempInput = document.createElement('input');
    document.body.appendChild(tempInput);
    tempInput.focus();
    const mInInput = new KeyboardEvent('keydown', { key: 'm', bubbles: true, cancelable: true });
    tempInput.dispatchEvent(mInInput);
    await nextTick();
    expect(mInInput.defaultPrevented).toBe(false);
    expect(measureBtn.attributes('aria-pressed')).toBe('true');
    tempInput.remove();

    // Escape exits measurement mode cleanly
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(measureBtn.attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

    wrapper.unmount();
    client.dispose();
  });

  it('guards modal Escape from exiting measure mode, clips viewport overlays, draws 3-pt angle draft from vertex, and supports dialog space switcher', async () => {
    // 1. Viewport overlay ctx.clip('evenodd') + 3-pt angle draft ray from vertex screenPts[0]
    const items = makeSampleEvaluations();
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 50]);

    const { canvas, calls } = makeMockCanvas(800, 600);
    drawMeasurementOverlay(
      canvas,
      cam,
      items,
      null,
      {
        tool: 'angle',
        areaMode: 'ring',
        angleMode: 'three-point',
        pointsRte: [
          [10, 10],
          [80, 10],
        ],
        firstLineRte: null,
        cursorRte: [10, 45],
        livePreviewText: '90.00°',
        twoPointCalActive: false,
        twoPointCalPointsRte: [],
      },
      (vpId) =>
        vpId === 2
          ? [
              [0, 0],
              [100, 0],
              [100, 50],
              [0, 50],
            ]
          : null,
    );
    expect(calls.some((c) => c.method === 'clip' && c.args[0] === 'evenodd')).toBe(true);
    const vScreen = cam.worldToScreen(10, 10);
    const dashIdx = calls.findIndex(
      (c) => c.method === 'setLineDash' && Array.isArray(c.args[0]) && c.args[0].length > 0,
    );
    expect(dashIdx).toBeGreaterThan(-1);
    const moveAfterDash = calls.slice(dashIdx).find((c) => c.method === 'moveTo');
    expect(moveAfterDash?.args[0]).toBeCloseTo(vScreen[0], 3);
    expect(moveAfterDash?.args[1]).toBeCloseTo(vScreen[1], 3);

    // 2. MeasureCalibrationDialog space selector + preset sync
    const paperSpace: MeasureSpaceDescriptor = {
      kind: 'paper',
      spaceCode: 0,
      viewportId: 0,
      viewportScale: 1,
      linearScale: 1,
      isTilted3dProjection: false,
    };
    const dlg = mount(MeasureCalibrationDialog, {
      props: {
        open: true,
        activeSpace: paperSpace,
        availableSpaces: [paperSpace, VP_1_100_TILTED],
        calibrationFactor: 1,
        calibrationPresetLabel: '1:1',
        sourceUnitOverride: null,
      },
    });
    expect(dlg.find('[data-testid="cal-space-select"]').exists()).toBe(true);
    await dlg.get('[data-testid="cal-space-select"]').setValue('vp:2');
    expect(dlg.emitted('selectSpace')?.[0]?.[0]).toEqual(VP_1_100_TILTED);
    dlg.unmount();

    // 3. Pressing Escape while MeasureCalibrationDialog is open does NOT exit measurement mode
    const client = createStubClient();
    const app = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(app);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'm', cancelable: true }));
    await nextTick();
    await app.get('[data-testid="toggle-measure-ledger"]').setValue(true);
    await nextTick();
    await app.get('[data-testid="btn-measure-calibration"]').trigger('click');
    await nextTick();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(app.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('true');
    app.unmount();
    client.dispose();
  });
});
