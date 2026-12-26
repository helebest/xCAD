import { deflateSync } from 'node:zlib';
import * as RemixIcons from '@remixicon/vue';
import { mount } from '@vue/test-utils';
import {
  REMIX_ICON_PATHS,
  SDK_ICON_REMIX_COMPONENTS,
  XCadSDK,
  type AnnotationItem,
  type EvaluatedMeasurement,
  type LayoutDto,
  type ViewerLayerState,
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
import { afterEach, describe, expect, it } from 'vitest';
import type { Component } from 'vue';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import AppTopbar from './components/AppTopbar.vue';
import CanvasContextMenu from './components/CanvasContextMenu.vue';
import LayerPanel from './components/LayerPanel.vue';
import LayoutPanel from './components/LayoutPanel.vue';
import MarkupSelectionCapsule from './components/MarkupSelectionCapsule.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import MeasureSelectionCapsule from './components/MeasureSelectionCapsule.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';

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
  const [lyr1Off, lyr1Len] = pushStr('HIDDEN_LYR');
  const [lay0Off, lay0Len] = pushStr('Model');
  const [lay0GlobalOff, lay0GlobalLen] = pushStr('*Model_Space');
  const [lay1Off, lay1Len] = pushStr('Layout1');
  const [lay1GlobalOff, lay1GlobalLen] = pushStr('*Paper_Space');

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

  const lay0 = new Uint8Array(2 * XCF_LAY0_RECORD_BYTES);
  const layDv = new DataView(lay0.buffer);
  layDv.setUint32(32, lay0Off, true);
  layDv.setUint32(36, lay0Len, true);
  layDv.setUint32(40, 1, true);
  layDv.setUint16(44, 0, true);
  lay0[46] = 0;
  lay0[47] = LAYOUT_FLAG_ACTIVE;

  const l1 = XCF_LAY0_RECORD_BYTES;
  layDv.setUint32(l1 + 32, lay1Off, true);
  layDv.setUint32(l1 + 36, lay1Len, true);
  layDv.setUint32(l1 + 40, 1, true);
  layDv.setUint16(l1 + 44, 1, true);
  lay0[l1 + 46] = 1;
  lay0[l1 + 47] = 0;

  const laym = new Uint8Array(2 * XCF_LAYM_RECORD_BYTES);
  const laymDv = new DataView(laym.buffer);
  laymDv.setBigUint64(0, 0x1fn, true);
  laymDv.setUint32(8, lay0GlobalOff, true);
  laymDv.setUint32(12, lay0GlobalLen, true);
  laymDv.setBigUint64(16, 0x2an, true);
  laymDv.setUint32(24, lay1GlobalOff, true);
  laymDv.setUint32(28, lay1GlobalLen, true);

  const lyr = new Uint8Array(2 * XCF_LYR0_RECORD_BYTES);
  const lyrDv = new DataView(lyr.buffer);
  lyrDv.setUint32(0, lyr0Off, true);
  lyrDv.setUint32(4, lyr0Len, true);
  lyr[12] = 255;
  lyr[13] = 255;
  lyr[14] = 255;
  lyr[15] = 255;
  lyrDv.setUint16(16, 0, true);
  lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);

  const b1 = XCF_LYR0_RECORD_BYTES;
  lyrDv.setUint32(b1, lyr1Off, true);
  lyrDv.setUint32(b1 + 4, lyr1Len, true);
  lyr[b1 + 12] = 255;
  lyr[b1 + 13] = 0;
  lyr[b1 + 14] = 0;
  lyr[b1 + 15] = 255;
  lyrDv.setUint16(b1 + 16, 1, true);
  lyrDv.setUint16(b1 + 18, 0, true); // hidden layer for eyeOff check

  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const linDv = new DataView(lin.buffer);
  linDv.setFloat32(0, 0, true);
  linDv.setFloat32(4, 0, true);
  linDv.setFloat32(8, 80, true);
  linDv.setFloat32(12, 40, true);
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
    ARRAY_BUFFER: 0x8892,
    UNIFORM_BUFFER: 0x8a11,
    STATIC_DRAW: 0x88e4,
    DYNAMIC_DRAW: 0x88e8,
    FLOAT: 0x1406,
    UNSIGNED_BYTE: 0x1401,
    UNSIGNED_INT: 0x1405,
    FRAMEBUFFER: 0x8d40,
    READ_FRAMEBUFFER: 0x8ca8,
    DRAW_FRAMEBUFFER: 0x8ca9,
    RENDERBUFFER: 0x8d41,
    RGBA8: 0x8058,
    RGBA: 0x1908,
    DEPTH24_STENCIL8: 0x88f0,
    COLOR_ATTACHMENT0: 0x8ce0,
    DEPTH_STENCIL_ATTACHMENT: 0x821a,
    TEXTURE_2D: 0x0de1,
    TEXTURE_2D_ARRAY: 0x8c1a,
    TEXTURE0: 0x84c0,
    UNPACK_ALIGNMENT: 0x0cf5,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    NEAREST: 0x2600,
    CLAMP_TO_EDGE: 0x812f,
    R8: 0x8229,
    RED: 0x1903,
    SCISSOR_TEST: 0x0c11,
    STENCIL_TEST: 0x0b90,
    DEPTH_TEST: 0x0b71,
    BLEND: 0x0be2,
    LEQUAL: 0x0203,
    ALWAYS: 0x0207,
    EQUAL: 0x0202,
    KEEP: 0x1e00,
    INVERT: 0x150a,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    ONE: 1,
    POINTS: 0x0000,
    LINES: 0x0001,
    TRIANGLES: 0x0004,
    TRIANGLE_FAN: 0x0006,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,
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

function makeHeadless2dContext(drawnRects: Array<[number, number, number, number]>) {
  const nop = () => {};
  const base: Record<string, unknown> = {
    strokeStyle: '#000',
    fillStyle: '#000',
    lineWidth: 1,
    globalAlpha: 1,
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
    save: nop,
    restore: nop,
    beginPath: nop,
    closePath: nop,
    moveTo: nop,
    lineTo: nop,
    arc: nop,
    ellipse: nop,
    stroke: nop,
    fill: nop,
    fillRect: nop,
    strokeRect: nop,
    fillText: nop,
    strokeText: nop,
    drawImage: nop,
    setLineDash: nop,
    clearRect: () => {
      drawnRects.length = 0;
    },
    measureText: (txt: string) => ({ width: txt.length * 7 }),
    rect: (x: number, y: number, w: number, h: number) => {
      drawnRects.push([x, y, w, h]);
    },
    roundRect: (x: number, y: number, w: number, h: number) => {
      drawnRects.push([x, y, w, h]);
    },
  };
  return new Proxy(base, {
    get(target, prop: string) {
      if (prop in target) return target[prop];
      return nop;
    },
  });
}

function extractSvgPath(el: Element | null | undefined, label: string): string {
  expect(el, `missing element for slot "${label}"`).toBeTruthy();
  const svg = el!.tagName.toLowerCase() === 'svg' ? el! : el!.querySelector('svg');
  expect(svg, `missing <svg> inside slot "${label}"`).toBeTruthy();
  const paths = svg!.querySelectorAll('path');
  expect(paths.length, `expected exactly 1 <path> in slot "${label}"`).toBe(1);
  const d = paths[0]!.getAttribute('d') ?? '';
  expect(d.length, `empty path d in slot "${label}"`).toBeGreaterThan(0);
  return d;
}

describe('SDK <-> Web Icon & Left Rail Parity Gate', () => {
  const origGetContext = HTMLCanvasElement.prototype.getContext;
  const origFullscreenDesc = Object.getOwnPropertyDescriptor(document, 'fullscreenElement');
  const activeCleanups: Array<() => void> = [];

  afterEach(() => {
    while (activeCleanups.length > 0) {
      activeCleanups.pop()!();
    }
    HTMLCanvasElement.prototype.getContext = origGetContext;
    if (origFullscreenDesc) {
      Object.defineProperty(document, 'fullscreenElement', origFullscreenDesc);
    } else {
      delete (document as unknown as Record<string, unknown>).fullscreenElement;
    }
  });

  it('Layer 1: REMIX_ICON_PATHS matches @remixicon/vue@4.8.0 byte-for-byte with zero unmapped or orphan keys', () => {
    expect(SDK_ICON_REMIX_COMPONENTS).toBeDefined();

    const pathKeys = Object.keys(REMIX_ICON_PATHS).sort();
    const mapKeys = Object.keys(SDK_ICON_REMIX_COMPONENTS).sort();
    expect(pathKeys).toEqual(mapKeys);

    // Deprecated orphan icons from removed tools/save groups must be completely gone
    for (const orphan of ['collapseLeft', 'search', 'bookmark', 'save', 'camera']) {
      expect(REMIX_ICON_PATHS).not.toHaveProperty(orphan);
      expect(SDK_ICON_REMIX_COMPONENTS).not.toHaveProperty(orphan);
    }

    const iconsRegistry = RemixIcons as unknown as Record<string, Component | undefined>;
    for (const [iconKey, remixCompName] of Object.entries(SDK_ICON_REMIX_COMPONENTS)) {
      const comp = iconsRegistry[remixCompName];
      expect(comp, `unknown @remixicon/vue component "${remixCompName}" for key "${iconKey}"`).toBeTruthy();
      const wrapper = mount(comp!);
      try {
        const officialPath = extractSvgPath(wrapper.element, `${iconKey} (${remixCompName})`);
        expect(
          REMIX_ICON_PATHS[iconKey as keyof typeof REMIX_ICON_PATHS],
          `SVG path drift for "${iconKey}" vs ${remixCompName}`,
        ).toBe(officialPath);
      } finally {
        wrapper.unmount();
      }
    }
  });

  it('Layer 2: live DOM slot-to-icon mapping matches 1:1 across all shared @xcad/web and XCadSDK UI slots', async () => {
    const drawnRects: Array<[number, number, number, number]> = [];
    HTMLCanvasElement.prototype.getContext = function (type: string) {
      if (type === 'webgl2') return makeHeadlessWebGL2Context() as unknown as CanvasRenderingContext2D;
      if (type === '2d') return makeHeadless2dContext(drawnRects) as unknown as CanvasRenderingContext2D;
      return null;
    } as unknown as typeof HTMLCanvasElement.prototype.getContext;

    const host = document.createElement('div');
    host.style.width = '1024px';
    host.style.height = '768px';
    document.body.appendChild(host);
    activeCleanups.push(() => host.remove());

    const sdk = new XCadSDK({
      container: host,
      language: 'zh',
      disableWorker: true,
    });
    activeCleanups.push(() => sdk.destroy());

    const xcfBuf = await buildMinimalCompactXcf();
    await sdk.render(xcfBuf);

    const stage = sdk.getStageElement();
    const canvas = stage.querySelector<HTMLCanvasElement>('canvas.xcad-sdk-canvas')!;
    Object.defineProperty(canvas, 'clientWidth', { configurable: true, value: 1024 });
    Object.defineProperty(canvas, 'clientHeight', { configurable: true, value: 768 });
    canvas.getBoundingClientRect = () =>
      ({
        left: 0,
        top: 0,
        width: 1024,
        height: 768,
        right: 1024,
        bottom: 768,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;

    // 1. Left Rail shared 6 buttons + fullscreenExit + structural truth table
    const webRailDefault = mount(AppLeftToolRail, {
      props: { isFullscreen: false, activeTool: 'pan' },
    });
    const webRailFs = mount(AppLeftToolRail, {
      props: { isFullscreen: true, activeTool: 'pan' },
    });
    activeCleanups.push(() => {
      webRailDefault.unmount();
      webRailFs.unmount();
    });

    // Explicit structural check: XCadSDK left rail = 7 items (with 外观, 0 tools/save), @xcad/web = 8 items (with 查找 + 书签)
    const sdkRailEntries = Array.from(stage.querySelectorAll('[data-xcad-entry]')).map((el) =>
      el.getAttribute('data-xcad-entry'),
    );
    expect(sdkRailEntries).toEqual([
      'fullscreen',
      'fit',
      'zoomWindow',
      'pan',
      'measures',
      'annotations',
      'bgColor',
    ]);
    expect(stage.querySelector('[data-xcad-entry="bgColor"]')?.textContent?.trim()).toBe('外观');
    expect(stage.querySelectorAll('[data-xcad-group="tools"]')).toHaveLength(0);
    expect(stage.querySelectorAll('[data-xcad-group="save"]')).toHaveLength(0);

    const webRailButtons = webRailDefault.findAll('button[data-testid^="tool-"]');
    expect(webRailButtons.map((b) => b.attributes('data-testid'))).toEqual([
      'tool-fullscreen',
      'tool-fit',
      'tool-zoom-window',
      'tool-pan',
      'tool-measure',
      'tool-markup',
      'tool-search',
      'tool-bookmarks',
    ]);
    expect(webRailDefault.get('[data-testid="tool-search"]').text()).toContain('查找');
    expect(webRailDefault.get('[data-testid="tool-bookmarks"]').text()).toContain('书签');

    const sharedRailPairs: ReadonlyArray<[string, string]> = [
      ['tool-fullscreen', 'fullscreen'],
      ['tool-fit', 'fit'],
      ['tool-zoom-window', 'zoomWindow'],
      ['tool-pan', 'pan'],
      ['tool-measure', 'measures'],
      ['tool-markup', 'annotations'],
    ];
    for (const [webTestId, sdkEntry] of sharedRailPairs) {
      const webD = extractSvgPath(webRailDefault.get(`[data-testid="${webTestId}"]`).element, `web:${webTestId}`);
      const sdkD = extractSvgPath(stage.querySelector(`[data-xcad-entry="${sdkEntry}"]`), `sdk:${sdkEntry}`);
      expect(sdkD, `left rail slot mismatch: ${webTestId} vs ${sdkEntry}`).toBe(webD);
    }

    // fullscreenExit state parity
    Object.defineProperty(document, 'fullscreenElement', { configurable: true, value: stage });
    document.dispatchEvent(new Event('fullscreenchange'));
    expect(extractSvgPath(stage.querySelector('[data-xcad-entry="fullscreen"]'), 'sdk:fullscreenExit')).toBe(
      extractSvgPath(webRailFs.get('[data-testid="tool-fullscreen"]').element, 'web:fullscreenExit'),
    );
    Object.defineProperty(document, 'fullscreenElement', { configurable: true, value: null });
    document.dispatchEvent(new Event('fullscreenchange'));

    // 2. Canvas Context Menu (测量 / 批注)
    const webCtx = mount(CanvasContextMenu, {
      props: { open: true, x: 120, y: 120 },
    });
    activeCleanups.push(() => webCtx.unmount());
    canvas.dispatchEvent(new MouseEvent('contextmenu', { clientX: 200, clientY: 200, bubbles: true, cancelable: true }));
    expect(extractSvgPath(stage.querySelector('[data-xcad-ctx="measures"]'), 'sdk:ctx-measures')).toBe(
      extractSvgPath(webCtx.get('[data-testid="ctx-measure"]').element, 'web:ctx-measure'),
    );
    expect(extractSvgPath(stage.querySelector('[data-xcad-ctx="annotations"]'), 'sdk:ctx-annotations')).toBe(
      extractSvgPath(webCtx.get('[data-testid="ctx-markup"]').element, 'web:ctx-markup'),
    );
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));

    // 3. Measure Sub-Panel (header, close, 6 tools, info)
    const webMeasure = mount(MeasureToolSubPanel, {
      props: {
        open: true,
        activeMode: 'length',
        scaleDrawerOpen: false,
        calibrationFactor: 1,
        ledgerOpen: false,
        itemCount: 0,
      },
    });
    activeCleanups.push(() => webMeasure.unmount());
    stage.querySelector<HTMLButtonElement>('[data-xcad-entry="measures"]')!.click();
    const sdkMeasurePop = stage.querySelector('[data-xcad-popover="measures"]')!;
    expect(sdkMeasurePop).toBeTruthy();

    expect(extractSvgPath(sdkMeasurePop.querySelector('.xcad-sdk-popover-title-icon'), 'sdk:measure-header')).toBe(
      extractSvgPath(webMeasure.element.querySelector('h2')?.parentElement?.querySelector('svg'), 'web:measure-header'),
    );
    expect(extractSvgPath(sdkMeasurePop.querySelector('[data-xcad-popover-close="1"]'), 'sdk:measure-close')).toBe(
      extractSvgPath(webMeasure.get('[data-testid="btn-measure-subpanel-collapse"]').element, 'web:measure-close'),
    );
    const measureToolPairs: ReadonlyArray<[string, string]> = [
      ['measure-mode-length', 'length'],
      ['measure-mode-area', 'area'],
      ['measure-mode-coordinate', 'coordinate'],
      ['measure-mode-arc', 'arc'],
      ['measure-mode-angle', 'angle'],
      ['measure-mode-scale', 'setProportion'],
    ];
    for (const [webTestId, sdkTool] of measureToolPairs) {
      expect(
        extractSvgPath(sdkMeasurePop.querySelector(`[data-xcad-measure-tool="${sdkTool}"]`), `sdk:measure-${sdkTool}`),
        `measure tool mismatch: ${webTestId} vs ${sdkTool}`,
      ).toBe(extractSvgPath(webMeasure.get(`[data-testid="${webTestId}"]`).element, `web:${webTestId}`));
    }
    expect(extractSvgPath(sdkMeasurePop.querySelector('[data-xcad-measure-hint="1"]'), 'sdk:measure-info')).toBe(
      extractSvgPath(webMeasure.get('[data-testid="measure-hint-text"]').element.parentElement, 'web:measure-info'),
    );

    // 4. Markup Sub-Panel (header edit2, close, 11 tools, hide/show 2 states, 5 review shapes, info)
    const webMarkupVisible = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'rev-cloud-leader',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 0,
        stampPickerOpen: false,
        stampPreset: 'approved',
        stampCustomTitle: '',
        stampCustomAuthor: '',
        stampCustomDate: '',
      },
    });
    const webMarkupHidden = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'freehand',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: false,
        ledgerOpen: false,
        itemCount: 0,
        stampPickerOpen: false,
        stampPreset: 'approved',
        stampCustomTitle: '',
        stampCustomAuthor: '',
        stampCustomDate: '',
      },
    });
    activeCleanups.push(() => {
      webMarkupVisible.unmount();
      webMarkupHidden.unmount();
    });

    stage.querySelector<HTMLButtonElement>('[data-xcad-entry="annotations"]')!.click();
    // Switch to rev-cloud-leader so 5 review shape buttons mount in SDK DOM too
    stage.querySelector<HTMLButtonElement>('[data-xcad-ann-tool="rev-cloud-leader"]')!.click();
    const sdkAnnPop = stage.querySelector('[data-xcad-popover="annotations"]')!;
    expect(sdkAnnPop).toBeTruthy();

    expect(extractSvgPath(sdkAnnPop.querySelector('.xcad-sdk-popover-title-icon'), 'sdk:ann-header')).toBe(
      extractSvgPath(webMarkupVisible.element.querySelector('h2')?.parentElement?.querySelector('svg'), 'web:ann-header'),
    );
    expect(extractSvgPath(sdkAnnPop.querySelector('[data-xcad-popover-close="1"]'), 'sdk:ann-close')).toBe(
      extractSvgPath(webMarkupVisible.get('[data-testid="btn-markup-subpanel-collapse"]').element, 'web:ann-close'),
    );

    const markupTools = [
      'freehand',
      'arrow',
      'text',
      'rev-cloud-poly',
      'photo-pin',
      'leader-arrow',
      'line',
      'rect',
      'ellipse',
      'rev-cloud-leader',
      'stamp',
    ] as const;
    for (const kind of markupTools) {
      expect(
        extractSvgPath(sdkAnnPop.querySelector(`[data-xcad-ann-tool="${kind}"]`), `sdk:ann-${kind}`),
        `markup tool mismatch: ${kind}`,
      ).toBe(extractSvgPath(webMarkupVisible.get(`[data-testid="markup-tool-${kind}"]`).element, `web:ann-${kind}`));
    }

    // Hide/Show 2 states (markupsVisible = true -> eyeOff, markupsVisible = false -> eye)
    expect(extractSvgPath(sdkAnnPop.querySelector('[data-xcad-cmd="toggleVisibility"]'), 'sdk:ann-hide')).toBe(
      extractSvgPath(webMarkupVisible.get('[data-testid="btn-markup-toggle-visible"]').element, 'web:ann-hide'),
    );
    sdkAnnPop.querySelector<HTMLButtonElement>('[data-xcad-cmd="toggleVisibility"]')!.click();
    const sdkAnnPopAfterToggle = stage.querySelector('[data-xcad-popover="annotations"]')!;
    expect(extractSvgPath(sdkAnnPopAfterToggle.querySelector('[data-xcad-cmd="toggleVisibility"]'), 'sdk:ann-show')).toBe(
      extractSvgPath(webMarkupHidden.get('[data-testid="btn-markup-toggle-visible"]').element, 'web:ann-show'),
    );
    // Restore visibility so selection capsule can render later
    sdkAnnPopAfterToggle.querySelector<HTMLButtonElement>('[data-xcad-cmd="toggleVisibility"]')!.click();

    const sdkAnnPopReview = stage.querySelector('[data-xcad-popover="annotations"]')!;
    for (const shape of ['rect-cloud', 'freehand-cloud', 'rect', 'ellipse', 'circle'] as const) {
      expect(
        extractSvgPath(sdkAnnPopReview.querySelector(`[data-xcad-review-shape="${shape}"]`), `sdk:review-shape-${shape}`),
        `review shape mismatch: ${shape}`,
      ).toBe(extractSvgPath(webMarkupVisible.get(`[data-testid="review-shape-${shape}"]`).element, `web:review-shape-${shape}`));
    }

    expect(extractSvgPath(sdkAnnPopReview.querySelector('[data-xcad-ann-hint="1"]'), 'sdk:ann-info')).toBe(
      extractSvgPath(webMarkupVisible.get('[data-testid="markup-step-hint"]').element.parentElement, 'web:ann-info'),
    );

    // 5. Top-right 布局 / 图层 triggers + LayoutPanel (check, close) + LayerPanel (eye, eyeOff, close)
    const webTopbar = mount(AppTopbar, {
      props: {
        activeView: 'workbench',
        activeDrawingTitle: 'demo.dwg',
        showWorkbenchTools: true,
        authMode: 'open',
        userName: 'Tester',
        peerCount: 0,
        connectionState: 'disconnected',
      },
    });
    const layoutsFixture: LayoutDto[] = [
      {
        layoutId: '0',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 1,
        xcfRawLen: 64,
        xcfStoredLen: 64,
        etag: 'e0',
        xcfUrl: '/0.xcf',
      },
      {
        layoutId: '1',
        layoutIndex: 1,
        name: 'Layout1',
        isPaper: true,
        primCount: 0,
        xcfRawLen: 64,
        xcfStoredLen: 64,
        etag: 'e1',
        xcfUrl: '/1.xcf',
      },
    ];
    const webLayoutPanel = mount(LayoutPanel, {
      props: { open: true, layouts: layoutsFixture, activeLayoutId: '0' },
    });
    const layersFixture: ViewerLayerState[] = [
      {
        layerId: 0,
        name: '0',
        rgba: [255, 255, 255, 255],
        flags: 1,
        visible: true,
        isAci7: true,
        frozen: false,
        locked: false,
        plottable: true,
        defaultLwt01mm: 25,
        aciIndex: 7,
        runtimeVisible: true,
        primCount: 1,
      },
      {
        layerId: 1,
        name: 'HIDDEN_LYR',
        rgba: [255, 0, 0, 255],
        flags: 0,
        visible: false,
        isAci7: false,
        frozen: false,
        locked: false,
        plottable: true,
        defaultLwt01mm: 25,
        aciIndex: 1,
        runtimeVisible: false,
        primCount: 0,
      },
    ];
    const webLayerPanel = mount(LayerPanel, {
      props: { open: true, layers: layersFixture, theme: 'dark' },
    });
    activeCleanups.push(() => {
      webTopbar.unmount();
      webLayoutPanel.unmount();
      webLayerPanel.unmount();
    });

    expect(extractSvgPath(stage.querySelector('[data-xcad-capsule="layout"]'), 'sdk:cap-layout')).toBe(
      extractSvgPath(webTopbar.get('[data-testid="btn-layout-switcher"]').element, 'web:topbar-layout'),
    );
    expect(extractSvgPath(stage.querySelector('[data-xcad-capsule="layer"]'), 'sdk:cap-layer')).toBe(
      extractSvgPath(webTopbar.get('[data-testid="btn-layer-manager"]').element, 'web:topbar-layer'),
    );

    stage.querySelector<HTMLButtonElement>('[data-xcad-capsule="layout"]')!.click();
    const sdkLayoutPop = stage.querySelector('[data-xcad-popover="layout"]')!;
    expect(extractSvgPath(sdkLayoutPop.querySelector('.xcad-sdk-layout-check'), 'sdk:layout-check')).toBe(
      extractSvgPath(webLayoutPanel.get('[data-testid="layout-option-Model"]').element, 'web:layout-check'),
    );
    expect(extractSvgPath(sdkLayoutPop.querySelector('[data-xcad-popover-close="1"]'), 'sdk:layout-close')).toBe(
      extractSvgPath(webLayoutPanel.get('[data-testid="layouts-close"]').element, 'web:layout-close'),
    );

    stage.querySelector<HTMLButtonElement>('[data-xcad-capsule="layer"]')!.click();
    const sdkLayerPop = stage.querySelector('[data-xcad-popover="layer"]')!;
    expect(
      extractSvgPath(sdkLayerPop.querySelector('[data-xcad-layer-id="0"] .xcad-sdk-layer-eye'), 'sdk:layer-eye'),
    ).toBe(extractSvgPath(webLayerPanel.get('[data-testid="layer-toggle-0"]').element, 'web:layer-eye'));
    expect(
      extractSvgPath(sdkLayerPop.querySelector('[data-xcad-layer-id="1"] .xcad-sdk-layer-eye'), 'sdk:layer-eyeOff'),
    ).toBe(extractSvgPath(webLayerPanel.get('[data-testid="layer-toggle-HIDDEN_LYR"]').element, 'web:layer-eyeOff'));
    expect(extractSvgPath(sdkLayerPop.querySelector('[data-xcad-popover-close="1"]'), 'sdk:layer-close')).toBe(
      extractSvgPath(webLayerPanel.get('[data-testid="layers-close"]').element, 'web:layer-close'),
    );

    // 6. Selection Capsules: photo-pin 查看照片 (image2) + 删除 (deleteBin) & MeasureSelectionCapsule 删除 (deleteBin)
    const photoItem: AnnotationItem = {
      annotationId: 'ann-photo-1',
      docId: 'doc-1',
      createdRevId: 'rev-1',
      anchoredRevId: 'rev-1',
      layoutName: 'Model',
      kind: 'photo-pin',
      anchor: {
        mode: 'manual_wcs',
        entityHandleHex: '0000000000000000',
        viewportId: 0,
        entityGeomHash32: 0,
        entityBboxWcs: null,
        anchorWcs: [50, 50],
      },
      geometry: {
        params: [50, 50, 8],
      },
      style: {
        color: 'red',
        lineWidthPx: 2,
        opacity: 1,
        fontSizePx: 14,
        bordered: false,
      },
      contentText: '梁底',
      status: 'open',
      severity: 'info',
      assignee: '',
      authorSub: 'u-1',
      authorName: 'Tester',
      authorRole: 'reviewer',
      snapshotHashHex: null,
      itemRev: 1,
      createdAtMs: 1,
      updatedAtMs: 1,
      attachments: [{ imageUrl: 'data:image/png;base64,AAA=', caption: '现场' }],
    };
    const webMarkupCap = mount(MarkupSelectionCapsule, {
      props: { open: true, item: photoItem, leftPx: 100, topPx: 100, canDelete: true },
    });
    const measureFixture: EvaluatedMeasurement = {
      record: {
        id: 'm-1',
        sessionKey: 'doc-1:Model',
        kind: 'length',
        space: { kind: 'model', spaceCode: -1, viewportId: null, viewportScale: 1, linearScale: 1, isTilted3dProjection: false },
        spaceKey: 'model',
        calloutOffsetPx: [0, 0],
        createdAtMs: 1,
        rawLength: 10,
        rawDx: 10,
        rawDy: 0,
        angleDeg: 0,
        p0Rte: [0, 0],
        p1Rte: [10, 0],
        p0True: [0, 0],
        p1True: [10, 0],
      },
      unit: 'mm',
      areaUnit: 'mm²',
      precision: 2,
      calibrationFactor: 1,
      sourceMmPerUnit: 1,
      primaryValue: 10,
      primaryFormatted: '10.00 mm',
      primaryLines: ['10.00 mm'],
      secondaryFormatted: 'ΔX 10.00 mm · ΔY 0.00 mm · 角度 0.00°',
      secondaryLines: ['ΔX 10.00 mm', 'ΔY 0.00 mm', '角度 0.00°'],
      spaceBadge: 'Model',
      spaceScaleBadge: '模型空间 · 1:1',
      isTilted3dProjection: false,
      values: { length: 10, dx: 10, dy: 0, angleDeg: 0 },
    };
    const webMeasureCap = mount(MeasureSelectionCapsule, {
      props: { open: true, item: measureFixture, index1Based: 1, leftPx: 100, topPx: 100 },
    });
    activeCleanups.push(() => {
      webMarkupCap.unmount();
      webMeasureCap.unmount();
    });

    // Return to pan, load photo-pin into SDK, and select it to open MarkupSelectionCapsule
    stage.querySelector<HTMLButtonElement>('[data-xcad-entry="pan"]')!.click();
    sdk.annotations.show([
      {
        localId: 'sdk-photo-1',
        kind: 'photo-pin',
        layoutGlobalName: '*Model_Space',
        content: {
          kind: 'photo-pin',
          params: [50, 50, 8],
          attachments: [{ imageUrl: 'data:image/png;base64,AAA=', caption: '现场' }],
        },
      },
    ]);
    expect(sdk.annotations.select('sdk-photo-1')).toBe(true);
    expect(
      extractSvgPath(stage.querySelector('[data-xcad-ann-action="inspect"]'), 'sdk:cap-photo-inspect'),
    ).toBe(
      extractSvgPath(webMarkupCap.get('[data-testid="btn-selection-capsule-detail"]').element, 'web:cap-photo-inspect'),
    );
    expect(
      extractSvgPath(stage.querySelector('[data-xcad-ann-action="delete"]'), 'sdk:cap-ann-delete'),
    ).toBe(
      extractSvgPath(webMarkupCap.get('[data-testid="btn-selection-capsule-delete"]').element, 'web:cap-ann-delete'),
    );

    // Create a length measurement and click its callout card to open MeasureSelectionCapsule
    sdk.annotations.select(null);
    stage.querySelector<HTMLButtonElement>('[data-xcad-entry="measures"]')!.click();
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 200, clientY: 200, detail: 1, bubbles: true }));
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 400, clientY: 200, detail: 1, bubbles: true }));
    expect(drawnRects.length).toBeGreaterThanOrEqual(1);
    const [rx, ry] = drawnRects[drawnRects.length - 1]!;
    canvas.dispatchEvent(
      new PointerEvent('pointerdown', { button: 0, pointerId: 1, clientX: rx + 10, clientY: ry + 10, bubbles: true }),
    );
    window.dispatchEvent(
      new PointerEvent('pointerup', { button: 0, pointerId: 1, clientX: rx + 10, clientY: ry + 10, bubbles: true }),
    );
    expect(
      extractSvgPath(stage.querySelector('[data-xcad-measure-action="copy"]'), 'sdk:cap-measure-copy'),
    ).toBe(
      extractSvgPath(webMeasureCap.get('[data-testid="btn-measure-capsule-copy"]').element, 'web:cap-measure-copy'),
    );
    expect(
      extractSvgPath(stage.querySelector('[data-xcad-measure-action="delete"]'), 'sdk:cap-measure-delete'),
    ).toBe(
      extractSvgPath(webMeasureCap.get('[data-testid="btn-measure-capsule-delete"]').element, 'web:cap-measure-delete'),
    );
  });
});
