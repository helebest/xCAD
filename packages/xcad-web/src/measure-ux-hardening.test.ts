import { deflateSync } from 'node:zlib';
import { mount } from '@vue/test-utils';
import {
  CadCamera,
  MeasurementSessionStore,
  XCadClient,
  formatMeasurementCopyText,
  type EvaluatedMeasurement,
  type MeasureSpaceDescriptor,
} from '@xcad/sdk';
import {
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_ACTIVE,
  XCF_HEADER_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LAYM_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import ClearMeasurementsConfirmDialog from './components/ClearMeasurementsConfirmDialog.vue';
import MeasureCanvasOverlay from './components/MeasureCanvasOverlay.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import MeasureSelectionCapsule from './components/MeasureSelectionCapsule.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';
import {
  drawMeasurementOverlay,
  formatEvaluatedPrimary,
  formatEvaluatedSecondary,
} from './measure-overlay';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';

function align8(n: number): number {
  return (n + 7) & ~7;
}

function pushChunk(chunks: Uint8Array[], tag: string, payload: Uint8Array): void {
  const padded = align8(payload.byteLength);
  const b = new Uint8Array(8 + padded);
  for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
  new DataView(b.buffer).setUint32(4, payload.byteLength, true);
  b.set(payload, 8);
  chunks.push(b);
}

async function buildMinimalCompactXcf(): Promise<ArrayBuffer> {
  const enc = new TextEncoder();
  const strParts: Uint8Array[] = [];
  let strLen = 0;
  const pushStr = (s: string): [number, number] => {
    const b = enc.encode(s);
    const off = strLen;
    strParts.push(b);
    strLen += b.byteLength;
    return [off, b.byteLength];
  };

  const [lyr0Off, lyr0Len] = pushStr('0');
  const [lay0Off, lay0Len] = pushStr('Model');
  const [lay0GlobalOff, lay0GlobalLen] = pushStr('*Model_Space');

  const strPool = new Uint8Array(strLen);
  let sp = 0;
  for (const p of strParts) {
    strPool.set(p, sp);
    sp += p.byteLength;
  }

  const head = new Uint8Array(64);
  const hdv = new DataView(head.buffer);
  hdv.setFloat64(0, 0, true);
  hdv.setFloat64(8, 0, true);
  hdv.setFloat64(16, 100, true);
  hdv.setFloat64(24, 100, true);
  hdv.setFloat32(48, 1.0, true);
  hdv.setUint16(52, 4, true);
  hdv.setUint8(54, 1);
  hdv.setUint8(55, 0);
  hdv.setUint16(58, 3, true);

  const lay0 = new Uint8Array(XCF_LAY0_RECORD_BYTES);
  const layDv = new DataView(lay0.buffer);
  layDv.setUint32(32, lay0Off, true);
  layDv.setUint32(36, lay0Len, true);
  layDv.setUint32(40, 1, true);
  layDv.setUint16(44, 0, true);
  lay0[46] = 0;
  lay0[47] = LAYOUT_FLAG_ACTIVE;

  const laym = new Uint8Array(XCF_LAYM_RECORD_BYTES);
  const laymDv = new DataView(laym.buffer);
  laymDv.setBigUint64(0, 0x1fn, true);
  laymDv.setUint32(8, lay0GlobalOff, true);
  laymDv.setUint32(12, lay0GlobalLen, true);

  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const lyrDv = new DataView(lyr.buffer);
  lyrDv.setUint32(0, lyr0Off, true);
  lyrDv.setUint32(4, lyr0Len, true);
  lyr[12] = 255;
  lyr[13] = 255;
  lyr[14] = 255;
  lyr[15] = 255;
  lyrDv.setUint16(16, 0, true);
  lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);

  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const linDv = new DataView(lin.buffer);
  linDv.setFloat32(0, 0, true);
  linDv.setFloat32(4, 0, true);
  linDv.setFloat32(8, 100, true);
  linDv.setFloat32(12, 50, true);
  lin[16] = 255;
  lin[17] = 255;
  lin[18] = 255;
  lin[19] = 255;
  linDv.setUint16(20, 0, true);
  linDv.setUint32(24, 1 & XCF_MAX_DRAW_ORDER, true);

  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', head);
  pushChunk(chunks, 'STR0', strPool);
  pushChunk(chunks, 'LAY0', lay0);
  pushChunk(chunks, 'LAYM', laym);
  pushChunk(chunks, 'LYR0', lyr);
  pushChunk(chunks, 'LIN0', lin);

  const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
  const raw = new Uint8Array(rawLen);
  let off = 0;
  for (const c of chunks) {
    raw.set(c, off);
    off += c.byteLength;
  }
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0);
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, (XCF_MODE_COMPACT & 0x0f) | (1 << 4), true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);
  const body = new Uint8Array(deflateSync(raw));
  const frame = new Uint8Array(XCF_HEADER_BYTES + body.byteLength);
  frame.set(hdr, 0);
  frame.set(body, XCF_HEADER_BYTES);
  return frame.buffer;
}

function makeHeadlessWebGL2Context(): WebGL2RenderingContext {
  const base: Record<string, unknown> = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    INVALID_INDEX: 0xffffffff,
    MAX_SAMPLES: 0x8d57,
    MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
    MAX_RENDERBUFFER_SIZE: 0x84e8,
    getParameter(p: number) {
      if (p === 0x8d57) return 4;
      if (p === 0x88ff) return 256;
      if (p === 0x84e8) return 4096;
      return 0;
    },
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    getUniformBlockIndex: () => 0,
    getUniformLocation: () => ({}),
    createShader: () => ({}),
    createProgram: () => ({}),
    createBuffer: () => ({}),
    createVertexArray: () => ({}),
    createFramebuffer: () => ({}),
    createRenderbuffer: () => ({}),
    createTexture: () => ({}),
    checkFramebufferStatus: () => 0x8cd5,
    isContextLost: () => false,
    getExtension: (name: string) =>
      name === 'WEBGL_lose_context' ? { loseContext: () => {} } : null,
  };
  return new Proxy(base, {
    get(target, prop: string) {
      if (prop in target) return target[prop];
      return () => {};
    },
  }) as unknown as WebGL2RenderingContext;
}

const MODEL_SPACE: MeasureSpaceDescriptor = {
  kind: 'model',
  spaceCode: -1,
  viewportId: null,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};

function makeFakeCanvasContext() {
  const drawnTexts: string[] = [];
  const fontsUsed: string[] = [];
  const ctx = {
    strokeStyle: '',
    fillStyle: '',
    lineWidth: 1,
    lineJoin: 'round',
    lineCap: 'round',
    globalAlpha: 1,
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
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
    rect: vi.fn(),
    roundRect: vi.fn(),
    stroke: vi.fn(),
    fill: vi.fn(),
    clip: vi.fn(),
    setLineDash: vi.fn(),
    measureText: vi.fn((txt: string) => ({ width: txt.length * 8 })),
    fillText: vi.fn((txt: string) => {
      drawnTexts.push(txt);
      fontsUsed.push(ctx.font);
    }),
  };
  const proxiedCtx = new Proxy(ctx as Record<string, unknown>, {
    get(target, prop: string) {
      if (prop in target) return target[prop];
      return vi.fn();
    },
  });
  const canvas = {
    width: 800,
    height: 600,
    getContext: vi.fn(() => proxiedCtx),
  } as unknown as HTMLCanvasElement;
  return { canvas, ctx: proxiedCtx, drawnTexts, fontsUsed };
}

describe('Phase 2A Measurement UX & Performance Hardening', () => {
  it('Slice 2: measure-overlay.ts delegates formatting to @xcad/sdk, caches theme token colors per theme, and uses font-sans with M1..Mn on callout pills', () => {
    const store = new MeasurementSessionStore();
    const sKey = 'doc-1:Model';
    const meta = { insUnits: 4, measurement: 1 };

    store.addItem(sKey, {
      kind: 'coordinate',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawX: 120,
      rawY: -45,
      wcs3d: [120, -45, 0],
      pointRte: [120, -45],
    });
    store.addItem(sKey, {
      kind: 'arc',
      mode: 'analytic',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 6389.03,
      rawRadius: 3871.3,
      rawChordLength: 5688.25,
      centralAngleDeg: 94.56,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: 1.65,
      pointsRte: [
        [100, 0],
        [0, 100],
      ],
    });

    const items = store.evaluateSession(sKey, meta);
    const coord = items[0]!;
    const arc = items[1]!;

    // Delegation to @xcad/sdk: coordinate has empty secondary (no duplicate 模型空间), arc uses plain Chinese labels
    expect(formatEvaluatedPrimary(coord)).toBe(coord.primaryFormatted);
    expect(formatEvaluatedSecondary(coord)).toBe('');
    expect(formatEvaluatedSecondary(arc)).toBe(arc.secondaryFormatted);
    expect(formatEvaluatedSecondary(arc)).toContain('半径 3871.30 mm');
    expect(formatEvaluatedSecondary(arc)).toContain('弦长 5688.25 mm');
    expect(formatEvaluatedSecondary(arc)).toContain('角度 94.56°');

    // Theme color cache + font-sans + M1..Mn prefix in drawMeasurementCalloutPill
    document.documentElement.setAttribute('data-theme', 'dark');
    document.documentElement.style.setProperty('--font-sans', 'Inter, sans-serif');
    document.documentElement.style.setProperty('--font-mono', 'JetBrains Mono, monospace');

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([-200, -200, 200, 200]);

    const spy = vi.spyOn(window, 'getComputedStyle');
    const { canvas, drawnTexts, fontsUsed } = makeFakeCanvasContext();

    drawMeasurementOverlay(canvas, cam, items, null, null, undefined, {
      dprOverride: 1,
      drawCalloutLabels: true,
    });
    const callsAfterFirstFrame = spy.mock.calls.length;

    // Second frame on same theme must NOT call getComputedStyle again
    drawMeasurementOverlay(canvas, cam, items, null, null, undefined, {
      dprOverride: 1,
      drawCalloutLabels: true,
    });
    expect(spy.mock.calls.length).toBe(callsAfterFirstFrame);

    // Theme switch invalidates cache and refreshes semantic token colors
    document.documentElement.setAttribute('data-theme', 'light');
    drawMeasurementOverlay(canvas, cam, items, null, null, undefined, {
      dprOverride: 1,
      drawCalloutLabels: true,
    });
    expect(spy.mock.calls.length).toBeGreaterThan(callsAfterFirstFrame);

    // Callout pills use font-sans (not font-mono) and include M1..Mn prefix
    expect(drawnTexts[0]).toBe(`M1 ${coord.primaryFormatted}`);
    expect(drawnTexts[1]).toBe(`M2 ${arc.primaryFormatted}`);
    expect(fontsUsed[0]).toContain('Inter');
    expect(fontsUsed[0]).not.toContain('JetBrains Mono');

    spy.mockRestore();
  });

  it('Slice 3: MeasureToolSubPanel decouples 5-tool radiogroup from 6th scale disclosure toggle, commits scale only on Enter/blur, and offers conditional reset', async () => {
    const wrapper = mount(MeasureToolSubPanel, {
      props: {
        open: true,
        activeMode: 'coordinate',
        scaleDrawerOpen: false,
        calibrationFactor: 1,
        activeSpaceBadge: '模型空间',
        ledgerOpen: false,
        itemCount: 3,
      },
      attachTo: document.body,
    });

    const aside = wrapper.get('[data-testid="measure-tool-subpanel"]');
    expect(aside.attributes('aria-labelledby')).toBe('measure-subpanel-title');
    expect(wrapper.get('#measure-subpanel-title').text().trim()).toBe('测量');
    expect(wrapper.find('.xcad-scroller').exists()).toBe(true);

    // Sticky footer holds 测量台账 outside the scroller
    const ledgerToggle = wrapper.get('[data-testid="toggle-measure-ledger"]');
    expect(wrapper.get('.xcad-scroller').element.contains(ledgerToggle.element)).toBe(false);
    const footer = ledgerToggle.element.closest('.shrink-0.border-t.border-border');
    expect(footer).not.toBeNull();

    // Pure 5-tool radiogroup with roving tabindex and Arrow navigation
    const radioGroup = wrapper.get('[role="radiogroup"]');
    const radios = radioGroup.findAll('[role="radio"]');
    expect(radios).toHaveLength(5);
    expect(radios.map((r) => r.text().trim())).toEqual([
      '测量长度',
      '测量面积',
      '测量坐标',
      '测量弧长',
      '测量角度',
    ]);
    const coordBtn = wrapper.get('[data-testid="measure-mode-coordinate"]');
    expect(coordBtn.attributes('aria-checked')).toBe('true');
    expect(coordBtn.attributes('tabindex')).toBe('0');
    expect(wrapper.get('[data-testid="measure-mode-length"]').attributes('tabindex')).toBe('-1');

    // ArrowRight moves selection from coordinate -> arc
    await coordBtn.trigger('keydown', { key: 'ArrowRight' });
    expect(wrapper.emitted('update:activeMode')?.[0]).toEqual(['arc']);

    // 6th tile is a disclosure toggle (NOT role="radio"), fixed text 设置比例, no corner dot
    const scaleBtn = wrapper.get('[data-testid="measure-mode-scale"]');
    expect(scaleBtn.attributes('role')).toBeUndefined();
    expect(scaleBtn.attributes('aria-expanded')).toBe('false');
    expect(scaleBtn.attributes('aria-controls')).toBe('measure-scale-drawer');
    expect(scaleBtn.text().trim()).toBe('设置比例');
    expect(scaleBtn.find('.rounded-full').exists()).toBe(false);

    // Opening scale drawer MUST NOT steal active tool amber highlight or step hint
    const hintBefore = wrapper.get('[data-testid="measure-hint-text"]').text();
    await wrapper.setProps({ scaleDrawerOpen: true });
    expect(scaleBtn.attributes('aria-expanded')).toBe('true');
    expect(scaleBtn.classes()).toContain('border-outline');
    expect(scaleBtn.classes()).toContain('bg-surface-container');
    expect(scaleBtn.classes()).not.toContain('bg-focus-accent-surface');
    expect(coordBtn.attributes('aria-checked')).toBe('true');
    expect(coordBtn.classes()).toContain('border-focus-accent-border');
    expect(coordBtn.classes()).toContain('bg-focus-accent-surface');
    expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(hintBefore);

    // Scale drawer has id="measure-scale-drawer", text/decimal input, no reset at 1:1
    const drawer = wrapper.get('#measure-scale-drawer');
    expect(drawer.attributes('data-testid')).toBe('measure-scale-drawer');
    const scaleInput = wrapper.get('[data-testid="measure-scale-input"]');
    expect(scaleInput.attributes('type')).toBe('text');
    expect(scaleInput.attributes('inputmode')).toBe('decimal');
    expect(wrapper.find('[data-testid="btn-measure-scale-reset"]').exists()).toBe(false);

    // Typing @input does NOT prematurely commit calibrationFactor
    await scaleInput.setValue('150');
    expect(wrapper.emitted('update:calibrationFactor')).toBeUndefined();

    // Pressing Enter commits valid positive factor
    await scaleInput.trigger('keydown', { key: 'Enter' });
    expect(wrapper.emitted('update:calibrationFactor')?.[0]).toEqual([150]);

    // Updating prop to 150 shows reset button; invalid input reverts on blur without emitting
    await wrapper.setProps({ calibrationFactor: 150 });
    const resetBtn = wrapper.get('[data-testid="btn-measure-scale-reset"]');
    expect(resetBtn.text().trim()).toBe('重置');

    await scaleInput.setValue('-5');
    expect(wrapper.emitted('update:calibrationFactor')).toHaveLength(1);
    await scaleInput.trigger('blur');
    await nextTick();
    expect(wrapper.emitted('update:calibrationFactor')).toHaveLength(1);
    expect((scaleInput.element as HTMLInputElement).value).toBe('150');

    // Valid edit commits on blur
    await scaleInput.setValue('200');
    expect(wrapper.emitted('update:calibrationFactor')).toHaveLength(1);
    await scaleInput.trigger('blur');
    expect(wrapper.emitted('update:calibrationFactor')?.[1]).toEqual([200]);

    // Clicking 重置 emits 1
    await resetBtn.trigger('click');
    expect(wrapper.emitted('update:calibrationFactor')?.[2]).toEqual([1]);

    wrapper.unmount();
  });

  it('Slice 4: ClearMeasurementsConfirmDialog renders native <dialog> with font-sans tabular-nums and emits cancel/confirm', async () => {
    const wrapper = mount(ClearMeasurementsConfirmDialog, {
      props: {
        open: true,
        layoutName: 'Model',
        measurementCount: 5,
      },
      attachTo: document.body,
    });

    const dialog = wrapper.get('[data-testid="clear-measurements-dialog"]');
    expect(dialog.element.tagName).toBe('DIALOG');
    expect(dialog.attributes('role')).toBeUndefined();
    expect(dialog.attributes('aria-modal')).toBeUndefined();
    expect(dialog.text()).toContain('Model');
    expect(dialog.text()).toContain('5');
    expect(dialog.find('.font-mono').exists()).toBe(false);

    const cancelBtn = wrapper.get('[data-testid="btn-cancel-clear-measurements"]');
    const confirmBtn = wrapper.get('[data-testid="btn-confirm-clear-measurements"]');
    expect(cancelBtn.text().trim()).toBe('取消');
    expect(confirmBtn.text().trim()).toBe('确认清空');

    // Native close with empty/cancel returnValue emits cancel
    (dialog.element as HTMLDialogElement).returnValue = 'cancel';
    await dialog.trigger('close');
    expect(wrapper.emitted('cancel')).toHaveLength(1);

    // Native close with 'confirm' returnValue emits confirm
    (dialog.element as HTMLDialogElement).returnValue = 'confirm';
    await dialog.trigger('close');
    expect(wrapper.emitted('confirm')).toHaveLength(1);

    wrapper.unmount();
  });

  it('Slice 5: MeasureLedgerPanel renders symmetric 2-col strip, per-row spaceScaleBadge, 1-metric-per-line without break-all, clipboard full copy, and isolates multi-viewport / cross-layout scales', async () => {
    const store = new MeasurementSessionStore();
    const meta = { insUnits: 4, measurement: 1 };
    const paperSpace: MeasureSpaceDescriptor = {
      kind: 'paper',
      spaceCode: 0,
      viewportId: 0,
      viewportScale: 1,
      linearScale: 1,
      isTilted3dProjection: false,
    };
    const vp1Space: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 1,
      viewportId: 1,
      viewportScale: 0.01,
      linearScale: 100,
      isTilted3dProjection: false,
    };
    const vp2Space: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 2,
      viewportId: 2,
      viewportScale: 0.02,
      linearScale: 50,
      isTilted3dProjection: false,
    };

    // Layout1 mixes paper, vp:1, vp:2 records; Model has its own length record
    const recLen = store.addItem('doc-1:Layout1', {
      kind: 'length',
      space: vp1Space,
      spaceKey: 'vp:1',
      rawLength: 100,
      rawDx: 60,
      rawDy: 80,
      angleDeg: 53.13,
      p0Rte: [0, 0],
      p1Rte: [60, 80],
      p0True: [0, 0],
      p1True: [60, 80],
    });
    const recCoord = store.addItem('doc-1:Layout1', {
      kind: 'coordinate',
      space: paperSpace,
      spaceKey: 'paper',
      rawX: -58051.09,
      rawY: -1238900.53,
      wcs3d: [-58051.09, -1238900.53, 0],
      pointRte: [-58051.09, -1238900.53],
    });
    const recVp2 = store.addItem('doc-1:Layout1', {
      kind: 'length',
      space: vp2Space,
      spaceKey: 'vp:2',
      rawLength: 50,
      rawDx: 50,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [50, 0],
      p0True: [0, 0],
      p1True: [50, 0],
    });
    const recModel = store.addItem('doc-1:Model', {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 200,
      rawDx: 200,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [200, 0],
      p0True: [0, 0],
      p1True: [200, 0],
    });

    const initialLayoutItems = store.evaluateSession('doc-1:Layout1', meta);
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const wrapper = mount(MeasureLedgerPanel, {
      props: {
        open: true,
        items: initialLayoutItems,
        selectedId: recLen.id,
        displayUnit: 'mm',
        precision: 2,
      },
      attachTo: document.body,
    });

    // Symmetric 2-col top strip without 3rd scale button or top equivalents block
    const strip = wrapper.get('[data-testid="measure-ledger-settings-strip"]');
    expect(strip.classes()).toContain('grid-cols-2');
    expect(strip.classes()).not.toContain('grid-cols-3');
    expect(wrapper.find('[data-testid="btn-measure-calibration"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-unit-equivalents"]').exists()).toBe(false);

    // Selected row uses bg-focus-accent-surface & aria-current="true"
    const row1 = wrapper.get(`[data-testid="measure-ledger-item-${recLen.id}"]`);
    expect(row1.classes()).toContain('bg-focus-accent-surface');
    expect(row1.attributes('aria-current')).toBe('true');

    // Row 1 (length): 1 primary line + 3 individual secondary lines, zero break-all, spaceScaleBadge in header
    expect(row1.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe('视口 #1 · 1:100');
    expect(row1.findAll('[data-testid="measure-ledger-primary-line"]').map((el) => el.text().trim())).toEqual([
      '100.00 mm',
    ]);
    expect(row1.findAll('[data-testid="measure-ledger-secondary-line"]').map((el) => el.text().trim())).toEqual([
      'ΔX 60.00 mm',
      'ΔY 80.00 mm',
      '角度 53.13°',
    ]);
    expect(row1.html()).not.toContain('break-all');

    // Row 2 (coordinate): 2 primary lines (X and Y separately), 0 secondary lines (no 3rd duplicate 模型空间/图纸空间)
    const row2 = wrapper.get(`[data-testid="measure-ledger-item-${recCoord.id}"]`);
    expect(row2.attributes('aria-current')).toBeUndefined();
    expect(row2.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe('图纸空间 · 1:1');
    expect(row2.findAll('[data-testid="measure-ledger-primary-line"]').map((el) => el.text().trim())).toEqual([
      'X -58051.09 mm',
      'Y -1238900.53 mm',
    ]);
    expect(row2.findAll('[data-testid="measure-ledger-secondary-line"]')).toHaveLength(0);

    // Copy button writes full formatMeasurementCopyText(item, index + 1)
    await wrapper.get(`[data-testid="btn-measure-copy-${recLen.id}"]`).trigger('click');
    expect(writeText).toHaveBeenCalledWith(formatMeasurementCopyText(initialLayoutItems[0]!, 1));

    // Scale vp:1 by 2x -> ONLY vp:1 row recalculates; paper, vp:2, and Model layout stay untouched!
    store.setCalibrationFactor('doc-1:Layout1', 'vp:1', 2, '1:2');
    const updatedLayoutItems = store.evaluateSession('doc-1:Layout1', meta);
    await wrapper.setProps({ items: updatedLayoutItems });
    expect(row1.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe('视口 #1 · 1:200');
    expect(row1.findAll('[data-testid="measure-ledger-primary-line"]')[0]!.text().trim()).toBe('200.00 mm');
    // Angle stays invariant under linear scaling
    expect(row1.findAll('[data-testid="measure-ledger-secondary-line"]')[2]!.text().trim()).toBe('角度 53.13°');
    // paper & vp:2 rows untouched
    expect(row2.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe('图纸空间 · 1:1');
    const row3 = wrapper.get(`[data-testid="measure-ledger-item-${recVp2.id}"]`);
    expect(row3.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe('视口 #2 · 1:50');
    expect(row3.findAll('[data-testid="measure-ledger-primary-line"]')[0]!.text().trim()).toBe('50.00 mm');
    // Cross-layout Model record strictly isolated
    const modelItems = store.evaluateSession('doc-1:Model', meta);
    expect(modelItems[0]!.record.id).toBe(recModel.id);
    expect(modelItems[0]!.primaryFormatted).toBe('200.00 mm');
    expect(modelItems[0]!.spaceScaleBadge).toBe('模型空间 · 1:1');

    wrapper.unmount();
  });

  it('Slice 6: MeasureSelectionCapsule shows amber M# index, copies full text with 已复制 feedback, and emits delete', async () => {
    const store = new MeasurementSessionStore();
    store.addItem('doc-1:Model', {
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
    const item = store.evaluateSession('doc-1:Model', { insUnits: 4, measurement: 1 })[0]!;
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const wrapper = mount(MeasureSelectionCapsule, {
      props: {
        open: true,
        item,
        index1Based: 3,
        leftPx: 300,
        topPx: 200,
      },
    });

    const idxEl = wrapper.get('[data-testid="measure-capsule-index"]');
    expect(idxEl.text().trim()).toBe('M3');
    expect(idxEl.classes()).toContain('text-focus-accent');
    expect(wrapper.get('[data-testid="measure-capsule-label"]').text().trim()).toBe('长度');

    const copyBtn = wrapper.get('[data-testid="btn-measure-capsule-copy"]');
    expect(copyBtn.text()).toContain('复制');
    await copyBtn.trigger('click');
    await nextTick();
    expect(wrapper.emitted('copy')?.[0]).toEqual([item]);
    expect(writeText).toHaveBeenCalledWith(formatMeasurementCopyText(item, 3));
    expect(copyBtn.text()).toContain('已复制');

    await wrapper.get('[data-testid="btn-measure-capsule-delete"]').trigger('click');
    expect(wrapper.emitted('delete')?.[0]).toEqual([item.record.id]);

    // When index1Based is 0/omitted, M# index badge is hidden
    await wrapper.setProps({ index1Based: 0 });
    expect(wrapper.find('[data-testid="measure-capsule-index"]').exists()).toBe(false);

    // Rejected clipboard write MUST NOT display 已复制 feedback
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn(async () => Promise.reject(new Error('denied'))) },
    });
    await wrapper.setProps({ index1Based: 1 });
    await copyBtn.trigger('click');
    await nextTick();
    expect(copyBtn.text()).toContain('复制');
    expect(copyBtn.text()).not.toContain('已复制');

    // Missing clipboard API MUST NOT display 已复制 feedback
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: undefined,
    });
    await copyBtn.trigger('click');
    await nextTick();
    expect(copyBtn.text()).toContain('复制');
    expect(copyBtn.text()).not.toContain('已复制');

    // Stale async clipboard resolution after item changes MUST NOT mark the new item as 已复制
    let resolveDelayed!: () => void;
    const delayedWrite = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveDelayed = resolve;
        }),
    );
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: delayedWrite },
    });
    const item2 = {
      ...item,
      record: { ...item.record, id: 'm-other' },
    };
    await copyBtn.trigger('click');
    await wrapper.setProps({ item: item2 });
    resolveDelayed();
    await nextTick();
    await Promise.resolve();
    expect(copyBtn.text()).toContain('复制');
    expect(copyBtn.text()).not.toContain('已复制');

    wrapper.unmount();
  });

  it('Slice 7: MeasureCanvasOverlay renders M1..Mn amber callouts, edge-clamps by half-width, isolates pointercancel/blur, supports keyboard a11y, and binds Esc + Select on TwoPointScalePopover', async () => {
    const store = new MeasurementSessionStore();
    const rec = store.addItem('doc-1:Model', {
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
      calloutOffsetPx: [-500, 0], // Far left edge to test half-width clamping
    });
    const items = store.evaluateSession('doc-1:Model', { insUnits: 4, measurement: 1 });
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 100]);

    const wrapper = mount(MeasureCanvasOverlay, {
      props: {
        camera: cam,
        cameraVersion: 1,
        items,
        selectedId: rec.id,
        draft: {
          tool: 'coordinate',
          areaMode: 'polygon',
          angleMode: 'three-point',
          pointsRte: [],
          firstLineRte: null,
          cursorRte: [50, 50],
          livePreviewText: 'X 50.00 mm · Y 50.00 mm',
          twoPointCalActive: false,
          twoPointCalPointsRte: [],
        },
        twoPointPopover: {
          referenceId: 1,
          anchorRte: [50, 50],
          rawLength: 100,
          currentDisplayLengthText: '100.00 mm',
          defaultUnit: 'mm',
          spaceBadge: '模型空间',
        },
      },
      attachTo: document.body,
    });

    const pill = wrapper.get(`[data-testid="measure-callout-${rec.id}"]`);
    // Amber M1 index prefix + unified border-focus-accent-border + touch-none + keyboard a11y attributes
    const idxEl = pill.get('[data-testid="measure-callout-index"]');
    expect(idxEl.text().trim()).toBe('M1');
    expect(idxEl.classes()).toContain('text-focus-accent');
    expect(pill.classes()).toContain('border-focus-accent-border');
    expect(pill.classes()).not.toContain('border-status-warning');
    expect(pill.classes()).toContain('touch-none');
    expect(pill.attributes('tabindex')).toBe('0');
    expect(pill.attributes('role')).toBe('button');
    expect(pill.attributes('aria-pressed')).toBe('true');
    expect(pill.attributes('aria-label')).toContain('M1');

    // Draft readout also uses unified border-focus-accent-border
    const draftBox = wrapper.get('[data-testid="measure-draft-readout"]');
    expect(draftBox.classes()).toContain('border-focus-accent-border');
    expect(draftBox.classes()).not.toContain('border-status-warning');

    // Half-width clamping keeps centered card (>= 88 + 12 = 100px) inside left canvas edge
    const leftMatch = (pill.attributes('style') ?? '').match(/left:\s*([\d.]+)px/);
    expect(leftMatch).not.toBeNull();
    expect(Number(leftMatch![1])).toBeGreaterThanOrEqual(100);

    // pointercancel and window blur cancel drag WITHOUT misfiring select
    await pill.trigger('pointerdown', { button: 0, pointerId: 7, clientX: 120, clientY: 120 });
    window.dispatchEvent(new PointerEvent('pointercancel', { pointerId: 7 }));
    expect(wrapper.emitted('select')).toBeUndefined();

    await pill.trigger('pointerdown', { button: 0, pointerId: 8, clientX: 120, clientY: 120 });
    window.dispatchEvent(new Event('blur'));
    expect(wrapper.emitted('select')).toBeUndefined();

    // Keyboard Enter/Space select, ArrowRight nudges offset, Delete emits remove
    await pill.trigger('keydown', { key: 'Enter' });
    expect(wrapper.emitted('select')?.[0]).toEqual([rec.id]);
    await pill.trigger('keydown', { key: ' ' });
    expect(wrapper.emitted('select')?.[1]).toEqual([rec.id]);
    await pill.trigger('keydown', { key: 'ArrowRight' });
    expect(wrapper.emitted('update:calloutOffset')?.[0]?.[0]).toBe(rec.id);
    expect(wrapper.emitted('update:calloutOffset')?.[0]?.[1]).toEqual([-496, 0]);
    await pill.trigger('keydown', { key: 'Delete' });
    expect(wrapper.emitted('remove')?.[0]).toEqual([rec.id]);

    // TwoPointScalePopover binds Esc on its container and uses unified <Select> with bg-surface-container
    const unitSelect = wrapper.get('[data-testid="two-point-scale-unit"]');
    expect(unitSelect.classes()).toContain('bg-surface-container');
    await wrapper.get('[data-testid="two-point-scale-popover"]').trigger('keydown', { key: 'Escape' });
    expect(wrapper.emitted('cancelTwoPointScale')).toHaveLength(1);

    wrapper.unmount();
  });

  it('Slice 8: App.vue wires ClearMeasurementsConfirmDialog on ledger clear, preserves active tool highlight/hint when toggling 设置比例, live coordinate preview, same-space scale recalculation across callouts & ledger, and Ctrl+C with editable/selection guards', async () => {
    const xcfBuf = await buildMinimalCompactXcf();
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    const { ctx: fake2d } = makeFakeCanvasContext();
    HTMLCanvasElement.prototype.getContext = function (type: string) {
      if (type === 'webgl2') return makeHeadlessWebGL2Context() as unknown as CanvasRenderingContext2D;
      if (type === '2d') return fake2d as unknown as CanvasRenderingContext2D;
      return null;
    } as unknown as typeof HTMLCanvasElement.prototype.getContext;

    const client = new XCadClient({
      baseUrl: 'http://stub.local',
      fetchImpl: async (input, init) => {
        const url = String(input);
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(xcfBuf), { status: 200 });
        }
        const stub = handleStubDrawingFetch(input, init);
        if (stub) return stub;
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', service: 'xcad-server', xcfVersion: 1, engine: 'stub' }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response('Not Found', { status: 404 });
      },
    });
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    try {
      await openStubDrawingInApp(wrapper);
      const canvas = wrapper.get('[data-testid="cad-canvas"]');
      const canvasEl = canvas.element as HTMLCanvasElement;
      Object.defineProperty(canvasEl, 'clientWidth', { configurable: true, value: 800 });
      Object.defineProperty(canvasEl, 'clientHeight', { configurable: true, value: 600 });
      canvasEl.getBoundingClientRect = () =>
        ({
          left: 0,
          top: 0,
          width: 800,
          height: 600,
          right: 800,
          bottom: 600,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect;

      // Enter measure mode -> switch to coordinate -> toggle 设置比例 open
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await nextTick();
      await wrapper.get('[data-testid="measure-mode-coordinate"]').trigger('click');
      await nextTick();
      const coordHint = wrapper.get('[data-testid="measure-hint-text"]').text();
      expect(coordHint).toContain('坐标系');

      await wrapper.get('[data-testid="measure-mode-scale"]').trigger('click');
      await nextTick();
      expect(wrapper.get('[data-testid="measure-mode-coordinate"]').attributes('aria-checked')).toBe('true');
      expect(wrapper.get('[data-testid="measure-mode-scale"]').attributes('aria-expanded')).toBe('true');
      // Active tool step hint MUST NOT be stolen by scale drawer
      expect(wrapper.get('[data-testid="measure-hint-text"]').text()).toBe(coordHint);

      // Open ledger -> no MeasureCalibrationDialog, ClearMeasurementsConfirmDialog closed
      await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
      await nextTick();
      expect(wrapper.find('[data-testid="measure-calibration-dialog"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="clear-measurements-dialog"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="clear-measurements-dialog"]').attributes('open')).toBeUndefined();

      // Commit scale 150 on Enter (not on @input)
      const scaleInput = wrapper.get('[data-testid="measure-scale-input"]');
      await scaleInput.setValue('150');
      await nextTick();
      expect(wrapper.find('[data-testid="btn-measure-scale-reset"]').exists()).toBe(false);
      await scaleInput.trigger('keydown', { key: 'Enter' });
      await nextTick();
      expect(wrapper.find('[data-testid="btn-measure-scale-reset"]').exists()).toBe(true);

      // Move pointer in coordinate mode -> live coordinate preview (X ... · Y ...) renders!
      canvasEl.dispatchEvent(
        new PointerEvent('pointermove', { clientX: 240, clientY: 200, bubbles: true }),
      );
      await vi.waitFor(() => {
        const draftEl = wrapper.find('[data-testid="measure-draft-readout"]');
        expect(draftEl.exists()).toBe(true);
        expect(draftEl.text()).toMatch(/X .* · Y /);
      });

      // Moving pointer off canvas (pointerleave) immediately hides coordinate draft readout instead of freezing it
      await canvas.trigger('pointerleave');
      await nextTick();
      expect(wrapper.find('[data-testid="measure-draft-readout"]').exists()).toBe(false);

      // Re-entering canvas restores live preview, and pointercancel clears it cleanly
      canvasEl.dispatchEvent(
        new PointerEvent('pointermove', { clientX: 240, clientY: 200, bubbles: true }),
      );
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="measure-draft-readout"]').exists()).toBe(true);
      });
      canvasEl.dispatchEvent(new PointerEvent('pointercancel', { pointerId: 1, bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="measure-draft-readout"]').exists()).toBe(false);

      // Click canvas to create a coordinate measurement -> callout & ledger sync at 1:150
      await canvas.trigger('click', { button: 0, clientX: 240, clientY: 200 });
      await nextTick();
      const rows = wrapper.findAll('[data-testid^="measure-ledger-item-"]');
      expect(rows).toHaveLength(1);
      expect(rows[0]!.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe(
        '模型空间 · 1:150',
      );
      const primaryLines = rows[0]!.findAll('[data-testid="measure-ledger-primary-line"]');
      expect(primaryLines).toHaveLength(2);
      expect(primaryLines[0]!.text()).toContain('X ');
      expect(primaryLines[1]!.text()).toContain('Y ');
      expect(rows[0]!.findAll('[data-testid="measure-ledger-secondary-line"]')).toHaveLength(0);

      // Reset scale back to 1:1 -> BOTH callout and ledger recalculate synchronously
      const primaryAt150 = wrapper.get('[data-testid="measure-callout-primary"]').text();
      await wrapper.get('[data-testid="btn-measure-scale-reset"]').trigger('click');
      await nextTick();
      expect(rows[0]!.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe(
        '模型空间 · 1:1',
      );
      expect(wrapper.get('[data-testid="measure-callout-primary"]').text()).not.toBe(primaryAt150);

      // Select callout -> MeasureSelectionCapsule shows M1 + 复制 + 删除; Ctrl+C copies full text
      const writeText = vi.fn(async (_text: string) => {});
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText },
      });
      const callout = wrapper.get('[data-testid^="measure-callout-"]');
      expect(callout.get('[data-testid="measure-callout-index"]').text().trim()).toBe('M1');
      await callout.trigger('keydown', { key: 'Enter' });
      await nextTick();
      expect(wrapper.get('[data-testid="measure-capsule-index"]').text().trim()).toBe('M1');
      expect(wrapper.find('[data-testid="btn-measure-capsule-copy"]').exists()).toBe(true);

      // Ctrl+C copies full text when no editable target & no text selection
      const ctrlC = new KeyboardEvent('keydown', { key: 'c', ctrlKey: true, cancelable: true });
      window.dispatchEvent(ctrlC);
      await nextTick();
      expect(ctrlC.defaultPrevented).toBe(true);
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toMatch(/^M1 坐标 X .* · Y /);

      // Ctrl+C inside editable input is NOT hijacked
      const tempInput = document.createElement('input');
      document.body.appendChild(tempInput);
      tempInput.focus();
      const inputCtrlC = new KeyboardEvent('keydown', {
        key: 'c',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      tempInput.dispatchEvent(inputCtrlC);
      expect(inputCtrlC.defaultPrevented).toBe(false);
      expect(writeText).toHaveBeenCalledTimes(1);
      tempInput.remove();

      // Clicking 清空 opens ClearMeasurementsConfirmDialog; Cancel preserves row; Confirm clears all
      await wrapper.get('[data-testid="btn-measure-clear-all"]').trigger('click');
      await nextTick();
      const clearDlg = wrapper.get('[data-testid="clear-measurements-dialog"]');
      expect((clearDlg.element as HTMLDialogElement).hasAttribute('open')).toBe(true);

      await wrapper.get('[data-testid="btn-cancel-clear-measurements"]').trigger('click');
      await nextTick();
      expect(wrapper.findAll('[data-testid^="measure-ledger-item-"]')).toHaveLength(1);

      await wrapper.get('[data-testid="btn-measure-clear-all"]').trigger('click');
      await nextTick();
      await wrapper.get('[data-testid="btn-confirm-clear-measurements"]').trigger('click');
      await nextTick();
      expect(wrapper.findAll('[data-testid^="measure-ledger-item-"]')).toHaveLength(0);
    } finally {
      wrapper.unmount();
      client.dispose();
      HTMLCanvasElement.prototype.getContext = origGetContext;
    }
  });
});
