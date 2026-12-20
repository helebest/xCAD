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

      // Verify HUD exposes all 17 MarkupKind tools
      const annBtn = env.stage.querySelector('button[data-xcad-cmd="annotations"]')!;
      annBtn.click();
      for (const kind of MARKUP_KINDS) {
        expect(env.stage.querySelector(`button[data-xcad-ann-tool="${kind}"]`)).not.toBeNull();
      }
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

      // Built-in text popover (when hook unset)
      delete env.sdk.annotations.textHooks.onInputText;
      env.canvas.dispatchEvent('click', { clientX: p2.x, clientY: p2.y });
      const textInput = env.stage.querySelector('input[data-xcad-ann-text-input="1"]')!;
      expect(textInput).not.toBeNull();
      textInput.value = '内置弹窗文字';
      env.stage.querySelector('button[data-xcad-ann-confirm="1"]')!.click();
      expect(events[1]!.data.content.text).toBe('内置弹窗文字');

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
});
