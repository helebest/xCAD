import { mount } from '@vue/test-utils';
import {
  CadCamera,
  MeasurementSessionStore,
  XCadClient,
  type MeasureSpaceDescriptor,
} from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import MeasureArcBottomBar from './components/MeasureArcBottomBar.vue';
import MeasureCanvasOverlay from './components/MeasureCanvasOverlay.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import MeasureSelectionCapsule from './components/MeasureSelectionCapsule.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';
import {
  computeMeasureSelectionCapsulePosition,
  drawMeasurementOverlay,
} from './measure-overlay';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';

describe('MeasureToolSubPanel.vue (PR 1 Stitch UX)', () => {
  it('renders 208px 2x3 radiogroup without length/angle sub-toggles, impeccable typeset scale drawer, close button, and ledger switch', async () => {
    const wrapper = mount(MeasureToolSubPanel, {
      props: {
        open: true,
        activeMode: 'length',
        scaleDrawerOpen: false,
        calibrationFactor: 1,
        ledgerOpen: false,
        itemCount: 2,
        hintText: '点击图纸两点，测量直线段净距',
      },
    });

    const panel = wrapper.get('[data-testid="measure-tool-subpanel"]');
    expect(panel.element.tagName).toBe('ASIDE');
    expect(panel.classes().join(' ')).toContain('w-[208px]');
    expect(panel.classes().join(' ')).toContain('left-[90px]');
    expect(panel.classes().join(' ')).toContain('var(--xcad-left-rail-top');
    expect(panel.get('h2').text().trim()).toBe('测量');

    // 2x3 radiogroup with exact 6 Stitch options
    const radioGroup = wrapper.get('[role="radiogroup"]');
    const radios = radioGroup.findAll('[role="radio"]');
    expect(radios).toHaveLength(6);
    expect(radios.map((r) => r.text().trim())).toEqual([
      '测量长度',
      '测量面积',
      '测量坐标',
      '测量弧长',
      '测量角度',
      '设置比例',
    ]);
    expect(wrapper.get('[data-testid="measure-mode-length"]').attributes('aria-checked')).toBe(
      'true',
    );
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toContain(
      '点击图纸两点，测量直线段净距',
    );

    // Length sub-mode toggle (单段 | 连续) is completely removed; fixed single-segment length mode
    expect(wrapper.find('[data-testid="measure-length-mode-single"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-mode-polyline"]').exists()).toBe(false);

    // Angle sub-mode toggle (三点 | 两线) is completely removed; defaults to three-point hint
    await wrapper.setProps({ activeMode: 'angle', hintText: null });
    expect(wrapper.find('[data-testid="measure-angle-mode-three-point"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-angle-mode-two-line"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '依次拾取角顶点与两条边方向点，测量夹角',
    );
    await wrapper.setProps({ activeMode: 'length', hintText: '点击图纸两点，测量直线段净距' });

    // Scale drawer hidden by default
    expect(wrapper.find('[data-testid="measure-scale-drawer"]').exists()).toBe(false);

    // Clicking 设置比例 opens scale drawer
    await wrapper.get('[data-testid="measure-mode-scale"]').trigger('click');
    expect(wrapper.emitted('update:scaleDrawerOpen')?.[0]).toEqual([true]);

    await wrapper.setProps({
      scaleDrawerOpen: true,
      calibrationFactor: 1 / 3,
      activeSpaceBadge: '图纸空间 1:1',
    });
    const scaleDrawer = wrapper.get('[data-testid="measure-scale-drawer"]');
    expect(scaleDrawer.find('.font-mono').exists()).toBe(false);
    const spaceBadgeRow = wrapper.get('[data-testid="measure-scale-space-badge"]');
    expect(spaceBadgeRow.text()).toContain('图纸空间 1:1');
    const spaceSpans = spaceBadgeRow.findAll('span');
    expect(spaceSpans[0]?.classes()).toContain('font-sans');
    expect(spaceSpans[0]?.classes()).toContain('text-meta');
    expect(spaceSpans[0]?.classes()).toContain('leading-none');
    expect(spaceSpans[1]?.classes()).toContain('font-sans');
    expect(spaceSpans[1]?.classes()).toContain('text-meta');
    expect(spaceSpans[1]?.classes()).toContain('leading-none');
    expect(spaceSpans[1]?.classes()).toContain('font-medium');
    expect(spaceSpans[1]?.classes()).not.toContain('font-mono');
    expect(wrapper.get('[data-testid="measure-mode-scale"]').attributes('aria-checked')).toBe(
      'true',
    );

    // Blurring unchanged scale input MUST NOT re-emit rounded 0.333333 calibration factor
    const scaleInput = wrapper.get('[data-testid="measure-scale-input"]');
    expect(scaleInput.attributes('aria-label')).toBe('图纸测量比例分母');
    expect(scaleInput.classes()).toContain('font-sans');
    expect(scaleInput.classes()).toContain('text-control');
    expect(scaleInput.classes()).toContain('leading-none');
    expect(scaleInput.classes()).toContain('tabular-nums');
    expect(scaleInput.classes()).not.toContain('font-mono');
    await scaleInput.trigger('blur');
    expect(wrapper.emitted('update:calibrationFactor')).toBeUndefined();

    // Typing 100 in 1 : [N] input emits calibrationFactor = 100 immediately
    await scaleInput.setValue('100');
    expect(wrapper.emitted('update:calibrationFactor')?.[0]).toEqual([100]);

    // Clicking 两点拾取校准 emits startTwoPointPick
    await wrapper.get('[data-testid="btn-measure-two-point-cal"]').trigger('click');
    expect(wrapper.emitted('startTwoPointPick')).toHaveLength(1);

    // Switching to 测量面积 closes scale drawer, updates activeMode, hides 拾取 toggle, and uses polygon hint
    await wrapper.get('[data-testid="measure-mode-area"]').trigger('click');
    expect(wrapper.emitted('update:scaleDrawerOpen')?.[1]).toEqual([false]);
    expect(wrapper.emitted('update:activeMode')?.[0]).toEqual(['area']);
    await wrapper.setProps({ activeMode: 'area', scaleDrawerOpen: false, hintText: null });
    expect(wrapper.find('[data-testid="measure-area-mode-polygon"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-area-mode-ring"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '依次拾取多边形顶点，双击或右键闭合计算面积',
    );

    // Header close button uses × icon & "关闭测量面板" label and emits collapse (wired to exitMeasureMode in App.vue)
    const closeBtn = wrapper.get('[data-testid="btn-measure-subpanel-collapse"]');
    expect(closeBtn.attributes('aria-label')).toBe('关闭测量面板');
    await closeBtn.trigger('click');
    expect(wrapper.emitted('collapse')).toHaveLength(1);

    // Bottom 测量台账 switch shows harmonious sans tabular-nums count (no mono Badge) and emits update:ledgerOpen
    const countEl = wrapper.get('[data-testid="measure-subpanel-ledger-count"]');
    expect(countEl.text()).toBe('2');
    expect(countEl.classes()).toContain('font-sans');
    expect(countEl.classes()).toContain('text-control');
    expect(countEl.classes()).toContain('leading-none');
    expect(countEl.classes()).toContain('text-text-secondary');
    expect(countEl.classes()).toContain('tabular-nums');
    expect(countEl.classes()).not.toContain('font-mono');
    expect(countEl.classes()).not.toContain('text-meta');
    const ledgerSwitch = wrapper.get('[data-testid="toggle-measure-ledger"]');
    expect(ledgerSwitch.attributes('role')).toBe('switch');
    expect(ledgerSwitch.attributes('aria-checked')).toBe('false');
    await ledgerSwitch.setValue(true);
    expect(wrapper.emitted('update:ledgerOpen')?.[0]).toEqual([true]);

    wrapper.unmount();
  });
});

describe('MeasureArcBottomBar.vue (PR 1 Stitch UX)', () => {
  it('displays 3-step arc prompt, live tabular-nums metrics (半径/总角度/弧长/弦长), and done button', async () => {
    const wrapper = mount(MeasureArcBottomBar, {
      props: {
        open: true,
        pickedCount: 0,
        displayUnit: 'mm',
        precision: 2,
        radius: 0,
        totalAngleDeg: 0,
        arcLength: 0,
        chordLength: 0,
      },
    });

    const bar = wrapper.get('[data-testid="measure-arc-bottom-bar"]');
    expect(bar.classes().join(' ')).toContain('bottom-[58px]');
    expect(wrapper.get('[data-testid="measure-arc-step-prompt"]').text()).toBe('指定圆弧起点');
    expect(wrapper.get('[data-testid="measure-arc-radius"]').text()).toBe('0.00 mm');
    expect(wrapper.get('[data-testid="measure-arc-angle"]').text()).toBe('0.00°');
    expect(wrapper.get('[data-testid="measure-arc-length"]').text()).toBe('0.00 mm');
    expect(wrapper.get('[data-testid="measure-arc-chord"]').text()).toBe('0.00 mm');

    await wrapper.setProps({ pickedCount: 1, chordLength: 141.42 });
    expect(wrapper.get('[data-testid="measure-arc-step-prompt"]').text()).toBe('指定圆弧端点');
    expect(wrapper.get('[data-testid="measure-arc-chord"]').text()).toBe('141.42 mm');

    await wrapper.setProps({
      pickedCount: 2,
      radius: 100,
      totalAngleDeg: 270,
      arcLength: 471.24,
      chordLength: 141.42,
    });
    expect(wrapper.get('[data-testid="measure-arc-step-prompt"]').text()).toBe('指定圆弧上一点');
    expect(wrapper.get('[data-testid="measure-arc-radius"]').text()).toBe('100.00 mm');
    expect(wrapper.get('[data-testid="measure-arc-angle"]').text()).toBe('270.00°');
    expect(wrapper.get('[data-testid="measure-arc-length"]').text()).toBe('471.24 mm');
    expect(wrapper.get('[data-testid="measure-arc-chord"]').text()).toBe('141.42 mm');

    await wrapper.get('[data-testid="btn-measure-arc-done"]').trigger('click');
    expect(wrapper.emitted('done')).toHaveLength(1);

    wrapper.unmount();
  });
});

describe('MeasureCanvasOverlay & measure-overlay.ts 3-point arc + TwoPointScalePopover (PR 1)', () => {
  it('draws >= 64-segment directed arc preview, dashed chord, 3 crosshairs, and anchors arc midpoint readout', () => {
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([-120, -120, 120, 120]);

    const calls: Array<{ method: string; args: unknown[] }> = [];
    const strokedPathLineToCounts: number[] = [];
    let currentPathLineTos = 0;
    const ctx = {
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      lineJoin: 'miter',
      lineCap: 'butt',
      globalAlpha: 1,
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      scale: vi.fn(),
      clearRect: vi.fn(),
      beginPath: vi.fn(() => {
        currentPathLineTos = 0;
        calls.push({ method: 'beginPath', args: [] });
      }),
      closePath: vi.fn(),
      moveTo: vi.fn((...args: unknown[]) => calls.push({ method: 'moveTo', args })),
      lineTo: vi.fn((...args: unknown[]) => {
        currentPathLineTos += 1;
        calls.push({ method: 'lineTo', args });
      }),
      arc: vi.fn((...args: unknown[]) => calls.push({ method: 'arc', args })),
      stroke: vi.fn(() => {
        strokedPathLineToCounts.push(currentPathLineTos);
        calls.push({ method: 'stroke', args: [] });
      }),
      fill: vi.fn(),
      clip: vi.fn(),
      setLineDash: vi.fn((...args: unknown[]) => calls.push({ method: 'setLineDash', args })),
    };
    const canvas = {
      width: 800,
      height: 600,
      getContext: vi.fn(() => ctx),
    } as unknown as HTMLCanvasElement;

    drawMeasurementOverlay(canvas, cam, [], null, {
      tool: 'arc',
      areaMode: 'polygon',
      angleMode: 'three-point',
      pointsRte: [
        [100, 0],
        [0, 100],
      ],
      firstLineRte: null,
      cursorRte: [-100, 0],
      livePreviewText: '471.24 mm',
      twoPointCalActive: false,
      twoPointCalPointsRte: [],
      arcDraft: {
        isCollinear: false,
        centerRte: [0, 0],
        radiusRte: 100,
        startAngleRad: 0,
        sweepAngleRad: -1.5 * Math.PI,
        midPointRte: [-100 * Math.SQRT1_2, -100 * Math.SQRT1_2],
        arcLengthText: '471.24 mm',
      },
    });

    // Single arc stroke pass itself must have >= 64 lineTo segments (not just sum across halo + main + chord + crosshairs)
    const maxSinglePassLineTos = Math.max(0, ...strokedPathLineToCounts);
    expect(maxSinglePassLineTos).toBeGreaterThanOrEqual(64);
    // Dashed chord between P_start and P_end
    expect(
      calls.some((c) => c.method === 'setLineDash' && Array.isArray(c.args[0]) && c.args[0].length > 0),
    ).toBe(true);
    // 3 crosshairs (each crosshair draws 1 circle via ctx.arc)
    expect(calls.filter((c) => c.method === 'arc').length).toBeGreaterThanOrEqual(3);
  });

  it('renders anchored TwoPointScalePopover supporting Enter confirm, Esc cancel, and unit selection', async () => {
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 200, 100]);

    const wrapper = mount(MeasureCanvasOverlay, {
      props: {
        camera: cam,
        cameraVersion: 1,
        items: [],
        selectedId: null,
        draft: null,
        twoPointPopover: {
          referenceId: 1,
          anchorRte: [100, 50],
          rawLength: 100,
          currentDisplayLengthText: '100.00 mm',
          defaultUnit: 'mm',
          spaceBadge: '模型空间',
        },
      },
    });

    const pop = wrapper.get('[data-testid="two-point-scale-popover"]');
    expect(pop.text()).toContain('输入两点实际长度');
    expect(pop.text()).toContain('当前图面距离 100.00 mm');

    const input = wrapper.get('[data-testid="two-point-scale-input"]');
    await input.setValue('250');
    await wrapper.get('[data-testid="two-point-scale-unit"]').setValue('cm');

    // Simulating camera zoom/pan recreates popover object with SAME referenceId -> typed input MUST NOT be wiped!
    await wrapper.setProps({
      cameraVersion: 2,
      twoPointPopover: {
        referenceId: 1,
        anchorRte: [105, 52],
        rawLength: 100,
        currentDisplayLengthText: '100.00 mm',
        defaultUnit: 'mm',
        spaceBadge: '模型空间',
      },
    });
    expect((input.element as HTMLInputElement).value).toBe('250');

    await input.trigger('keydown', { key: 'Enter' });
    expect(wrapper.emitted('confirmTwoPointScale')?.[0]).toEqual([250, 'cm']);

    await input.trigger('keydown', { key: 'Escape' });
    expect(wrapper.emitted('cancelTwoPointScale')).toHaveLength(1);

    wrapper.unmount();
  });

  it('clamps wide 2-line arc draft readout near the right viewport edge using its full width so trailing metrics are never clipped', async () => {
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 200, 100]);

    const wrapper = mount(MeasureCanvasOverlay, {
      props: {
        camera: cam,
        cameraVersion: 1,
        items: [],
        selectedId: null,
        draft: {
          tool: 'arc',
          areaMode: 'polygon',
          angleMode: 'three-point',
          pointsRte: [
            [180, 20],
            [195, 80],
          ],
          firstLineRte: null,
          cursorRte: [198, 50],
          livePreviewText: '弧长 27285902.790000 mm',
          twoPointCalActive: false,
          twoPointCalPointsRte: [],
          arcDraft: {
            isCollinear: false,
            centerRte: [180, 50],
            radiusRte: 30,
            startAngleRad: -1.2,
            sweepAngleRad: 2.4,
            midPointRte: [199, 50],
            arcLengthText: '弧长 27285902.790000 mm',
            secondaryText: 'R 7706449.980000 · 弦 15107097.650000 mm · 270.000000°',
          },
        },
      },
    });

    const draftBox = wrapper.get('[data-testid="measure-draft-readout"]');
    expect(draftBox.classes()).toContain('font-sans');
    expect(draftBox.classes()).toContain('tabular-nums');
    expect(draftBox.classes()).not.toContain('font-mono');
    expect(draftBox.classes()).toContain('max-w-[calc(100vw-24px)]');
    expect(draftBox.classes()).toContain('whitespace-normal');
    const leftMatch = (draftBox.attributes('style') ?? '').match(/left:\s*(\d+)px/);
    expect(leftMatch).not.toBeNull();
    // Must reserve well over 320px from the 800px right edge rather than a fixed 220px
    expect(Number(leftMatch![1])).toBeLessThanOrEqual(800 - 320);

    wrapper.unmount();
  });
});

describe('MeasureLedgerPanel.vue independent right drawer (PR 1 Stitch UX)', () => {
  it('renders compact unit/precision/scale settings strip, M1..Mn rows, and focus/copy/delete actions', async () => {
    const store = new MeasurementSessionStore();
    const space: MeasureSpaceDescriptor = {
      kind: 'model',
      spaceCode: -1,
      viewportId: null,
      viewportScale: 1,
      linearScale: 1,
      isTilted3dProjection: false,
    };
    store.addItem('doc:m', {
      kind: 'length',
      space,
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
    const items = store.evaluateAll('doc:m', { insUnits: 4, measurement: 1 });

    const wrapper = mount(MeasureLedgerPanel, {
      props: {
        open: true,
        items,
        selectedId: items[0]!.record.id,
        displayUnit: 'mm',
        precision: 2,
        calibrationFactor: 100,
        calibrationPresetLabel: '1:100',
        hasSourceUnitOverride: false,
      },
      attachTo: document.body,
    });

    expect(wrapper.find('[data-testid="btn-measure-export-csv"]').exists()).toBe(false);
    expect(wrapper.find('.font-mono').exists()).toBe(false);
    expect(wrapper.find('select').exists()).toBe(false);
    const ledgerCount = wrapper.get('[data-testid="measure-ledger-count"]');
    expect(ledgerCount.classes()).toContain('font-sans');
    expect(ledgerCount.classes()).toContain('text-control');
    expect(ledgerCount.classes()).toContain('leading-none');
    expect(ledgerCount.classes()).toContain('tabular-nums');

    const settingsStrip = wrapper.get('[data-testid="measure-ledger-settings-strip"]');
    expect(settingsStrip.classes()).toContain('grid');
    expect(settingsStrip.classes()).toContain('grid-cols-3');

    const unitSelect = wrapper.get('[data-testid="measure-unit-select"]');
    const precisionSelect = wrapper.get('[data-testid="measure-precision-select"]');
    const calBtn = wrapper.get('[data-testid="btn-measure-calibration"]');
    const scaleBadge = wrapper.get('[data-testid="measure-ledger-scale-badge"]');
    expect(unitSelect.classes()).toContain('font-sans');
    expect(unitSelect.classes()).toContain('text-control');
    expect(unitSelect.classes()).toContain('leading-none');
    expect(unitSelect.text()).toContain('单位');
    expect(unitSelect.text()).toContain('mm');
    expect(unitSelect.attributes('aria-label')).toBe('测量显示单位 mm');
    expect(precisionSelect.classes()).toContain('font-sans');
    expect(precisionSelect.classes()).toContain('text-control');
    expect(precisionSelect.classes()).toContain('leading-none');
    expect(precisionSelect.text()).toContain('精度');
    expect(precisionSelect.text()).toContain('2位');
    expect(precisionSelect.attributes('aria-label')).toBe('测量小数精度 2位');
    expect(scaleBadge.classes()).toContain('font-sans');
    expect(scaleBadge.classes()).toContain('text-control');
    expect(scaleBadge.classes()).toContain('leading-none');
    expect(scaleBadge.text()).toContain('1:100');
    expect(calBtn.text()).toContain('比例');
    expect(calBtn.attributes('aria-label')).toBe('比例校准与源单位设置 1:100');
    // Active calibration (1:100 != 1:1) lights amber emphasis
    expect(calBtn.classes()).toContain('border-focus-accent-border');
    expect(calBtn.classes()).toContain('bg-focus-accent-surface');
    expect(calBtn.classes()).toContain('text-focus-accent');

    // Reset to 1:1 with no source unit override -> neutral state
    await wrapper.setProps({ calibrationFactor: 1, calibrationPresetLabel: '1:1', hasSourceUnitOverride: false });
    expect(calBtn.classes()).not.toContain('bg-focus-accent-surface');
    expect(calBtn.classes()).toContain('bg-surface');
    expect(calBtn.attributes('aria-label')).toBe('比例校准与源单位设置 1:1');

    // Manual source unit override even at 1:1 -> amber emphasis
    await wrapper.setProps({ hasSourceUnitOverride: true });
    expect(calBtn.classes()).toContain('border-focus-accent-border');
    expect(calBtn.classes()).toContain('bg-focus-accent-surface');
    expect(calBtn.classes()).toContain('text-focus-accent');

    expect(wrapper.get('[data-testid="measure-unit-equivalents"]').text()).toContain('100.00');

    // Open themed Unit listbox popover -> first-open auto-focuses current option -> click 'm' -> emits update:displayUnit
    await unitSelect.trigger('click');
    let unitListbox: HTMLElement | null = null;
    await vi.waitFor(() => {
      unitListbox = document.body.querySelector<HTMLElement>('[data-testid="measure-unit-listbox"]');
      expect(unitListbox).not.toBeNull();
      expect(document.activeElement).toBe(
        document.body.querySelector('[data-testid="measure-unit-option-mm"]'),
      );
    });
    expect(unitListbox!.getAttribute('role')).toBe('listbox');
    const unitOptM = document.body.querySelector<HTMLElement>('[data-testid="measure-unit-option-m"]');
    expect(unitOptM?.textContent).toContain('米 (m)');
    unitOptM?.click();
    await nextTick();
    expect(wrapper.emitted('update:displayUnit')?.[0]).toEqual(['m']);

    // Open themed Precision listbox popover -> keyboard ArrowDown + Enter selects next option (3)
    await precisionSelect.trigger('click');
    let precListbox: HTMLElement | null = null;
    await vi.waitFor(() => {
      precListbox = document.body.querySelector<HTMLElement>(
        '[data-testid="measure-precision-listbox"]',
      );
      expect(precListbox).not.toBeNull();
      expect(document.activeElement).toBe(
        document.body.querySelector('[data-testid="measure-precision-option-2"]'),
      );
    });
    expect(precListbox!.getAttribute('role')).toBe('listbox');
    precListbox!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }),
    );
    await nextTick();
    precListbox!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
    );
    await nextTick();
    expect(wrapper.emitted('update:precision')?.[0]).toEqual([3]);

    // Open Unit popover and press Escape -> closes ONLY popover, returns focus to trigger, does NOT emit panel close!
    await unitSelect.trigger('click');
    await vi.waitFor(() => {
      expect(document.body.querySelector('[data-testid="measure-unit-listbox"]')).not.toBeNull();
    });
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(unitSelect.attributes('aria-expanded')).toBe('false');
      expect(document.activeElement).toBe(unitSelect.element);
    });
    expect(wrapper.emitted('close')).toBeUndefined();

    const row = wrapper.get(`[data-testid="measure-ledger-item-${items[0]!.record.id}"]`);
    expect(row.text()).toContain('M1');
    await wrapper.get(`[data-testid="btn-measure-focus-${items[0]!.record.id}"]`).trigger('click');
    expect(wrapper.emitted('focus')?.[0]?.[0]).toEqual(items[0]);

    wrapper.unmount();
  });
});

describe('App.vue PR 1 Stitch Measurement Integration & 4 Exit Paths', () => {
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

  it('defaults ledger closed, collapses sub-panel without exiting, remembers ledger toggle across sessions, enforces right-panel mutual exclusion, and supports all 4 exit paths', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    // 1. Enter measurement mode -> left sub-panel opens, right ledger defaults to CLOSED
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

    // 2. Clicking header × close button (关闭测量面板) exits measurement mode completely back to 平移
    const closeMeasureBtn = wrapper.get('[data-testid="btn-measure-subpanel-collapse"]').element as HTMLButtonElement;
    closeMeasureBtn.focus();
    await wrapper.get('[data-testid="btn-measure-subpanel-collapse"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('false');
    expect(document.activeElement).not.toBe(closeMeasureBtn);

    // Re-enter measurement mode via 测量 rail button -> clicking active 测量 rail button folds/unfolds sub-panel without exiting
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('true');
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('true');
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

    // Area mode uses polygon vertex picking only (no 拾取 toggle, fixed polygon hint)
    await wrapper.get('[data-testid="measure-mode-area"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-area-mode-polygon"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-area-mode-ring"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(
      '依次拾取多边形顶点，双击或右键闭合计算面积',
    );
    await wrapper.get('[data-testid="measure-mode-length"]').trigger('click');
    await nextTick();

    // 3. Toggle 测量台账 ON -> opens right MeasureLedgerPanel, mutually exclusive with LayerPanel
    await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);

    await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
    // Left sub-panel stays visible alongside right LayerPanel
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

    // Close LayerPanel -> restores MeasureLedgerPanel since user toggled it ON
    await wrapper.get('[data-testid="layers-close"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);

    // 4. Inline scale input updates calibration badge immediately
    await wrapper.get('[data-testid="measure-mode-scale"]').trigger('click');
    await nextTick();
    await wrapper.get('[data-testid="measure-scale-input"]').setValue('50');
    await nextTick();
    expect(wrapper.get('[data-testid="measure-ledger-scale-badge"]').text()).toBe('1:50');

    // 5. Exit Path 1: Click 平移 -> returns to pan mode; re-entering remembers ledger preference (true)
    await wrapper.get('[data-testid="tool-pan"]').trigger('click');
    await nextTick();
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);

    // Close ledger via its close button -> updates remembered preference to false
    await wrapper.get('[data-testid="measure-ledger-close"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

    // 6. Switch to 测量弧长 -> never mounts bottom arc bar (step prompt lives in subpanel hint, metrics in canvas callout); clicking 平移 exits
    await wrapper.get('[data-testid="measure-mode-arc"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-arc-bottom-bar"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toContain('单击圆弧图元');
    await wrapper.get('[data-testid="tool-pan"]').trigger('click');
    await nextTick();
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Re-enter -> ledger stays closed (remembered false)
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

    // 7. Exit Path 3: Escape with no active draft exits to 平移
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

    // 8. Exit Path 4: Right-click on idle canvas in measurement mode exits to 平移 without opening context menu
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', {
      clientX: 300,
      clientY: 300,
    });
    await nextTick();
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);

    wrapper.unmount();
    client.dispose();
  });

  it('prevents narrow-viewport HUD collisions: mutually displaces ledger vs sub-panel <= 640px, yields minimap for arc bottom bar < 1024px, top-anchors sub-panel, and renders translucent fill for polygon area draft', async () => {
    // 1. Live polygon area draft fills translucent preview before commit
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 200, 200]);
    const calls: Array<{ method: string; args: unknown[] }> = [];
    const ctx = {
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      lineJoin: 'miter',
      lineCap: 'butt',
      globalAlpha: 1,
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      scale: vi.fn(),
      clearRect: vi.fn(),
      beginPath: vi.fn(),
      closePath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      arc: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn((...args: unknown[]) => calls.push({ method: 'fill', args })),
      clip: vi.fn(),
      setLineDash: vi.fn(),
    };
    const mockCanvas = {
      width: 800,
      height: 600,
      getContext: vi.fn(() => ctx),
    } as unknown as HTMLCanvasElement;
    drawMeasurementOverlay(mockCanvas, cam, [], null, {
      tool: 'area',
      areaMode: 'polygon',
      angleMode: 'three-point',
      pointsRte: [
        [0, 0],
        [100, 0],
      ],
      firstLineRte: null,
      cursorRte: [100, 50],
      livePreviewText: '面积 2500.00 mm² · 周长 261.80 mm',
      twoPointCalActive: false,
      twoPointCalPointsRte: [],
    });
    expect(calls.some((c) => c.method === 'fill' && c.args[0] === 'evenodd')).toBe(true);

    // 2. Narrow viewport (390px): MeasureLedgerPanel displaces MeasureToolSubPanel and Arc bottom bar yields MinimapOverlay
    const origWidth = window.innerWidth;
    const client = createStubClient();
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
      window.dispatchEvent(new Event('resize'));

      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await openStubDrawingInApp(wrapper);

      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await nextTick();
      const subPanel = wrapper.get('[data-testid="measure-tool-subpanel"]');
      // Top-anchored (no -translate-y-1/2 jump when expanding 设置比例)
      expect(subPanel.classes().join(' ')).not.toContain('-translate-y-1/2');

      // Toggle 测量台账 ON at 390px -> displaces sub-panel so they NEVER collide!
      await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
      await nextTick();
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      // Closing ledger at 390px restores sub-panel cleanly
      await wrapper.get('[data-testid="measure-ledger-close"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

      // Switch to 测量弧长 at 390px -> no bottom arc bar is mounted, so minimap remains visible
      expect(wrapper.find('[data-testid="minimap-overlay"]').exists()).toBe(true);
      await wrapper.get('[data-testid="measure-mode-arc"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="measure-arc-bottom-bar"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="minimap-overlay"]').exists()).toBe(true);

      await wrapper.get('[data-testid="measure-mode-length"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="minimap-overlay"]').exists()).toBe(true);

      // P1-e: Ctrl+F opens search panel under left-rail single-focus (exits Measure cleanly) and Escape returns to 平移
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-search"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

      // Re-enter Measure mode before narrow-screen right-inspector displacement check (P1-h)
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

      // P1-h: On narrow viewport (390px), right-hand inspectors (layers / display settings)
      // displace MeasureToolSubPanel, restore it on close, and clicking tool-measure closes the inspector.
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l', bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

      await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      // Clicking 测量 rail button closes the active inspector and re-shows the tool sub-panel
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

      // P2: Pressing Enter on 0/blank in 设置比例 restores the active valid denominator
      await wrapper.get('[data-testid="measure-mode-scale"]').trigger('click');
      await nextTick();
      const scaleInput = wrapper.get('[data-testid="measure-scale-input"]');
      await scaleInput.setValue('0');
      await scaleInput.trigger('keydown', { key: 'Enter' });
      await nextTick();
      expect((scaleInput.element as HTMLInputElement).value).toBe('1');

      // Issue 3: Pointer click blurs left-rail button (preserving keyboard detail===0 focus),
      // and Escape from keyboard-focused Measure mode clears focus ring off tool-measure cleanly.
      await wrapper.get('[data-testid="tool-pan"]').trigger('click');
      await nextTick();
      const measureBtn = wrapper.get('[data-testid="tool-measure"]').element as HTMLButtonElement;
      measureBtn.focus();
      expect(document.activeElement).toBe(measureBtn);
      // Pointer click (detail > 0) blurs the rail button immediately
      measureBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }));
      await nextTick();
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      expect(document.activeElement).not.toBe(measureBtn);

      // Keyboard-focused activation (detail === 0) retains focus until Escape exits back to 平移
      await wrapper.get('[data-testid="tool-pan"]').trigger('click');
      await nextTick();
      measureBtn.focus();
      measureBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
      await nextTick();
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      expect(document.activeElement).toBe(measureBtn);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
      expect(document.activeElement).not.toBe(measureBtn);

      // Keyboard activation (detail === 0) of tool-pan & tool-zoom-window preserves focus on the activated button
      const panBtn = wrapper.get('[data-testid="tool-pan"]').element as HTMLButtonElement;
      panBtn.focus();
      panBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
      await nextTick();
      expect(document.activeElement).toBe(panBtn);

      const zoomBtn = wrapper.get('[data-testid="tool-zoom-window"]').element as HTMLButtonElement;
      zoomBtn.focus();
      zoomBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
      await nextTick();
      expect(document.activeElement).toBe(zoomBtn);
      // Exiting zoom-window via Escape clears focus off tool-zoom-window
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await nextTick();
      expect(document.activeElement).not.toBe(zoomBtn);

      wrapper.unmount();
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origWidth });
      window.dispatchEvent(new Event('resize'));
      client.dispose();
    }
  });

  it('formats small positive calibration factors without rounding to 0 and reacts to small relative updates (1e-6 -> 1.9e-6)', async () => {
    const wrapper = mount(MeasureToolSubPanel, {
      props: {
        open: true,
        activeMode: 'length',
        scaleDrawerOpen: true,
        calibrationFactor: 1e-7,
        ledgerOpen: false,
        itemCount: 0,
        twoPointCalActive: false,
      },
    });

    const input = wrapper.get('[data-testid="measure-scale-input"]').element as HTMLInputElement;
    expect(input.value).not.toBe('0');
    expect(Number(input.value)).toBeCloseTo(1e-7, 12);

    await wrapper.setProps({ calibrationFactor: 1e-6 });
    await nextTick();
    expect(Number(input.value)).toBeCloseTo(1e-6, 12);

    await wrapper.setProps({ calibrationFactor: 1.9e-6 });
    await nextTick();
    expect(Number(input.value)).toBeCloseTo(1.9e-6, 12);
    wrapper.unmount();
  });

  it('positions MeasureSelectionCapsule above callout card, flips below near topbar, and follows drag offsets smoothly', () => {
    const store = new MeasurementSessionStore();
    const space: MeasureSpaceDescriptor = {
      kind: 'model',
      spaceCode: -1,
      viewportId: null,
      viewportScale: 1,
      linearScale: 1,
      isTilted3dProjection: false,
    };
    const rec = store.addItem('doc:m', {
      kind: 'length',
      space,
      spaceKey: 'model',
      rawLength: 100,
      rawDx: 100,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 50],
      p1Rte: [100, 50],
      p0True: [0, 50],
      p1True: [100, 50],
    });
    const cam = new CadCamera();
    cam.setViewport(1000, 700, 1);
    cam.fitExtents([0, 0, 100, 100]);

    const item = store.evaluateAll('doc:m', { insUnits: 4, measurement: 1 })[0]!;
    const centeredPos = computeMeasureSelectionCapsulePosition({
      camera: cam,
      canvasRect: { left: 0, top: 0, width: 1000, height: 700 },
      item,
      viewportWidth: 1000,
      viewportHeight: 700,
      topbarOffsetPx: 60,
      measuredCardHeightPx: 44,
    });
    expect(centeredPos.placement).toBe('above');
    expect(centeredPos.topPx).toBeGreaterThanOrEqual(68);
    expect(centeredPos.topPx).toBeLessThan(350);

    // Drag callout by (+45, -20) -> capsule smoothly follows offset
    store.setCalloutOffset('doc:m', rec.id, [45, -20]);
    const draggedItem = store.evaluateAll('doc:m', { insUnits: 4, measurement: 1 })[0]!;
    const draggedPos = computeMeasureSelectionCapsulePosition({
      camera: cam,
      canvasRect: { left: 0, top: 0, width: 1000, height: 700 },
      item: draggedItem,
      viewportWidth: 1000,
      viewportHeight: 700,
      topbarOffsetPx: 60,
      measuredCardHeightPx: 44,
    });
    expect(draggedPos.leftPx).toBe(centeredPos.leftPx + 45);
    expect(draggedPos.topPx).toBe(centeredPos.topPx - 20);

    // Near-top callout (callout center clamped near y=60) -> automatically flips BELOW card
    store.setCalloutOffset('doc:m', rec.id, [0, -320]);
    const topEdgeItem = store.evaluateAll('doc:m', { insUnits: 4, measurement: 1 })[0]!;
    const flippedPos = computeMeasureSelectionCapsulePosition({
      camera: cam,
      canvasRect: { left: 0, top: 0, width: 1000, height: 700 },
      item: topEdgeItem,
      viewportWidth: 1000,
      viewportHeight: 700,
      topbarOffsetPx: 60,
      measuredCardHeightPx: 44,
    });
    expect(flippedPos.placement).toBe('below');
    expect(flippedPos.topPx).toBeGreaterThanOrEqual(60 + 22 + 8);

    // Short 1000x240 viewport: centered callout (y=120, card 98..142) flips below to >=150 without clamping back over card
    store.setCalloutOffset('doc:m', rec.id, [0, 0]);
    const shortCam = new CadCamera();
    shortCam.setViewport(1000, 240, 1);
    shortCam.fitExtents([0, 0, 100, 100]);
    const shortViewportItem = store.evaluateAll('doc:m', { insUnits: 4, measurement: 1 })[0]!;
    const shortPos = computeMeasureSelectionCapsulePosition({
      camera: shortCam,
      canvasRect: { left: 0, top: 0, width: 1000, height: 240 },
      item: shortViewportItem,
      viewportWidth: 1000,
      viewportHeight: 240,
      topbarOffsetPx: 60,
      measuredCardHeightPx: 44,
    });
    expect(shortPos.placement).toBe('below');
    expect(shortPos.topPx).toBeGreaterThanOrEqual(150);

    const capsuleWrap = mount(MeasureSelectionCapsule, {
      props: {
        open: true,
        item: draggedItem,
        leftPx: draggedPos.leftPx,
        topPx: draggedPos.topPx,
      },
    });
    expect(capsuleWrap.get('[data-testid="measure-selection-capsule"]').text()).toContain('长度');
    expect(capsuleWrap.get('[data-testid="btn-measure-capsule-delete"]').text()).toContain('删除');
    capsuleWrap.unmount();
  });
});
