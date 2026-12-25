import { deflateSync } from 'node:zlib';
import { beforeAll, describe, expect, it, vi } from 'vitest';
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
  WasmMarkupEngine,
  computeXcfRawChecksumParts,
  ensureCoreInitialized,
} from 'xcad-wasm-worker';
import {
  MARKUP_KINDS,
  XCadSDK,
  buildMarkupParams,
  type XCadAnnotationChangeEvent,
  type XCadAnnotationEnvelope,
} from '../index.js';
import { REMIX_ICON_PATHS } from './icons.js';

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

async function buildGeodeticCompactXcf(
  originX = 512000,
  originY = 3450000,
  activeIndex: 0 | 1 = 0,
): Promise<ArrayBuffer> {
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
  const [lay1Off, lay1Len] = pushStr('布局1');
  const [lay1GlobalOff, lay1GlobalLen] = pushStr('*Paper_Space');

  const strPool = new Uint8Array(strLen);
  let sp = 0;
  for (const p of strParts) {
    strPool.set(p, sp);
    sp += p.byteLength;
  }

  const head = new Uint8Array(64);
  const hdv = new DataView(head.buffer);
  hdv.setFloat64(0, originX, true);
  hdv.setFloat64(8, originY, true);
  hdv.setFloat64(16, originX + 100, true);
  hdv.setFloat64(24, originY + 100, true);
  hdv.setFloat64(32, originX, true);
  hdv.setFloat64(40, originY, true);
  hdv.setFloat32(48, 1.0, true);
  hdv.setUint16(52, 4, true);
  hdv.setUint8(54, 1);
  hdv.setUint8(55, activeIndex === 1 ? 1 : 0);
  hdv.setUint16(58, 3, true);

  const lay0 = new Uint8Array(2 * XCF_LAY0_RECORD_BYTES);
  const layDv = new DataView(lay0.buffer);
  layDv.setUint32(32, lay0Off, true);
  layDv.setUint32(36, lay0Len, true);
  layDv.setUint32(40, 1, true);
  layDv.setUint16(44, 0, true);
  lay0[46] = 0;
  lay0[47] = activeIndex === 0 ? LAYOUT_FLAG_ACTIVE : 0;

  const l1 = XCF_LAY0_RECORD_BYTES;
  layDv.setUint32(l1 + 32, lay1Off, true);
  layDv.setUint32(l1 + 36, lay1Len, true);
  layDv.setUint32(l1 + 40, 1, true);
  layDv.setUint16(l1 + 44, 1, true);
  lay0[l1 + 46] = 1;
  lay0[l1 + 47] = activeIndex === 1 ? LAYOUT_FLAG_ACTIVE : 0;

  const laym = new Uint8Array(2 * XCF_LAYM_RECORD_BYTES);
  const laymDv = new DataView(laym.buffer);
  laymDv.setBigUint64(0, 0x1fn, true);
  laymDv.setUint32(8, lay0GlobalOff, true);
  laymDv.setUint32(12, lay0GlobalLen, true);
  laymDv.setBigUint64(16, 0x1a2bn, true);
  laymDv.setUint32(24, lay1GlobalOff, true);
  laymDv.setUint32(28, lay1GlobalLen, true);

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
  linDv.setFloat32(12, 100, true);
  linDv.setUint32(16, XCF_MAX_DRAW_ORDER, true);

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
  const compressed = new Uint8Array(deflateSync(raw));
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0);
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, XCF_MODE_COMPACT | (1 << 4), true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);
  const out = new Uint8Array(XCF_HEADER_BYTES + compressed.byteLength);
  out.set(hdr, 0);
  out.set(compressed, XCF_HEADER_BYTES);
  return out.buffer;
}

class MiniEl {
  tagName: string;
  id = '';
  className = '';
  textContent = '';
  value = '';
  type = '';
  placeholder = '';
  checked = false;
  accept = '';
  multiple = false;
  src = '';
  alt = '';
  title = '';
  width = 800;
  height = 600;
  clientWidth = 800;
  clientHeight = 600;
  isContentEditable = false;
  style: Record<string, string> = {};
  attrs = new Map<string, string>();
  children: MiniEl[] = [];
  parentNode: MiniEl | null = null;
  ownerDocument: MiniDoc;
  private listeners = new Map<string, Array<{ fn: (ev: unknown) => void; capture: boolean }>>();

  constructor(tag: string, doc: MiniDoc) {
    this.tagName = tag.toUpperCase();
    this.ownerDocument = doc;
  }

  get childElementCount(): number {
    return this.children.length;
  }

  classList = {
    add: (...cls: string[]) => {
      const set = new Set(this.className.split(/\s+/).filter(Boolean));
      for (const c of cls) set.add(c);
      this.className = Array.from(set).join(' ');
    },
    remove: (...cls: string[]) => {
      const set = new Set(this.className.split(/\s+/).filter(Boolean));
      for (const c of cls) set.delete(c);
      this.className = Array.from(set).join(' ');
    },
    toggle: (cls: string, force?: boolean) => {
      const set = new Set(this.className.split(/\s+/).filter(Boolean));
      const has = force !== undefined ? force : !set.has(cls);
      if (has) set.add(cls);
      else set.delete(cls);
      this.className = Array.from(set).join(' ');
      return has;
    },
    contains: (cls: string) => this.className.split(/\s+/).includes(cls),
  };

  setAttribute(k: string, v: string): void {
    this.attrs.set(k, v);
    if (k === 'id') this.id = v;
  }

  getAttribute(k: string): string | null {
    return this.attrs.get(k) ?? null;
  }

  appendChild(child: MiniEl): MiniEl {
    if (child.parentNode) child.remove();
    child.parentNode = this;
    this.children.push(child);
    return child;
  }

  remove(): void {
    if (!this.parentNode) return;
    const idx = this.parentNode.children.indexOf(this);
    if (idx >= 0) this.parentNode.children.splice(idx, 1);
    this.parentNode = null;
  }

  focus(): void {
    this.ownerDocument.activeElement = this;
  }

  getRootNode(): MiniDoc {
    return this.ownerDocument;
  }

  getBoundingClientRect(): DOMRect {
    return {
      left: 0,
      top: 0,
      right: this.clientWidth,
      bottom: this.clientHeight,
      width: this.clientWidth,
      height: this.clientHeight,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect;
  }

  getContext(type: string): unknown {
    if (type === 'webgl2') {
      return makeHeadlessWebGL2Context();
    }
    if (type === '2d') {
      return {
        clearRect: () => {},
        save: () => {},
        restore: () => {},
        beginPath: () => {},
        moveTo: () => {},
        lineTo: () => {},
        closePath: () => {},
        stroke: () => {},
        fill: () => {},
        arc: () => {},
        fillRect: () => {},
        strokeRect: () => {},
        fillText: () => {},
        drawImage: () => {},
        setLineDash: () => {},
        strokeStyle: '',
        fillStyle: '',
        lineWidth: 1,
        globalAlpha: 1,
        font: '',
        textAlign: 'left',
        textBaseline: 'alphabetic',
      };
    }
    return null;
  }

  toDataURL(): string {
    return 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
  }

  addEventListener(type: string, fn: (ev: unknown) => void, opts?: boolean | AddEventListenerOptions): void {
    const capture = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
    const list = this.listeners.get(type) ?? [];
    list.push({ fn, capture });
    this.listeners.set(type, list);
  }

  removeEventListener(type: string, fn: (ev: unknown) => void, opts?: boolean | EventListenerOptions): void {
    const capture = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
    const list = this.listeners.get(type);
    if (!list) return;
    const idx = list.findIndex((e) => e.fn === fn && e.capture === capture);
    if (idx >= 0) list.splice(idx, 1);
  }

  dispatchEvent(type: string, ev: Record<string, unknown> = {}): void {
    const list = this.listeners.get(type) ?? [];
    let stopped = false;
    const eventObj = {
      button: 0,
      pointerId: 1,
      detail: 1,
      target: this,
      preventDefault: () => {},
      stopPropagation: () => {},
      stopImmediatePropagation: () => {
        stopped = true;
      },
      ...ev,
    };
    for (const entry of list.filter((e) => e.capture)) {
      entry.fn(eventObj);
      if (stopped) return;
    }
    for (const entry of list.filter((e) => !e.capture)) {
      entry.fn(eventObj);
      if (stopped) return;
    }
  }

  click(): void {
    this.dispatchEvent('click', {});
  }

  findAll(pred: (el: MiniEl) => boolean): MiniEl[] {
    const out: MiniEl[] = [];
    const walk = (node: MiniEl) => {
      if (pred(node)) out.push(node);
      for (const c of node.children) walk(c);
    };
    walk(this);
    return out;
  }

  querySelector(sel: string): MiniEl | null {
    const attrMatch = sel.match(/^(\w+)?\[([^=\]]+)="([^"]*)"\]$/);
    if (attrMatch) {
      const tag = attrMatch[1]?.toUpperCase();
      const attr = attrMatch[2]!;
      const val = attrMatch[3]!;
      return this.findAll((el) => (!tag || el.tagName === tag) && el.getAttribute(attr) === val)[0] ?? null;
    }
    return null;
  }
}

class MiniDoc {
  head: MiniEl;
  body: MiniEl;
  documentElement: MiniEl;
  activeElement: MiniEl | null = null;
  private listeners = new Map<string, Array<(ev: unknown) => void>>();

  constructor() {
    this.documentElement = new MiniEl('html', this);
    this.head = new MiniEl('head', this);
    this.body = new MiniEl('body', this);
    this.documentElement.appendChild(this.head);
    this.documentElement.appendChild(this.body);
  }

  createElement(tag: string): MiniEl {
    return new MiniEl(tag, this);
  }

  createElementNS(_ns: string, tag: string): MiniEl {
    return new MiniEl(tag, this);
  }

  getElementById(id: string): MiniEl | null {
    return this.body.findAll((el) => el.id === id)[0] ?? null;
  }

  addEventListener(type: string, fn: (ev: unknown) => void): void {
    const list = this.listeners.get(type) ?? [];
    list.push(fn);
    this.listeners.set(type, list);
  }

  removeEventListener(type: string, fn: (ev: unknown) => void): void {
    const list = this.listeners.get(type);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
  }

  dispatchKey(key: string, target?: MiniEl): void {
    const ev = {
      key,
      isComposing: false,
      target: target ?? this.body,
      preventDefault: () => {},
      stopPropagation: () => {},
    };
    for (const fn of Array.from(this.listeners.get('keydown') ?? [])) {
      fn(ev);
    }
  }
}

function makeHeadlessWebGL2Context() {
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
    getExtension: (name: string) =>
      name === 'WEBGL_lose_context' ? { loseContext: () => {} } : null,
  };
  return new Proxy(base, {
    get(target, prop: string) {
      if (prop in target) return target[prop];
      return () => {};
    },
  });
}

async function setupSdk(options: { allowAnnotationModify?: boolean; originX?: number; originY?: number } = {}) {
  const doc = new MiniDoc();
  const host = doc.createElement('div');
  host.id = 'cad-host';
  doc.body.appendChild(host);
  const origDoc = globalThis.document;
  (globalThis as unknown as { document: unknown }).document = doc;

  const sdk = new XCadSDK({
    container: host as unknown as HTMLElement,
    disableWorker: true,
    allowAnnotationModify: options.allowAnnotationModify ?? false,
  });
  const buf = await buildGeodeticCompactXcf(options.originX ?? 512000, options.originY ?? 3450000, 0);
  await sdk.render(buf);
  const stage = sdk.getStageElement() as unknown as MiniEl;
  const canvas = stage.findAll((el) => el.className.includes('xcad-sdk-canvas'))[0]!;

  return {
    sdk,
    doc,
    stage,
    canvas,
    cleanup: () => {
      sdk.destroy();
      (globalThis as unknown as { document: unknown }).document = origDoc;
    },
  };
}

describe('XCadSDK stateless sdk.annotations engine (EI-04..EI-08)', () => {
  beforeAll(async () => {
    await ensureCoreInitialized();
  });

  it('EI-04 & EI-05: preserves Float64 WCS coordinates (< 1e-6 at [512000, 3450000]), all 17 MarkupKinds, layout matching, and unknown host keys losslessly', async () => {
    const env = await setupSdk();
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));

      // Verify HUD exposes exact 3x4 12-item grid (11 core MarkupKinds + neutral Hide/Show toggle, 0 extended shapes, 0 ledger switch)
      const annBtn = env.stage.querySelector('button[data-xcad-cmd="annotations"]')!;
      annBtn.click();
      const core11 = [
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
      const extended6 = [
        'leader-ortho',
        'rev-cloud-rect',
        'polyline',
        'circle',
        'polygon',
        'highlighter',
      ] as const;
      for (const kind of core11) {
        expect(env.stage.querySelector(`button[data-xcad-ann-tool="${kind}"]`)).not.toBeNull();
      }
      for (const kind of extended6) {
        expect(env.stage.querySelector(`button[data-xcad-ann-tool="${kind}"]`)).toBeNull();
      }
      const toggleVisBtn = env.stage.querySelector('button[data-xcad-cmd="toggleVisibility"]')!;
      expect(toggleVisBtn).not.toBeNull();
      expect(toggleVisBtn.classList.contains('is-active')).toBe(false);
      expect(env.stage.findAll((el) => el.getAttribute('data-xcad-ann-color') !== null)).toHaveLength(8);
      expect(
        env.stage
          .findAll((el) => el.getAttribute('data-xcad-ann-width') !== null)
          .map((el) => el.getAttribute('data-xcad-ann-width')),
      ).toEqual(['1', '2', '3', '5']);
      expect(env.stage.findAll((el) => el.textContent.includes('批注台账'))).toHaveLength(0);
      expect(env.stage.querySelector('button[data-xcad-ann-done="1"]')).toBeNull();
      expect(env.stage.findAll((el) => el.textContent.includes('完成批注'))).toHaveLength(0);
      const annPopover = env.stage.querySelector('div[data-xcad-popover="annotations"]')!;
      const annHeaderIcon = annPopover.findAll(
        (el) => el.getAttribute('class') === 'xcad-sdk-popover-title-icon',
      )[0];
      expect(annHeaderIcon?.findAll((el) => el.tagName === 'PATH')[0]?.getAttribute('d')).toBe(
        (REMIX_ICON_PATHS as Record<string, string>).edit2,
      );
      expect(env.sdk.annotations.getActiveTool()).toBe('freehand');
      const annCloseBtn = annPopover.querySelector('button[data-xcad-popover-close="1"]')!;
      expect(annCloseBtn).not.toBeNull();
      expect(annCloseBtn.getAttribute('aria-label')).toBe('关闭');
      const annClosePath = annCloseBtn.findAll((el) => el.tagName === 'PATH')[0];
      expect(annClosePath?.getAttribute('d')).toBe(REMIX_ICON_PATHS.close);
      // Programmatic show() still accepts all 17 MarkupKinds
      expect(MARKUP_KINDS.length).toBe(17);

      const x0 = 512000.12345678;
      const y0 = 3450000.98765432;
      const x1 = 512050.87654321;
      const y1 = 3450040.11223344;

      const hostItems: XCadAnnotationEnvelope[] = [
        {
          localId: 'biz-loc-1',
          annotationId: 'ERP-9001',
          issueNo: 'ISS-2026-042',
          noteId: 778899,
          auditStatus: 'PENDING_REVIEW',
          layoutGlobalName: '*model_space', // case-insensitive match against *Model_Space
          content: {
            kind: 'rect',
            params: [x0, y0, x1, y1],
            color: '#ef4444',
            customDept: 'Structure-A',
            priorityScore: 98.5,
          },
        },
        {
          localId: 'biz-loc-2',
          bizAnnotationId: 'PHOTO-01',
          layoutHandle: '1F', // uppercase hex handle match
          content: {
            kind: 'photo-pin',
            params: [512020.5, 3450020.25, 3.5],
            text: '梁底实拍',
            attachments: [{ imageUrl: 'data:image/png;base64,AAA=', caption: '现场图1' }],
          },
        },
        {
          localId: 'other-layout-item',
          layoutGlobalName: '*Paper_Space',
          content: { kind: 'circle', params: [10, 10, 5] },
        },
      ];

      // EI-06: show / showIncrement / clear / deleteAnnotation MUST emit 0 annotationChange events
      env.sdk.annotations.show(hostItems);
      expect(events.length).toBe(0);

      const stored = env.sdk.annotations.data;
      expect(stored.length).toBe(3);
      expect(Math.abs(stored[0]!.content.params[0]! - x0)).toBeLessThan(1e-6);
      expect(Math.abs(stored[0]!.content.params[1]! - y0)).toBeLessThan(1e-6);
      expect(Math.abs(stored[0]!.content.params[2]! - x1)).toBeLessThan(1e-6);
      expect(Math.abs(stored[0]!.content.params[3]! - y1)).toBeLessThan(1e-6);
      expect(stored[0]!['annotationId']).toBe('ERP-9001');
      expect(stored[0]!['issueNo']).toBe('ISS-2026-042');
      expect(stored[0]!['noteId']).toBe(778899);
      expect(stored[0]!['auditStatus']).toBe('PENDING_REVIEW');
      expect(stored[0]!.content['customDept']).toBe('Structure-A');
      expect(stored[0]!.content['priorityScore']).toBe(98.5);

      // Layout filtering: selecting item on active *Model_Space succeeds, *Paper_Space fails
      expect(env.sdk.annotations.select('biz-loc-1')).toBe(true);
      expect(env.sdk.annotations.select('biz-loc-2')).toBe(true);
      const inspectBtn = env.stage.querySelector('button[data-xcad-ann-action="inspect"]')!;
      expect(inspectBtn).not.toBeNull();
      expect(inspectBtn.findAll((el) => el.tagName === 'PATH')[0]?.getAttribute('d')).toBe(
        (REMIX_ICON_PATHS as Record<string, string>).image2,
      );
      expect(env.sdk.annotations.select('other-layout-item')).toBe(false);

      // Silent showIncrement & silent deleteAnnotation rollback
      env.sdk.annotations.showIncrement({
        localId: 'inc-temp',
        layoutName: 'Model',
        content: { kind: 'line', params: [512005, 3450005, 512015, 3450015] },
      });
      expect(env.sdk.annotations.data.length).toBe(4);
      expect(env.sdk.annotations.deleteAnnotation('inc-temp')).toBe(true);
      expect(env.sdk.annotations.data.length).toBe(3);
      expect(events.length).toBe(0);
    } finally {
      env.cleanup();
    }
  });

  it('EI-06: locks grip dragging when allowAnnotationModify=false and allows grip drag emitting action=modify when true', async () => {
    const locked = await setupSdk({ allowAnnotationModify: false, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      locked.sdk.on('annotationChange', (e) => events.push(e));
      locked.sdk.annotations.show([
        {
          localId: 'rect-lock',
          annotationId: 'HOST-LOCK-1',
          layoutName: 'Model',
          content: { kind: 'rect', params: [10, 10, 60, 50] },
        },
      ]);
      locked.sdk.annotations.select('rect-lock');
      const gPt = locked.sdk.getViewer().wcsToScreen(60, 30);
      const targetPt = locked.sdk.getViewer().wcsToScreen(85, 30);
      locked.canvas.dispatchEvent('pointerdown', { clientX: gPt.x, clientY: gPt.y, pointerId: 1 });
      locked.canvas.dispatchEvent('pointermove', { clientX: targetPt.x, clientY: targetPt.y, pointerId: 1 });
      locked.canvas.dispatchEvent('pointerup', { clientX: targetPt.x, clientY: targetPt.y, pointerId: 1 });
      expect(locked.sdk.annotations.data[0]!.content.params).toEqual([10, 10, 60, 50]);
      expect(events.length).toBe(0);
    } finally {
      locked.cleanup();
    }

    const unlocked = await setupSdk({ allowAnnotationModify: true, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      unlocked.sdk.on('annotationChange', (e) => events.push(e));
      unlocked.sdk.annotations.show([
        {
          localId: 'rect-edit',
          annotationId: 'HOST-EDIT-1',
          issueNo: 'ISS-99',
          layoutName: 'Model',
          content: { kind: 'rect', params: [10, 10, 60, 50], customMeta: 'keep-me' },
        },
      ]);
      unlocked.sdk.annotations.select('rect-edit');
      const gPt = unlocked.sdk.getViewer().wcsToScreen(60, 30);
      const targetPt = unlocked.sdk.getViewer().wcsToScreen(85, 30);
      unlocked.canvas.dispatchEvent('pointerdown', { clientX: gPt.x, clientY: gPt.y, pointerId: 1 });
      unlocked.canvas.dispatchEvent('pointermove', { clientX: targetPt.x, clientY: targetPt.y, pointerId: 1 });
      unlocked.canvas.dispatchEvent('pointerup', { clientX: targetPt.x, clientY: targetPt.y, pointerId: 1 });

      expect(events.length).toBe(1);
      expect(events[0]!.action).toBe('modify');
      expect(events[0]!.data['annotationId']).toBe('HOST-EDIT-1');
      expect(events[0]!.data['issueNo']).toBe('ISS-99');
      expect(events[0]!.data.content['customMeta']).toBe('keep-me');
      expect(events[0]!.data.content.params[2]!).toBeCloseTo(85, 1);
    } finally {
      unlocked.cleanup();
    }
  });

  it('EI-07: enforces canSelectAnnotation, floating capsule Delete, and input-guarded Delete/Backspace keyboard shortcut', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));
      env.sdk.annotations.canSelectAnnotation = (item) => item['auditStatus'] !== 'LOCKED';
      env.sdk.annotations.show([
        {
          localId: 'locked-ann',
          auditStatus: 'LOCKED',
          layoutName: 'Model',
          content: { kind: 'rect', params: [5, 5, 25, 25] },
        },
        {
          localId: 'open-ann-1',
          annotationId: 'HOST-DEL-1',
          auditStatus: 'OPEN',
          layoutName: 'Model',
          content: { kind: 'rect', params: [40, 40, 70, 70] },
        },
        {
          localId: 'open-ann-2',
          annotationId: 'HOST-DEL-2',
          auditStatus: 'OPEN',
          layoutName: 'Model',
          content: { kind: 'rect', params: [75, 10, 95, 30] },
        },
      ]);

      // Locked annotation cannot be selected or show floating capsule
      expect(env.sdk.annotations.select('locked-ann')).toBe(false);
      expect(env.stage.querySelector('div[data-xcad-ann-capsule="1"]')).toBeNull();

      // Select open-ann-1 -> floating capsule appears -> Delete button emits action='delete' preserving host keys
      expect(env.sdk.annotations.select('open-ann-1')).toBe(true);
      const delBtn = env.stage.querySelector('button[data-xcad-ann-action="delete"]')!;
      expect(delBtn).not.toBeNull();
      delBtn.click();
      expect(events.length).toBe(1);
      expect(events[0]!.action).toBe('delete');
      expect(events[0]!.data['annotationId']).toBe('HOST-DEL-1');

      // Select open-ann-2 -> Delete inside <input> is ignored; Delete outside deletes it
      expect(env.sdk.annotations.select('open-ann-2')).toBe(true);
      const fakeInput = env.doc.createElement('input');
      fakeInput.focus();
      env.doc.dispatchKey('Delete', fakeInput);
      expect(events.length).toBe(1);

      env.doc.activeElement = env.doc.body;
      env.doc.dispatchKey('Backspace', env.doc.body);
      expect(events.length).toBe(2);
      expect(events[1]!.action).toBe('delete');
      expect(events[1]!.data['annotationId']).toBe('HOST-DEL-2');
    } finally {
      env.cleanup();
    }
  });

  it('EI-08: supports all 4 external approval hook groups AND zero-config built-in non-blocking popovers', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    const promptSpy = vi.fn();
    const origPrompt = (globalThis as unknown as { prompt?: unknown }).prompt;
    (globalThis as unknown as { prompt: unknown }).prompt = promptSpy;
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));
      const p1 = env.sdk.getViewer().wcsToScreen(20, 20);
      const p2 = env.sdk.getViewer().wcsToScreen(50, 50);
      const p3 = env.sdk.getViewer().wcsToScreen(75, 65);

      // 1. textHooks external override
      let textHookCalled = false;
      env.sdk.annotations.textHooks.onInputText = (ctx) => {
        textHookCalled = true;
        ctx.setText('结构复核通过');
      };
      env.sdk.annotations.setActiveTool('text');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      expect(textHookCalled).toBe(true);
      expect(events[0]!.action).toBe('add');
      expect(events[0]!.data.content.kind).toBe('text');
      expect(events[0]!.data.content.text).toBe('结构复核通过');

      // Built-in frameless inline multiline <textarea> editor (when hook unset)
      delete env.sdk.annotations.textHooks.onInputText;
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const textInput = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(textInput).not.toBeNull();
      // Frameless: zero outer .xcad-sdk-ann-card confirm/cancel popup chrome
      expect(env.stage.querySelector('button[data-xcad-ann-confirm="1"]')).toBeNull();
      // Shift+Enter keeps editor open for multiline; Enter commits
      textInput.value = '第一行\n第二行';
      textInput.dispatchEvent('input');
      textInput.dispatchEvent('keydown', { key: 'Enter', shiftKey: true, isComposing: false });
      expect(events.length).toBe(1);
      textInput.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events.length).toBe(2);
      expect(events[1]!.data.content.text).toBe('第一行\n第二行');

      // Empty text auto-cancels cleanly on Enter without emitting annotationChange
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const emptyInput = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(emptyInput).not.toBeNull();
      emptyInput.value = '   ';
      emptyInput.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events.length).toBe(2);
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).toBeNull();

      // 2. reviewHooks for rev-cloud-leader (PNG DataURL screenshot + setText)
      let capturedScreenshot = '';
      env.sdk.annotations.reviewHooks.onScreenshot = (dataUrl) => {
        capturedScreenshot = dataUrl;
      };
      env.sdk.annotations.reviewHooks.onInputText = () => {
        env.sdk.annotations.reviewHooks.setText('云线审图意见');
      };
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });
      expect(capturedScreenshot.startsWith('data:image/png;base64,')).toBe(true);
      expect(events[2]!.data.content.kind).toBe('rev-cloud-leader');
      expect(events[2]!.data.content.text).toBe('云线审图意见');
      expect(events[2]!.data.content.screenshotDataUrl).toBe(capturedScreenshot);

      // 3. stampHooks built-in 6-stamp picker (合格/修改/会签/作废/竣工/核定)
      env.sdk.annotations.setActiveTool('stamp');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      for (const label of ['合格', '修改', '会签', '作废', '竣工', '核定']) {
        expect(env.stage.querySelector(`button[data-xcad-stamp-label="${label}"]`)).not.toBeNull();
      }
      env.stage.querySelector('button[data-xcad-stamp-label="会签"]')!.click();
      expect(events[3]!.data.content.kind).toBe('stamp');
      expect(events[3]!.data.content.stampTitle).toBe('会签');

      // 4. photoPinHooks (onSelectPhotos + onClickPhotoPin)
      env.sdk.annotations.photoPinHooks.onSelectPhotos = (ctx) => {
        ctx.setPhotos(
          [{ imageUrl: 'data:image/png;base64,AAA=', caption: '现场照片A' }],
          '外墙节点',
        );
      };
      let clickedPinId = '';
      env.sdk.annotations.photoPinHooks.onClickPhotoPin = (item) => {
        clickedPinId = item.localId;
      };
      env.sdk.annotations.setActiveTool('photo-pin');
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(events[4]!.data.content.kind).toBe('photo-pin');
      expect(events[4]!.data.content.attachments?.length).toBe(1);

      env.sdk.annotations.setActiveTool(null);
      env.sdk.annotations.select(events[4]!.data.localId);
      env.stage.querySelector('button[data-xcad-ann-action="inspect"]')!.click();
      expect(clickedPinId).toBe(events[4]!.data.localId);

      // Zero window.prompt calls across all 4 flows
      expect(promptSpy).not.toHaveBeenCalled();
    } finally {
      (globalThis as unknown as { prompt: unknown }).prompt = origPrompt;
      env.cleanup();
    }
  });

  it('QA Regression (#2, #3, #4): spec-shape envelope, cross-drawing clear, HUD/tool sync, diagonal miss, multi-instance keydown, stale async hooks & pointercancel abort', async () => {
    const env = await setupSdk({ allowAnnotationModify: true, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));

      // Bug #2: Published spec §6 shape (top-level kind, nested content.layout*, content.photos[].image)
      const bufA = await buildGeodeticCompactXcf(0, 0, 0);
      await env.sdk.render(bufA, { fileId: 'host-drawing-42' });
      const specEnvelope: XCadAnnotationEnvelope = {
        localId: 'ann-spec-01',
        fileId: 'host-drawing-42',
        kind: 'photo-pin',
        hostIssueId: 'ISS-2026-009',
        content: {
          layoutName: 'Model',
          layoutGlobalName: '*Model_Space',
          layoutHandle: '1F',
          params: [30, 30, 8],
          photos: [{ image: 'data:image/png;base64,iVBORw0KGgo=', caption: 'Site check' }],
        },
      };
      env.sdk.annotations.show([specEnvelope]);
      expect(env.sdk.annotations.select('ann-spec-01')).toBe(true);
      env.stage.querySelector('button[data-xcad-ann-action="inspect"]')!.click();
      const lbImg = env.stage.querySelector('img[data-xcad-lightbox-img="1"]')!;
      expect(lbImg).not.toBeNull();
      expect(lbImg.src).toBe('data:image/png;base64,iVBORw0KGgo=');
      env.stage.querySelector('button[data-xcad-lightbox-close="1"]')!.click();

      // Bug #3(c): Diagonal line (0,0)-(100,100) must NOT hit-test at off-diagonal AABB corner (0,100)
      env.sdk.annotations.show([
        {
          localId: 'diag-line',
          fileId: 'host-drawing-42',
          kind: 'line',
          content: { layoutGlobalName: '*Model_Space', params: [0, 0, 100, 100] },
        },
      ]);
      const missPt = env.sdk.getViewer().wcsToScreen(0, 100);
      env.canvas.dispatchEvent('click', { clientX: missPt.x, clientY: missPt.y });
      expect(env.sdk.annotations.getSelectedId()).toBeNull();

      // Bug #3(b): setActiveTool syncs HUD; hot render resets engine activeTool too
      env.sdk.annotations.setActiveTool('rect');
      expect(env.sdk.annotations.getActiveTool()).toBe('rect');
      const bufPaperSameDoc = await buildGeodeticCompactXcf(0, 0, 1);
      await env.sdk.render(bufPaperSameDoc, { fileId: 'host-drawing-42' });
      expect(env.sdk.annotations.getActiveTool()).toBeNull();
      expect(env.sdk.annotations.data.length).toBe(1); // same fileId keeps multi-layout annotations

      // Bug #3(a): Hot render with DIFFERENT fileId clears prior drawing's annotations
      const bufOtherDoc = await buildGeodeticCompactXcf(0, 0, 0);
      await env.sdk.render(bufOtherDoc, { fileId: 'host-drawing-99' });
      expect(env.sdk.annotations.data.length).toBe(0);

      // Bug #4(b): Stale async hook callback after clear() is a no-op
      let capturedSetText: ((t: string) => void) | null = null;
      env.sdk.annotations.textHooks.onInputText = (ctx) => {
        capturedSetText = ctx.setText;
      };
      env.sdk.annotations.setActiveTool('text');
      const p1 = env.sdk.getViewer().wcsToScreen(20, 20);
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      expect(capturedSetText).not.toBeNull();
      env.sdk.annotations.clear();
      capturedSetText!('stale-should-be-ignored');
      expect(events.length).toBe(0);
      expect(env.sdk.annotations.data.length).toBe(0);

      // Bug #4(c): pointercancel aborts freehand stroke & grip drag with 0 emitted events
      env.sdk.annotations.setActiveTool('freehand');
      const p2 = env.sdk.getViewer().wcsToScreen(60, 60);
      env.canvas.dispatchEvent('pointerdown', { clientX: p1.x, clientY: p1.y, pointerId: 9 });
      env.canvas.dispatchEvent('pointermove', { clientX: p2.x, clientY: p2.y, pointerId: 9 });
      env.canvas.dispatchEvent('pointercancel', { clientX: p2.x, clientY: p2.y, pointerId: 9 });
      expect(events.length).toBe(0);
      expect(env.sdk.annotations.data.length).toBe(0);

      env.sdk.annotations.setActiveTool(null);
      env.sdk.annotations.show([
        {
          localId: 'drag-cancel',
          fileId: 'host-drawing-99',
          content: { kind: 'rect', params: [10, 10, 60, 50] },
        },
      ]);
      env.sdk.annotations.select('drag-cancel');
      const gPt = env.sdk.getViewer().wcsToScreen(60, 30);
      const tPt = env.sdk.getViewer().wcsToScreen(90, 30);
      env.canvas.dispatchEvent('pointerdown', { clientX: gPt.x, clientY: gPt.y, pointerId: 10 });
      env.canvas.dispatchEvent('pointermove', { clientX: tPt.x, clientY: tPt.y, pointerId: 10 });
      env.canvas.dispatchEvent('pointercancel', { clientX: tPt.x, clientY: tPt.y, pointerId: 10 });
      expect(events.length).toBe(0);
      expect(env.sdk.annotations.data[0]!.content.params).toEqual([10, 10, 60, 50]);

      // Bug #4(a): Multi-instance keydown isolation (Delete only affects the active stage)
      const host2 = env.doc.createElement('div');
      host2.id = 'cad-host-2';
      env.doc.body.appendChild(host2);
      const sdk2 = new XCadSDK({
        container: host2 as unknown as HTMLElement,
        disableWorker: true,
      });
      try {
        await sdk2.render(await buildGeodeticCompactXcf(0, 0, 0), { fileId: 'doc-inst-2' });
        sdk2.annotations.show([
          {
            localId: 'inst2-item',
            fileId: 'doc-inst-2',
            content: { kind: 'rect', params: [10, 10, 40, 40] },
          },
        ]);
        sdk2.annotations.select('inst2-item'); // marks stage2 active!
        env.doc.activeElement = env.doc.body;
        env.doc.dispatchKey('Delete', env.doc.body);
        expect(sdk2.annotations.data.length).toBe(0);
        // Instance 1's selected item MUST remain untouched!
        expect(env.sdk.annotations.data.length).toBe(1);
        expect(env.sdk.annotations.data[0]!.localId).toBe('drag-cancel');
      } finally {
        sdk2.destroy();
      }
    } finally {
      env.cleanup();
    }
  });

  it('creates borderless plain text annotations (params[4]=0, 0 border lines, 0 fills) while preserving historical bordered deserialization', async () => {
    const forcedBorderless = buildMarkupParams('text', [[10, 20]], {
      worldUnitScale: 2,
      bordered: true,
    });
    expect(forcedBorderless[4]).toBe(0);

    const env = await setupSdk({ allowAnnotationModify: false, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (ev) => events.push(ev));
      env.sdk.annotations.textHooks.onInputText = (ctx) => {
        ctx.setText('无框纯文字');
      };
      env.sdk.annotations.setActiveTool('text');
      const p1 = env.sdk.getViewer().wcsToScreen(30, 40);
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });

      expect(events.length).toBe(1);
      const added = events[0]!.data;
      expect(added.content.kind).toBe('text');
      expect(added.content.params[4]).toBe(0);

      const eng = new WasmMarkupEngine();
      try {
        // Newly created plain text must have 0 border lines and 0 fill triangles
        expect(eng.tessellate(1, new Float64Array(added.content.params))).toBe(true);
        expect(eng.take_lines().length).toBe(0);
        expect(eng.take_fills().length).toBe(0);
        expect(eng.take_grips().length).toBeGreaterThan(0);

        // Historical bordered text (params[4] = 1) still tessellates compatibly
        const histParams = [...added.content.params];
        histParams[4] = 1;
        expect(eng.tessellate(1, new Float64Array(histParams))).toBe(true);
        expect(eng.take_lines().length).toBeGreaterThan(0);
        expect(eng.take_fills().length).toBeGreaterThan(0);
      } finally {
        eng.free();
      }
    } finally {
      env.cleanup();
    }
  });

  it('supports CW & CCW freehand rev-cloud-poly and rev-cloud-leader drag with outward bulge parity and preserves click-by-click modes', async () => {
    // 1. Direct WASM open draft outward-bulge parity for CW vs CCW C-shaped drag strokes
    const eng = new WasmMarkupEngine();
    try {
      const ccwOpen = new Float64Array([0, 0, 100, 0, 100, 80, 0, 80]);
      const cwOpen = new Float64Array([0, 80, 100, 80, 100, 0, 0, 0]);
      const ccwLines = eng.tessellate_rev_cloud_draft(14, ccwOpen, false);
      const cwLines = eng.tessellate_rev_cloud_draft(14, cwOpen, false);
      expect(ccwLines.length).toBeGreaterThan(20);
      expect(cwLines.length).toBeGreaterThan(20);
      const boundsOf = (seg: Float64Array) => {
        let minX = Infinity;
        let maxX = -Infinity;
        let minY = Infinity;
        let maxY = -Infinity;
        for (let i = 0; i + 1 < seg.length; i += 2) {
          if (seg[i]! < minX) minX = seg[i]!;
          if (seg[i]! > maxX) maxX = seg[i]!;
          if (seg[i + 1]! < minY) minY = seg[i + 1]!;
          if (seg[i + 1]! > maxY) maxY = seg[i + 1]!;
        }
        return { minX, maxX, minY, maxY };
      };
      const bCcw = boundsOf(ccwLines);
      const bCw = boundsOf(cwLines);
      // Both open strokes must bulge strictly outward past y=0, x=100, y=80 (zero inward spikes!)
      expect(bCcw.minY).toBeLessThan(-1);
      expect(bCcw.maxX).toBeGreaterThan(101);
      expect(bCcw.maxY).toBeGreaterThan(81);
      expect(bCw.minY).toBeLessThan(-1);
      expect(bCw.maxX).toBeGreaterThan(101);
      expect(bCw.maxY).toBeGreaterThan(81);
    } finally {
      eng.free();
    }

    // 2. End-to-end XCadSDK freehand press-and-drag for CW & CCW rev-cloud-poly and rev-cloud-leader
    const env = await setupSdk({ allowAnnotationModify: false, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (ev) => events.push(ev));

      const dragWorldLoop = (pts: Array<[number, number]>, pointerId: number) => {
        const screens = pts.map(([x, y]) => env.sdk.getViewer().wcsToScreen(x, y));
        env.canvas.dispatchEvent('pointerdown', {
          clientX: screens[0]!.x,
          clientY: screens[0]!.y,
          pointerId,
        });
        for (let i = 1; i < screens.length; i += 1) {
          env.canvas.dispatchEvent('pointermove', {
            clientX: screens[i]!.x,
            clientY: screens[i]!.y,
            pointerId,
          });
        }
        const last = screens[screens.length - 1]!;
        env.canvas.dispatchEvent('pointerup', { clientX: last.x, clientY: last.y, pointerId });
      };

      const ccwLoop: Array<[number, number]> = [
        [10, 10],
        [45, 10],
        [80, 10],
        [80, 40],
        [80, 70],
        [45, 70],
        [10, 70],
        [10, 40],
      ];
      const cwLoop: Array<[number, number]> = [...ccwLoop].reverse();

      env.sdk.annotations.setActiveTool('rev-cloud-poly');
      dragWorldLoop(ccwLoop, 21);
      dragWorldLoop(cwLoop, 22);
      expect(events.length).toBe(2);
      expect(events[0]!.data.content.kind).toBe('rev-cloud-poly');
      expect(events[1]!.data.content.kind).toBe('rev-cloud-poly');

      // Verify both CW and CCW closed clouds bulge outward beyond [10..80] x [10..70]
      const checkEng = new WasmMarkupEngine();
      try {
        for (const ev of events) {
          expect(checkEng.tessellate(5, new Float64Array(ev.data.content.params))).toBe(true);
          const segs = checkEng.take_lines();
          let minX = Infinity;
          let maxX = -Infinity;
          let minY = Infinity;
          let maxY = -Infinity;
          for (let i = 0; i + 1 < segs.length; i += 2) {
            if (segs[i]! < minX) minX = segs[i]!;
            if (segs[i]! > maxX) maxX = segs[i]!;
            if (segs[i + 1]! < minY) minY = segs[i + 1]!;
            if (segs[i + 1]! > maxY) maxY = segs[i + 1]!;
          }
          expect(minX).toBeLessThan(9.5);
          expect(maxX).toBeGreaterThan(80.5);
          expect(minY).toBeLessThan(9.5);
          expect(maxY).toBeGreaterThan(70.5);
        }
      } finally {
        checkEng.free();
      }

      // Freehand rev-cloud-leader: Stage 1 drag locks loop (0 emit), Escape cancels cleanly
      env.sdk.annotations.reviewHooks.onInputText = (ctx) => ctx.setText('自由云线审图意见');
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      dragWorldLoop(cwLoop, 23);
      expect(events.length).toBe(2);
      env.doc.dispatchKey('Escape');
      const landScr = env.sdk.getViewer().wcsToScreen(95, 85);
      // After Escape, clicking should start a fresh 3-click rect instead of committing the cancelled loop
      env.canvas.dispatchEvent('click', { clientX: landScr.x, clientY: landScr.y });
      expect(events.length).toBe(2);

      // Re-select tool & complete Stage 1 freehand CW drag + Stage 2 landing click -> params.length >= 11
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      dragWorldLoop(cwLoop, 24);
      expect(events.length).toBe(2);
      // Trailing browser click after drag must be suppressed; subsequent real click sets landing point
      env.canvas.dispatchEvent('click', { clientX: landScr.x, clientY: landScr.y });
      expect(events.length).toBe(2);
      env.canvas.dispatchEvent('click', { clientX: landScr.x, clientY: landScr.y });
      expect(events.length).toBe(3);
      const leaderEv = events[2]!.data;
      expect(leaderEv.content.kind).toBe('rev-cloud-leader');
      expect(leaderEv.content.params.length).toBeGreaterThanOrEqual(11);
      expect(leaderEv.content.text).toBe('自由云线审图意见');
      expect(Math.abs(leaderEv.content.params[3]! - 95)).toBeLessThan(1.5);
      expect(Math.abs(leaderEv.content.params[4]! - 85)).toBeLessThan(1.5);

      // Escape during an active freehand cloudDrag suppresses the trailing click cleanly
      env.sdk.annotations.setActiveTool('rev-cloud-poly');
      const s0 = env.sdk.getViewer().wcsToScreen(15, 15);
      const s1 = env.sdk.getViewer().wcsToScreen(60, 15);
      const s2 = env.sdk.getViewer().wcsToScreen(60, 55);
      env.canvas.dispatchEvent('pointerdown', { clientX: s0.x, clientY: s0.y, pointerId: 25 });
      env.canvas.dispatchEvent('pointermove', { clientX: s1.x, clientY: s1.y, pointerId: 25 });
      env.canvas.dispatchEvent('pointermove', { clientX: s2.x, clientY: s2.y, pointerId: 25 });
      env.doc.dispatchKey('Escape');
      env.canvas.dispatchEvent('pointerup', { clientX: s2.x, clientY: s2.y, pointerId: 25 });
      env.canvas.dispatchEvent('click', { clientX: s2.x, clientY: s2.y });
      expect(events.length).toBe(3);

      // Left-shoulder vs right-shoulder rev-cloud-leader text alignment in renderOverlay
      const overlayCanvas = env.stage.findAll((el) => el.className.includes('xcad-sdk-overlay'))[0]!;
      const drawnLabels: Array<{ text: string; x: number; align: string }> = [];
      const origGetCtx = overlayCanvas.getContext.bind(overlayCanvas);
      overlayCanvas.getContext = (type: string) => {
        const base = origGetCtx(type) as Record<string, unknown>;
        if (type === '2d') {
          base['fillText'] = (text: string, x: number) => {
            drawnLabels.push({ text, x, align: String(base['textAlign'] ?? 'left') });
          };
        }
        return base;
      };
      env.sdk.annotations.show([
        {
          localId: 'left-leader',
          content: {
            kind: 'rev-cloud-leader',
            params: [14, 10, 24, 5, 40, 40, 20, 80, 20, 80, 60, 40, 60],
            text: '左侧引出',
          },
        },
        {
          localId: 'right-leader',
          content: {
            kind: 'rev-cloud-leader',
            params: [14, 10, 24, 95, 40, 40, 20, 80, 20, 80, 60, 40, 60],
            text: '右侧引出',
          },
        },
      ]);
      const leftLbl = drawnLabels.find((l) => l.text === '左侧引出');
      const rightLbl = drawnLabels.find((l) => l.text === '右侧引出');
      const leftLandS = env.sdk.getViewer().wcsToScreen(5, 40);
      const rightLandS = env.sdk.getViewer().wcsToScreen(95, 40);
      expect(leftLbl?.align).toBe('right');
      expect(leftLbl?.x).toBeCloseTo(leftLandS.x - 6, 3);
      expect(rightLbl?.align).toBe('left');
      expect(rightLbl?.x).toBeCloseTo(rightLandS.x + 6, 3);
    } finally {
      env.cleanup();
    }
  });

  it('PR2 Stitch 16: inline 审图 5-shape & 3-border options, Stage 3->2 Esc step-back, and collinear 3rd-column stamp picker', async () => {
    const env = await setupSdk({ allowAnnotationModify: false, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (ev) => events.push(ev));

      // Open 批注 sub-panel and select 审图 -> 5 shapes & 3 borders render inline
      env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.click();
      env.stage.querySelector('button[data-xcad-ann-tool="rev-cloud-leader"]')!.click();
      expect(env.stage.findAll((el) => el.getAttribute('data-xcad-review-shape') !== null)).toHaveLength(5);
      expect(env.stage.findAll((el) => el.getAttribute('data-xcad-review-border') !== null)).toHaveLength(3);

      // Pick 'ellipse' shape and 'bottom-border' style
      env.stage.querySelector('button[data-xcad-review-shape="ellipse"]')!.click();
      env.stage.querySelector('button[data-xcad-review-border="bottom-border"]')!.click();

      // Stage 1: 2 clicks define ellipse region; Stage 2: 3rd click opens Stage 3 frameless textarea
      const p1 = env.sdk.getViewer().wcsToScreen(15, 15);
      const p2 = env.sdk.getViewer().wcsToScreen(55, 45);
      const p3 = env.sdk.getViewer().wcsToScreen(80, 70);
      const p4 = env.sdk.getViewer().wcsToScreen(85, 30);
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });

      const reviewTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(reviewTa).not.toBeNull();
      expect(reviewTa.getAttribute('data-border-style')).toBe('bottom-border');

      // Press Esc in Stage 3 -> steps back to Stage 2 preserving Stage-1 region!
      reviewTa.dispatchEvent('keydown', { key: 'Escape', isComposing: false });
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).toBeNull();
      expect(events.length).toBe(0);

      // Re-click new Stage 2 landing point p4 -> immediately re-opens Stage 3 without redrawing Stage 1!
      env.canvas.dispatchEvent('click', { clientX: p4.x, clientY: p4.y });
      const reviewTa2 = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(reviewTa2).not.toBeNull();
      reviewTa2.value = '椭圆区域下划线意见';
      reviewTa2.dispatchEvent('input');
      reviewTa2.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events.length).toBe(1);
      const revData = events[0]!.data;
      expect(revData.content.kind).toBe('rev-cloud-leader');
      expect(revData.content.text).toBe('椭圆区域下划线意见');
      // v2 encoding: params[2] = 5 (ellipse), params[3] = 1 (bottom-border)
      expect(revData.content.params[2]).toBe(5);
      expect(revData.content.params[3]).toBe(1);

      // Select 图章 -> opens collinear 3rd-column stamp picker immediately; picking a preset enables continuous stamping
      env.stage.querySelector('button[data-xcad-ann-tool="stamp"]')!.click();
      expect(env.stage.querySelector('div[data-xcad-stamp-popover="1"]')).not.toBeNull();
      env.stage.querySelector('button[data-xcad-stamp-label="修改"]')!.click();
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(events.length).toBe(3);
      expect(events[1]!.data.content.stampTitle).toBe('修改');
      expect(events[2]!.data.content.stampTitle).toBe('修改');

      // Footer "完成批注" button is removed; clicking header × close button exits annotation mode and returns focus to Pan
      expect(env.stage.querySelector('button[data-xcad-ann-done="1"]')).toBeNull();
      expect(env.stage.findAll((el) => el.textContent.includes('完成批注'))).toHaveLength(0);
      const annPopover = env.stage.querySelector('div[data-xcad-popover="annotations"]')!;
      const annCloseBtn = annPopover.querySelector('button[data-xcad-popover-close="1"]')!;
      expect(annCloseBtn.getAttribute('aria-label')).toBe('关闭');
      expect(annCloseBtn.findAll((el) => el.tagName === 'PATH')[0]?.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.close,
      );
      annCloseBtn.click();
      expect(env.sdk.annotations.getActiveTool()).toBeNull();
      expect(env.stage.querySelector('div[data-xcad-popover="annotations"]')).toBeNull();
      expect(env.stage.querySelector('div[data-xcad-stamp-popover="1"]')).toBeNull();
      expect(env.stage.querySelector('button[data-xcad-cmd="pan"]')!.classList.contains('is-active')).toBe(
        true,
      );
      expect(
        env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.classList.contains('is-active'),
      ).toBe(false);
      expect(env.stage.getAttribute('data-xcad-cursor')).toBe('grab');

      // Closing annotations header × while inline text editor is open cancels draft & returns focus to Pan
      env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.click();
      env.stage.querySelector('button[data-xcad-ann-tool="text"]')!.click();
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).not.toBeNull();
      expect(env.stage.getAttribute('data-xcad-cursor')).toBe('crosshair');
      env.stage
        .querySelector('div[data-xcad-popover="annotations"]')!
        .querySelector('button[data-xcad-popover-close="1"]')!
        .click();
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).toBeNull();
      expect(env.stage.querySelector('div[data-xcad-popover="annotations"]')).toBeNull();
      expect(env.sdk.annotations.getActiveTool()).toBeNull();
      expect(events.length).toBe(3);
      expect(env.stage.querySelector('button[data-xcad-cmd="pan"]')!.classList.contains('is-active')).toBe(
        true,
      );
      expect(
        env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.classList.contains('is-active'),
      ).toBe(false);
      expect(env.stage.getAttribute('data-xcad-cursor')).toBe('grab');
    } finally {
      env.cleanup();
    }
  });

  it('QA regressions A2/A3/A4/A5/A7: zero-based stamp code lookup, stale host cancel guard, stamp host-hook-first contract, Proxy-safe atomic show(), and host empty leader text', async () => {
    const env = await setupSdk({ allowAnnotationModify: false, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (ev) => events.push(ev));

      // A2: Restored stamps without stampTitle decode zero-based STAMP_PRESET_CODE (1=修改, 3=作废)
      const overlayCanvas = env.stage.findAll((el) => el.className.includes('xcad-sdk-overlay'))[0]!;
      const drawnTexts: string[] = [];
      const origGetCtx = overlayCanvas.getContext.bind(overlayCanvas);
      overlayCanvas.getContext = (type: string) => {
        const base = origGetCtx(type) as Record<string, unknown>;
        if (type === '2d') {
          base['fillText'] = (text: string) => {
            drawnTexts.push(text);
          };
        }
        return base;
      };
      env.sdk.annotations.show([
        { localId: 'stamp-revise', content: { kind: 'stamp', params: [20, 20, 10, 0, 1] } },
        { localId: 'stamp-void', content: { kind: 'stamp', params: [40, 20, 10, 0, 3] } },
      ]);
      expect(drawnTexts).toContain('修改');
      expect(drawnTexts).toContain('作废');
      expect(drawnTexts).not.toContain('合格');
      expect(drawnTexts).not.toContain('会签');

      // A5: Proxy/Vue-reactive envelope clones cleanly without DataCloneError, AND failing envelope does NOT wipe prior store
      const reactiveEnvelope = new Proxy(
        { localId: 'proxy-rect', content: { kind: 'rect' as const, params: [1, 2, 10, 20], color: 'amber' } },
        {},
      );
      env.sdk.annotations.show([reactiveEnvelope]);
      expect(env.sdk.annotations.data).toHaveLength(1);
      expect(env.sdk.annotations.data[0]!.localId).toBe('proxy-rect');

      const throwingEnvelope = {
        localId: 'bad',
        get content(): never {
          throw new Error('simulated reactive getter throw');
        },
      };
      expect(() => env.sdk.annotations.show([throwingEnvelope as never])).toThrow();
      expect(env.sdk.annotations.data).toHaveLength(1);
      expect(env.sdk.annotations.data[0]!.localId).toBe('proxy-rect');

      // A4: While stampHooks.onStampPlaced is pending, clicking a HUD stamp preset must NOT hijack/resolve the host hook
      let capturedStampCtx: { setStampData: (d: { stampPreset?: 'approved' | 'revise'; stampTitle?: string }) => void; cancel: () => void } | null = null;
      env.sdk.annotations.stampHooks.onStampPlaced = (ctx) => {
        capturedStampCtx = ctx;
      };
      const p1 = env.sdk.getViewer().wcsToScreen(25, 25);
      const p2 = env.sdk.getViewer().wcsToScreen(60, 45);
      env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.click();
      env.stage.querySelector('button[data-xcad-ann-tool="stamp"]')!.click();
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      expect(capturedStampCtx).not.toBeNull();
      // Clicking HUD preset updates selection without bypassing host callback
      env.stage.querySelector('button[data-xcad-stamp-label="作废"]')!.click();
      expect(events).toHaveLength(0);
      // Host resolves with its own approval payload
      capturedStampCtx!.setStampData({ stampPreset: 'approved', stampTitle: '主机批准' });
      expect(events).toHaveLength(1);
      expect(events[0]!.data.content.stampTitle).toBe('主机批准');
      env.sdk.annotations.stampHooks.onStampPlaced = undefined;

      // A3 + A7: Stale host cancel() must not clobber a newer flow; empty host setText('') commits leader-arrow but drops text
      const textContexts: Array<{ kind: string; setText: (t: string) => void; cancel: () => void }> = [];
      env.sdk.annotations.textHooks.onInputText = (ctx) => {
        textContexts.push(ctx);
      };
      env.sdk.annotations.setActiveTool('leader-arrow');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(textContexts).toHaveLength(1);
      const staleLeaderCtx = textContexts[0]!;

      // Switch to a fresh text flow -> staleLeaderCtx.cancel() MUST be ignored
      env.sdk.annotations.setActiveTool('text');
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(textContexts).toHaveLength(2);
      staleLeaderCtx.cancel();
      expect(env.sdk.annotations.getActiveTool()).toBe('text');
      // Empty setText('') on kind='text' drops the annotation
      textContexts[1]!.setText('');
      expect(events).toHaveLength(1);

      // Empty setText('') on kind='leader-arrow' via host hook still commits the leader
      env.sdk.annotations.setActiveTool('leader-arrow');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(textContexts).toHaveLength(3);
      textContexts[2]!.setText('');
      expect(events).toHaveLength(2);
      expect(events[1]!.data.content.kind).toBe('leader-arrow');
      expect(events[1]!.data.content.text).toBe('');

      // #207 Recommended: superseded same-tool flow cancel() must not restore stale draft points
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const firstSameToolCtx = textContexts[3]!;
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const secondSameToolCtx = textContexts[4]!;
      firstSameToolCtx.cancel();
      secondSameToolCtx.setText('newer-leader');
      expect(events).toHaveLength(3);
      expect(events[2]!.data.content.text).toBe('newer-leader');
      env.sdk.annotations.textHooks.onInputText = undefined;

      // #207 Required #1 (P1): Inline-created text has >=5 params (borderFlag=0) and is WASM hit-testable & selectable
      env.sdk.annotations.setActiveTool('text');
      const textAnchor = env.sdk.getViewer().wcsToScreen(35, 35);
      env.canvas.dispatchEvent('click', { clientX: textAnchor.x, clientY: textAnchor.y });
      const inlineTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(inlineTa).not.toBeNull();
      inlineTa.value = '可选文字批注';
      inlineTa.dispatchEvent('input');
      inlineTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events).toHaveLength(4);
      const createdText = events[3]!.data;
      expect(createdText.content.kind).toBe('text');
      expect(createdText.content.params.length).toBeGreaterThanOrEqual(5);
      expect(createdText.content.params[4]).toBe(0);
      // Exit tool to pan and click inside the text box -> WASM hit-test selects it!
      env.sdk.annotations.setActiveTool(null);
      const midX = (createdText.content.params[0]! + createdText.content.params[2]!) * 0.5;
      const midY = (createdText.content.params[1]! + createdText.content.params[3]!) * 0.5;
      const midScreen = env.sdk.getViewer().wcsToScreen(midX, midY);
      env.canvas.dispatchEvent('click', { clientX: midScreen.x, clientY: midScreen.y });
      expect(env.sdk.annotations.getSelectedId()).toBe(createdText.localId);

      // #207 Required #4: Non-freehand 审图 shape drag (rect + bottom-border) is captured and builds Stage 1 -> Stage 2 -> Stage 3
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      env.sdk.annotations.setReviewShape('rect');
      env.sdk.annotations.setReviewBorderStyle('bottom-border');
      const rStart = env.sdk.getViewer().wcsToScreen(10, 10);
      const rEnd = env.sdk.getViewer().wcsToScreen(50, 40);
      const rText = env.sdk.getViewer().wcsToScreen(75, 55);
      let pdStopped = false;
      env.canvas.dispatchEvent('pointerdown', {
        button: 0,
        pointerId: 77,
        clientX: rStart.x,
        clientY: rStart.y,
        stopImmediatePropagation: () => {
          pdStopped = true;
        },
      });
      expect(pdStopped).toBe(true);
      env.canvas.dispatchEvent('pointermove', { pointerId: 77, clientX: rEnd.x, clientY: rEnd.y });
      env.canvas.dispatchEvent('pointerup', { pointerId: 77, clientX: rEnd.x, clientY: rEnd.y });
      // Synthetic click right after drag is suppressed; next click sets Stage 2 text box anchor
      env.canvas.dispatchEvent('click', { clientX: rEnd.x, clientY: rEnd.y });
      env.canvas.dispatchEvent('click', { clientX: rText.x, clientY: rText.y });
      const revTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(revTa).not.toBeNull();
      revTa.value = '拖拽矩形审图';
      revTa.dispatchEvent('input');
      revTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events).toHaveLength(5);
      expect(events[4]!.data.content.kind).toBe('rev-cloud-leader');
      expect(events[4]!.data.content.params[2]).toBe(4); // rect shape code
      expect(events[4]!.data.content.params[3]).toBe(1); // bottom-border code
    } finally {
      env.cleanup();
    }
  });

  it('honors default rect-cloud review shape on first diagonal drag without explicit selection and keeps multiline text top-aligned inside its hit-test box', async () => {
    const env = await setupSdk({ allowAnnotationModify: true, originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));

      // 1. Fresh instance without host reviewHooks: first 2-point diagonal drag on rev-cloud-leader MUST produce rect-cloud (shapeCode=0)
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      const s0 = env.sdk.getViewer().wcsToScreen(15, 15);
      const s1 = env.sdk.getViewer().wcsToScreen(55, 45);
      const s2 = env.sdk.getViewer().wcsToScreen(80, 60);
      env.canvas.dispatchEvent('pointerdown', { button: 0, pointerId: 91, clientX: s0.x, clientY: s0.y });
      env.canvas.dispatchEvent('pointermove', { pointerId: 91, clientX: s1.x, clientY: s1.y });
      env.canvas.dispatchEvent('pointerup', { pointerId: 91, clientX: s1.x, clientY: s1.y });
      // Trailing synthetic click suppressed; next click anchors Stage 2 -> Stage 3
      env.canvas.dispatchEvent('click', { clientX: s1.x, clientY: s1.y });
      env.canvas.dispatchEvent('click', { clientX: s2.x, clientY: s2.y });
      const revTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(revTa).not.toBeNull();
      revTa.value = '默认矩形云线审图';
      revTa.dispatchEvent('input');
      revTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events).toHaveLength(1);
      expect(events[0]!.data.content.kind).toBe('rev-cloud-leader');
      expect(events[0]!.data.content.params[2]).toBe(1); // rect-cloud shapeCode = 1

      // 2. Multiline plain text (5 lines) draws top-aligned inside [tl.y, br.y] rather than shifting lines above tl.y
      env.sdk.annotations.setActiveTool('text');
      const tPos = env.sdk.getViewer().wcsToScreen(30, 70);
      env.canvas.dispatchEvent('click', { clientX: tPos.x, clientY: tPos.y });
      const txtTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      txtTa.value = 'L1\nL2\nL3\nL4\nL5';
      txtTa.dispatchEvent('input');
      txtTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });
      expect(events).toHaveLength(2);
      const textItem = events[1]!.data;
      const tlScreen = env.sdk
        .getViewer()
        .wcsToScreen(
          Math.min(textItem.content.params[0]!, textItem.content.params[2]!),
          Math.max(textItem.content.params[1]!, textItem.content.params[3]!),
        );
      const fillTextYs: number[] = [];
      const nop = () => {};
      const mockCtx = {
        save: nop,
        restore: nop,
        beginPath: nop,
        closePath: nop,
        moveTo: nop,
        lineTo: nop,
        stroke: nop,
        fill: nop,
        setLineDash: nop,
        fillRect: nop,
        strokeRect: nop,
        fillText: (txt: string, _x: number, y: number) => {
          if (txt.startsWith('L')) fillTextYs.push(y);
        },
      } as unknown as CanvasRenderingContext2D;
      env.sdk.annotations.renderOverlay(mockCtx);
      expect(fillTextYs).toHaveLength(5);
      expect(fillTextYs[0]).toBeCloseTo(tlScreen.y + 14, 2);
      expect(fillTextYs[4]).toBeCloseTo(tlScreen.y + 14 + 4 * 24, 2);

      // 3. Document-level Escape while Stage 3 review editor is open (even after focus moved outside textarea)
      // routes through the active flow's cancel callback -> steps back to Stage 2 preserving region!
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      env.canvas.dispatchEvent('pointerdown', { button: 0, pointerId: 92, clientX: s0.x, clientY: s0.y });
      env.canvas.dispatchEvent('pointermove', { pointerId: 92, clientX: s1.x, clientY: s1.y });
      env.canvas.dispatchEvent('pointerup', { pointerId: 92, clientX: s1.x, clientY: s1.y });
      env.canvas.dispatchEvent('click', { clientX: s1.x, clientY: s1.y });
      env.canvas.dispatchEvent('click', { clientX: s2.x, clientY: s2.y });
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).not.toBeNull();
      // Dispatch Escape at document level (simulating focus on color swatch button outside textarea)
      env.doc.dispatchKey('Escape', env.stage);
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).toBeNull();
      // Next single click immediately re-enters Stage 3 because Stage 1 region was preserved in Stage 2!
      env.canvas.dispatchEvent('click', { clientX: s2.x, clientY: s2.y });
      expect(env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')).not.toBeNull();
    } finally {
      env.cleanup();
    }
  });

  it('uses 18px inline editor with compact non-empty width and distinct text vs review/leader colors across themes', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    try {
      const p1 = env.sdk.getViewer().wcsToScreen(20, 20);
      const p2 = env.sdk.getViewer().wcsToScreen(50, 50);
      const p3 = env.sdk.getViewer().wcsToScreen(75, 65);

      // 1. Plain text inline editor: 18px font, brush color (red #f87171, NEVER white), compact width for 2 chars
      env.sdk.annotations.setActiveTool('text');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      const textTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(textTa.style.fontSize).toBe('18px');
      expect(textTa.style.color).toBe('#f87171');
      expect(textTa.style.color).not.toBe('#f2f4f8');
      expect(parseFloat(textTa.style.width)).toBeGreaterThanOrEqual(120);

      textTa.value = '你好';
      textTa.dispatchEvent('input');
      expect(parseFloat(textTa.style.width)).toBeLessThan(85);
      expect(parseFloat(textTa.style.width)).toBeGreaterThanOrEqual(40);

      env.sdk.annotations.setColor('blue');
      expect(textTa.style.color).toBe('#60a5fa');
      textTa.dispatchEvent('keydown', { key: 'Escape', isComposing: false });
      env.sdk.annotations.setColor('red');

      // 2. Review callout inline editor: 18px font, red border/caret + high-contrast text, compact width for 2 chars
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });
      const revTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(revTa.style.fontSize).toBe('18px');
      expect(revTa.style.borderColor).toBe('#f87171');
      expect(revTa.style.caretColor).toBe('#f87171');
      expect(revTa.style.color).toBe('#f2f4f8');
      expect(parseFloat(revTa.style.width)).toBeGreaterThanOrEqual(120);

      revTa.value = '好的';
      revTa.dispatchEvent('input');
      expect(parseFloat(revTa.style.width)).toBeLessThan(90);

      // Switching brush color changes border/caret only; text stays theme contrast
      env.sdk.annotations.setColor('emerald');
      expect(revTa.style.borderColor).toBe('#34d399');
      expect(revTa.style.caretColor).toBe('#34d399');
      expect(revTa.style.color).toBe('#f2f4f8');

      // Cycling background theme to light updates contrast text to #14171f and border to light emerald #059669
      const bgBtn = env.stage.querySelector('button[data-xcad-entry="bgColor"]')!;
      bgBtn.click();
      expect(revTa.style.borderColor).toBe('#059669');
      expect(revTa.style.color).toBe('#14171f');

      // Cycling to gray updates contrast text to #eef1f5
      bgBtn.click();
      expect(revTa.style.color).toBe('#eef1f5');
      revTa.dispatchEvent('keydown', { key: 'Escape', isComposing: false });

      // 3. Leader-arrow inline editor: border in brush color, text in theme contrast
      bgBtn.click(); // back to dark
      env.sdk.annotations.setColor('red');
      env.sdk.annotations.setActiveTool('leader-arrow');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const ldrTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      expect(ldrTa.style.fontSize).toBe('18px');
      expect(ldrTa.style.borderColor).toBe('#f87171');
      expect(ldrTa.style.color).toBe('#f2f4f8');
    } finally {
      env.cleanup();
    }
  });

  it('commits tight WCS text boxes and worldTextHeight=18/scale metadata for text, rev-cloud-leader, and leader-arrow', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (ev) => events.push(ev));
      const scale = env.sdk.getViewer().getCamera().scale;
      const expectedWth = 18 / scale;
      const p1 = env.sdk.getViewer().wcsToScreen(15, 15);
      const p2 = env.sdk.getViewer().wcsToScreen(50, 45);
      const p3 = env.sdk.getViewer().wcsToScreen(75, 65);

      // 1. Plain text commit ("你好"): tight top-left WCS box (padX=4, padY=2), worldTextHeight, NO contrast override
      env.sdk.annotations.setActiveTool('text');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      const textTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      textTa.value = '你好';
      textTa.dispatchEvent('input');
      textTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });

      expect(events).toHaveLength(1);
      const txtContent = events[0]!.data.content;
      expect(txtContent.worldTextHeight).toBeCloseTo(expectedWth, 6);
      expect(txtContent.fontSizePx).toBe(18);
      expect(txtContent.textColor).toBeUndefined();
      expect(txtContent.params[4]).toBe(0);
      const txtWpx = Math.abs(txtContent.params[2]! - txtContent.params[0]!) * scale;
      const txtHpx = Math.abs(txtContent.params[3]! - txtContent.params[1]!) * scale;
      expect(txtWpx).toBeGreaterThan(36);
      expect(txtWpx).toBeLessThan(65);
      expect(txtHpx).toBeCloseTo(24 + 4, 1);

      // 2. Review V2 commit ("你好", all-border): tight centered box (padX=10, padY=6), contrast textColor
      env.sdk.annotations.setActiveTool('rev-cloud-leader');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });
      const revTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      revTa.value = '你好';
      revTa.dispatchEvent('input');
      revTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });

      expect(events).toHaveLength(2);
      const revContent = events[1]!.data.content;
      expect(revContent.worldTextHeight).toBeCloseTo(expectedWth, 6);
      expect(revContent.fontSizePx).toBe(18);
      expect(revContent.borderStyle).toBe('all-border');
      expect(revContent.textColor).toBe('contrast');
      const revWpx = Math.abs(revContent.params[6]! - revContent.params[4]!) * scale;
      const revHpx = Math.abs(revContent.params[7]! - revContent.params[5]!) * scale;
      expect(revWpx).toBeGreaterThan(48);
      expect(revWpx).toBeLessThan(75);
      expect(revHpx).toBeCloseTo(24 + 12, 1);

      // 3. Review V2 commit ("好的", no-border): even tighter box (padX=4, padY=2)
      env.stage.querySelector('button[data-xcad-cmd="annotations"]')!.click();
      env.stage.querySelector('button[data-xcad-review-border="no-border"]')!.click();
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y });
      const revNoBorderTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      revNoBorderTa.value = '好的';
      revNoBorderTa.dispatchEvent('input');
      revNoBorderTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });

      expect(events).toHaveLength(3);
      const revNB = events[2]!.data.content;
      expect(revNB.borderStyle).toBe('no-border');
      expect(revNB.textColor).toBe('contrast');
      const revNBWpx = Math.abs(revNB.params[6]! - revNB.params[4]!) * scale;
      const revNBHpx = Math.abs(revNB.params[7]! - revNB.params[5]!) * scale;
      expect(revNBWpx).toBeLessThan(revWpx);
      expect(revNBHpx).toBeCloseTo(24 + 4, 1);

      // 4. Leader-arrow commit: worldTextHeight, fontSizePx=18, borderStyle='all-border', textColor='contrast'
      env.sdk.annotations.setActiveTool('leader-arrow');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const ldrTa = env.stage.querySelector('textarea[data-xcad-ann-text-input="1"]')!;
      ldrTa.value = '引线说明';
      ldrTa.dispatchEvent('input');
      ldrTa.dispatchEvent('keydown', { key: 'Enter', shiftKey: false, isComposing: false });

      expect(events).toHaveLength(4);
      const ldrContent = events[3]!.data.content;
      expect(ldrContent.worldTextHeight).toBeCloseTo(expectedWth, 6);
      expect(ldrContent.fontSizePx).toBe(18);
      expect(ldrContent.borderStyle).toBe('all-border');
      expect(ldrContent.textColor).toBe('contrast');
    } finally {
      env.cleanup();
    }
  });

  it('renders dynamic zoom-scaled sans-serif text, brush-colored plain text, theme-backed contrast review/leader callouts, bottom-border at visual bottom, and legacy box-height font inference', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    try {
      const baseScale = env.sdk.getViewer().getCamera().scale;
      const wth = 18 / baseScale;
      const bgBtn = env.stage.querySelector('button[data-xcad-entry="bgColor"]')!;

      type DrawOp =
        | { op: 'fillRect'; x: number; y: number; w: number; h: number; fillStyle: string }
        | { op: 'strokeRect'; x: number; y: number; w: number; h: number; strokeStyle: string }
        | { op: 'fillText'; text: string; x: number; y: number; font: string; fillStyle: string; baseline: string }
        | { op: 'line'; x0: number; y0: number; x1: number; y1: number; strokeStyle: string };

      const captureRender = (): DrawOp[] => {
        const ops: DrawOp[] = [];
        let curPath: Array<[number, number]> = [];
        const stack: Array<{ fillStyle: string; strokeStyle: string; font: string; textBaseline: string }> = [];
        const ctx: Record<string, unknown> = {
          fillStyle: '',
          strokeStyle: '',
          lineWidth: 1,
          globalAlpha: 1,
          font: '',
          textAlign: 'left',
          textBaseline: 'alphabetic',
          save: () => {
            stack.push({
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              font: String(ctx.font),
              textBaseline: String(ctx.textBaseline),
            });
          },
          restore: () => {
            const p = stack.pop();
            if (p) Object.assign(ctx, p);
          },
          beginPath: () => {
            curPath = [];
          },
          moveTo: (x: number, y: number) => {
            curPath.push([x, y]);
          },
          lineTo: (x: number, y: number) => {
            curPath.push([x, y]);
          },
          closePath: () => {},
          rect: () => {},
          clip: () => {},
          setLineDash: () => {},
          fill: () => {},
          stroke: () => {
            if (curPath.length === 2) {
              ops.push({
                op: 'line',
                x0: curPath[0]![0],
                y0: curPath[0]![1],
                x1: curPath[1]![0],
                y1: curPath[1]![1],
                strokeStyle: String(ctx.strokeStyle),
              });
            }
          },
          fillRect: (x: number, y: number, w: number, h: number) => {
            ops.push({ op: 'fillRect', x, y, w, h, fillStyle: String(ctx.fillStyle) });
          },
          strokeRect: (x: number, y: number, w: number, h: number) => {
            ops.push({ op: 'strokeRect', x, y, w, h, strokeStyle: String(ctx.strokeStyle) });
          },
          fillText: (text: string, x: number, y: number) => {
            ops.push({
              op: 'fillText',
              text,
              x,
              y,
              font: String(ctx.font),
              fillStyle: String(ctx.fillStyle),
              baseline: String(ctx.textBaseline),
            });
          },
        };
        env.sdk.annotations.renderOverlay(ctx as unknown as CanvasRenderingContext2D);
        return ops;
      };

      const boxH = 36 / baseScale;
      const boxW = 96 / baseScale;
      // Load plain text, all-border review V2, bottom-border review V2, leader-arrow, and legacy V2 without worldTextHeight
      env.sdk.annotations.show([
        {
          localId: 't1',
          content: {
            kind: 'text',
            params: [10, 80 - 28 / baseScale, 10 + 45 / baseScale, 80, 0],
            color: 'red',
            text: '红色文字',
            worldTextHeight: wth,
            fontSizePx: 18,
          },
        },
        {
          localId: 'r-all',
          content: {
            kind: 'rev-cloud-leader',
            params: [10, 5, 1, 0, 60, 60, 60 + boxW, 60 + boxH, 10, 10, 30, 30],
            color: 'red',
            text: '审图全框',
            worldTextHeight: wth,
            fontSizePx: 18,
            borderStyle: 'all-border',
            textColor: 'contrast',
          },
        },
        {
          localId: 'r-bot',
          content: {
            kind: 'rev-cloud-leader',
            params: [10, 5, 1, 1, 60, 20, 60 + boxW, 20 + boxH, 10, 10, 30, 30],
            color: 'blue',
            text: '审图底线',
            worldTextHeight: wth,
            fontSizePx: 18,
            borderStyle: 'bottom-border',
            textColor: 'contrast',
          },
        },
        {
          localId: 'ldr-1',
          content: {
            kind: 'leader-arrow',
            params: [5, 10, 20, 20, 40, 40],
            color: 'red',
            text: '引线框',
            worldTextHeight: wth,
            fontSizePx: 18,
            borderStyle: 'all-border',
            textColor: 'contrast',
          },
        },
        {
          localId: 'r-legacy',
          content: {
            kind: 'rev-cloud-leader',
            params: [10, 5, 1, 0, 20, 40, 20 + 140 / baseScale, 40 + 48 / baseScale, 10, 10, 30, 30],
            color: 'amber',
            text: '存量审图',
          },
        },
      ]);

      // 1. Dark theme checks
      const darkOps = captureRender();
      const plainTextOp = darkOps.find((o) => o.op === 'fillText' && o.text === '红色文字') as Extract<DrawOp, { op: 'fillText' }>;
      expect(plainTextOp).toBeTruthy();
      expect(plainTextOp.fillStyle).toBe('#f87171'); // Brush color, NEVER white!
      expect(plainTextOp.fillStyle).not.toBe('#f2f4f8');
      expect(plainTextOp.font).toContain('500 18px "Inter","Noto Sans SC"');
      expect(plainTextOp.font).not.toContain('13px sans-serif');

      const revAllTextOp = darkOps.find((o) => o.op === 'fillText' && o.text === '审图全框') as Extract<DrawOp, { op: 'fillText' }>;
      expect(revAllTextOp.fillStyle).toBe('#f2f4f8'); // High-contrast dark foreground
      expect(revAllTextOp.font).toContain('500 18px "Inter","Noto Sans SC"');
      expect(revAllTextOp.baseline).toBe('middle');
      expect(darkOps.some((o) => o.op === 'fillRect' && o.fillStyle === 'rgba(30,34,43,0.88)')).toBe(true);
      expect(darkOps.some((o) => o.op === 'strokeRect' && o.strokeStyle === '#f87171')).toBe(true);

      // Bottom-border line MUST be drawn at visual bottom (Math.max(c00.y, c11.y)) in screen Y-down coords
      const botC00 = env.sdk.getViewer().wcsToScreen(60, 20);
      const botC11 = env.sdk.getViewer().wcsToScreen(60 + boxW, 20 + boxH);
      const expectedBottomY = Math.max(botC00.y, botC11.y);
      const bottomLineOp = darkOps.find(
        (o) =>
          o.op === 'line' &&
          o.strokeStyle === '#60a5fa' &&
          Math.abs(o.y0 - expectedBottomY) < 1 &&
          Math.abs(o.y1 - expectedBottomY) < 1,
      );
      expect(bottomLineOp).toBeTruthy();

      // Leader-arrow renders contrast text with surface backing & brush border
      const ldrTextOp = darkOps.find((o) => o.op === 'fillText' && o.text === '引线框') as Extract<DrawOp, { op: 'fillText' }>;
      expect(ldrTextOp.fillStyle).toBe('#f2f4f8');
      expect(ldrTextOp.font).toContain('500 18px "Inter","Noto Sans SC"');

      // Legacy review without worldTextHeight infers font size from screen box height ((48-12)/1.32 ≈ 27px, NOT 13px)
      const legacyOp = darkOps.find((o) => o.op === 'fillText' && o.text === '存量审图') as Extract<DrawOp, { op: 'fillText' }>;
      expect(legacyOp.fillStyle).toBe('#f2f4f8');
      const legacyPx = Number.parseInt(legacyOp.font.match(/(\d+)px/)?.[1] ?? '0', 10);
      expect(legacyPx).toBeGreaterThanOrEqual(24);
      expect(legacyPx).toBeLessThanOrEqual(30);

      // 2. Light & Gray theme surface backing + contrast text + brush-colored plain text
      bgBtn.click(); // light
      const lightOps = captureRender();
      expect(lightOps.some((o) => o.op === 'fillRect' && o.fillStyle === 'rgba(255,255,255,0.92)')).toBe(true);
      expect((lightOps.find((o) => o.op === 'fillText' && o.text === '审图全框') as Extract<DrawOp, { op: 'fillText' }>).fillStyle).toBe('#14171f');
      expect((lightOps.find((o) => o.op === 'fillText' && o.text === '红色文字') as Extract<DrawOp, { op: 'fillText' }>).fillStyle).toBe('#dc2626');

      bgBtn.click(); // gray
      const grayOps = captureRender();
      expect(grayOps.some((o) => o.op === 'fillRect' && o.fillStyle === 'rgba(52,59,71,0.88)')).toBe(true);
      expect((grayOps.find((o) => o.op === 'fillText' && o.text === '审图全框') as Extract<DrawOp, { op: 'fillText' }>).fillStyle).toBe('#eef1f5');

      // 3. Dynamic zoom scaling: zooming 2x scales 18px -> 36px; tiny zoom 0.25x shrinks review text via fitToBox
      const cam = env.sdk.getViewer().getCamera();
      cam.scale = baseScale * 2;
      const zoomedInOps = captureRender();
      const zoomedInTxt = zoomedInOps.find((o) => o.op === 'fillText' && o.text === '红色文字') as Extract<DrawOp, { op: 'fillText' }>;
      expect(zoomedInTxt.font).toContain('500 36px "Inter","Noto Sans SC"');

      cam.scale = baseScale * 0.25;
      const zoomedOutOps = captureRender();
      const zoomedOutTxt = zoomedOutOps.find((o) => o.op === 'fillText' && o.text === '红色文字') as Extract<DrawOp, { op: 'fillText' }>;
      expect(zoomedOutTxt.font).toContain('500 10px "Inter","Noto Sans SC"'); // clamped at 10px for plain text
      const zoomedOutRev = zoomedOutOps.find((o) => o.op === 'fillText' && o.text === '审图全框') as Extract<DrawOp, { op: 'fillText' }>;
      const revTinyPx = Number.parseInt(zoomedOutRev.font.match(/(\d+)px/)?.[1] ?? '99', 10);
      expect(revTinyPx).toBeLessThan(10); // fitToBox shrinks below 10px to fit tiny box without overflow

      // 4. Historical bordered multiline text (params[4]=1) splits lines vertically & JSON own "__proto__" stays proto-safe
      cam.scale = baseScale;
      const parsedWithOwnProto = JSON.parse(
        JSON.stringify({
          localId: 't-hist-multi',
          content: {
            kind: 'text',
            params: [10, 10, 10 + 96 / baseScale, 10 + 48 / baseScale, 1],
            color: 'red',
            text: 'First\nSecond',
            worldTextHeight: wth,
            fontSizePx: 18,
          },
        }).replace('"fontSizePx":18', '"fontSizePx":18,"__proto__":{"customExt":"kept"}'),
      ) as XCadAnnotationEnvelope;
      env.sdk.annotations.show([parsedWithOwnProto]);
      const clonedContent = env.sdk.annotations.data[0]!.content as unknown as Record<string, unknown>;
      expect(Object.getPrototypeOf(clonedContent)).toBe(Object.prototype);
      expect((clonedContent as { customExt?: string }).customExt).toBeUndefined();
      expect(Object.prototype.hasOwnProperty.call(clonedContent, '__proto__')).toBe(true);
      expect(clonedContent['__proto__']).toEqual({ customExt: 'kept' });

      const histMultiOps = captureRender();
      const firstLineOp = histMultiOps.find((o) => o.op === 'fillText' && o.text === 'First') as Extract<DrawOp, { op: 'fillText' }>;
      const secondLineOp = histMultiOps.find((o) => o.op === 'fillText' && o.text === 'Second') as Extract<DrawOp, { op: 'fillText' }>;
      expect(firstLineOp).toBeTruthy();
      expect(secondLineOp).toBeTruthy();
      expect(secondLineOp.y).toBeGreaterThan(firstLineOp.y + 10);
    } finally {
      env.cleanup();
    }
  });

  it('supports press-and-drag (>=5px) and 2-click picking for arrow/line/rect/ellipse, and start-vertex click closure for rev-cloud-poly', async () => {
    const env = await setupSdk({ originX: 0, originY: 0 });
    try {
      const events: XCadAnnotationChangeEvent[] = [];
      env.sdk.on('annotationChange', (e) => events.push(e));
      const p1 = env.sdk.getViewer().wcsToScreen(15, 15);
      const p2 = env.sdk.getViewer().wcsToScreen(65, 55);
      const p3 = env.sdk.getViewer().wcsToScreen(20, 70);

      // 1. Press-and-drag (>= 5px) creates arrow, line, rect, ellipse and suppresses trailing synthetic click
      for (const kind of ['arrow', 'line', 'rect', 'ellipse'] as const) {
        const before = events.length;
        env.sdk.annotations.setActiveTool(kind);
        let pdStopped = false;
        env.canvas.dispatchEvent('pointerdown', {
          button: 0,
          pointerId: 50,
          clientX: p1.x,
          clientY: p1.y,
          stopImmediatePropagation: () => {
            pdStopped = true;
          },
        });
        expect(pdStopped).toBe(true);
        env.canvas.dispatchEvent('pointermove', { pointerId: 50, clientX: p2.x, clientY: p2.y });
        env.canvas.dispatchEvent('pointerup', { pointerId: 50, clientX: p2.x, clientY: p2.y });
        // Trailing synthetic click must be swallowed (must not start a new draft)
        env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
        expect(events.length).toBe(before + 1);
        expect(events[before]!.data.content.kind).toBe(kind);
      }

      // 2. Sub-5px pointerdown+pointerup preserves 2-click picking for rect
      const beforeClick = events.length;
      env.sdk.annotations.setActiveTool('rect');
      env.canvas.dispatchEvent('pointerdown', { button: 0, pointerId: 51, clientX: p1.x, clientY: p1.y });
      env.canvas.dispatchEvent('pointerup', { pointerId: 51, clientX: p1.x + 1, clientY: p1.y + 1 });
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y });
      expect(events.length).toBe(beforeClick);
      env.canvas.dispatchEvent('pointerdown', { button: 0, pointerId: 52, clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('pointerup', { pointerId: 52, clientX: p2.x, clientY: p2.y });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      expect(events.length).toBe(beforeClick + 1);
      expect(events[beforeClick]!.data.content.kind).toBe('rect');

      // 3. Clicking back near draftPoints[0] (within 10px) closes rev-cloud-poly when >= 3 vertices picked
      const beforeCloud = events.length;
      env.sdk.annotations.setActiveTool('rev-cloud-poly');
      env.canvas.dispatchEvent('click', { clientX: p1.x, clientY: p1.y, detail: 1 });
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y, detail: 1 });
      env.canvas.dispatchEvent('click', { clientX: p3.x, clientY: p3.y, detail: 1 });
      expect(events.length).toBe(beforeCloud);
      env.canvas.dispatchEvent('click', { clientX: p1.x + 4, clientY: p1.y - 3, detail: 1 });
      expect(events.length).toBe(beforeCloud + 1);
      expect(events[beforeCloud]!.data.content.kind).toBe('rev-cloud-poly');
      // Trailing detail=2 click from double-clicking start vertex must NOT start a stray 1-point draft
      env.canvas.dispatchEvent('click', { clientX: p1.x + 4, clientY: p1.y - 3, detail: 2 });
      expect(env.sdk.annotations._getLastDraftPoint()).toBeNull();
    } finally {
      env.cleanup();
    }
  });
});
