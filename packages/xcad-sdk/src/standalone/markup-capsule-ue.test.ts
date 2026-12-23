import { deflateSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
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
import {
  XCAD_SDK_SCOPED_CSS,
  XCadSDK,
  getSdkStrings,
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

async function buildModelCompactXcf(): Promise<ArrayBuffer> {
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
  linDv.setFloat32(12, 100, true);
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
  hdr.set([88, 67, 70, 49]);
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

function createMockGl(): WebGL2RenderingContext {
  return {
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
    getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 256 : p === 0x84e8 ? 4096 : 0),
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => ({}),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {},
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    getUniformLocation: () => ({}),
    createBuffer: () => ({}),
    deleteBuffer: () => {},
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: () => {},
    createVertexArray: () => ({}),
    deleteVertexArray: () => {},
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    createFramebuffer: () => ({}),
    deleteFramebuffer: () => {},
    bindFramebuffer: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    createRenderbuffer: () => ({}),
    deleteRenderbuffer: () => {},
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample: () => {},
    renderbufferStorage: () => {},
    createTexture: () => ({}),
    deleteTexture: () => {},
    activeTexture: () => {},
    bindTexture: () => {},
    pixelStorei: () => {},
    texParameteri: () => {},
    texImage2D: () => {},
    texSubImage2D: () => {},
    texImage3D: () => {},
    texSubImage3D: () => {},
    readPixels: () => {},
    viewport: () => {},
    scissor: () => {},
    enable: () => {},
    disable: () => {},
    colorMask: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    blendFunc: () => {},
    blendFuncSeparate: () => {},
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    useProgram: () => {},
    uniform1i: () => {},
    uniform1ui: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform3f: () => {},
    uniform4f: () => {},
    uniform4fv: () => {},
    uniformMatrix3fv: () => {},
    uniformMatrix4fv: () => {},
    drawArrays: () => {},
    drawArraysInstanced: () => {},
    blitFramebuffer: () => {},
    invalidateFramebuffer: () => {},
    checkFramebufferStatus: () => 0x8cd5,
    isContextLost: () => false,
    getExtension: () => null,
  } as unknown as WebGL2RenderingContext;
}

interface DrawOp {
  op: string;
  args: unknown[];
  fillStyle: string;
  strokeStyle: string;
  lineWidth: number;
}

class MiniEl {
  readonly tagName: string;
  className = '';
  title = '';
  type = '';
  value = '';
  src = '';
  alt = '';
  width = 800;
  height = 600;
  clientWidth = 800;
  clientHeight = 600;
  offsetWidth = 0;
  offsetHeight = 0;
  style: Record<string, string> & { setProperty?: (k: string, v: string) => void } = {};
  parentNode: MiniEl | null = null;
  readonly children: MiniEl[] = [];
  readonly attrs = new Map<string, string>();
  readonly listeners = new Map<string, Array<{ fn: (ev: unknown) => void; capture: boolean }>>();
  readonly ownerDocument: MiniDoc;
  readonly drawOps: DrawOp[] = [];
  private _text = '';
  private _ctx2d: Record<string, unknown> | null = null;
  private readonly glFactory: (() => WebGL2RenderingContext) | null;
  readonly classList: {
    add: (...c: string[]) => void;
    remove: (...c: string[]) => void;
    toggle: (c: string, force?: boolean) => void;
    contains: (c: string) => boolean;
  };

  constructor(tag: string, doc: MiniDoc, glFactory: (() => WebGL2RenderingContext) | null = null) {
    this.tagName = tag.toUpperCase();
    this.ownerDocument = doc;
    this.glFactory = glFactory;
    this.style.setProperty = (k: string, v: string) => {
      this.style[k] = v;
    };
    this.classList = {
      add: (...cls) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cls) s.add(c);
        this.className = Array.from(s).join(' ');
      },
      remove: (...cls) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cls) s.delete(c);
        this.className = Array.from(s).join(' ');
      },
      toggle: (c, force) => {
        const next = force !== undefined ? force : !this.classList.contains(c);
        if (next) this.classList.add(c);
        else this.classList.remove(c);
      },
      contains: (c) => this.className.split(/\s+/).filter(Boolean).includes(c),
    };
  }

  get childElementCount(): number {
    return this.children.length;
  }

  get textContent(): string {
    if (this._text) return this._text;
    return this.children.map((c) => c.textContent).join('');
  }
  set textContent(v: string) {
    this._text = String(v);
  }

  appendChild<T extends MiniEl>(child: T): T {
    child.parentNode = this;
    this.children.push(child);
    if (child.classList.contains('xcad-sdk-ann-capsule')) {
      const hasInspect = child.queryAll((e) => e.getAttribute('data-xcad-ann-action') === 'inspect').length > 0;
      child.offsetWidth = hasInspect ? 180 : 108;
      child.offsetHeight = 34;
    }
    return child;
  }

  remove(): void {
    if (!this.parentNode) return;
    const idx = this.parentNode.children.indexOf(this);
    if (idx >= 0) this.parentNode.children.splice(idx, 1);
    this.parentNode = null;
  }

  setAttribute(k: string, v: string): void {
    this.attrs.set(k, v);
    if (k === 'class') this.className = v;
  }

  getAttribute(k: string): string | null {
    return this.attrs.get(k) ?? null;
  }

  removeAttribute(k: string): void {
    this.attrs.delete(k);
  }

  addEventListener(type: string, fn: (ev: unknown) => void, opts?: boolean | { capture?: boolean }): void {
    const capture = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
    let list = this.listeners.get(type);
    if (!list) {
      list = [];
      this.listeners.set(type, list);
    }
    list.push({ fn, capture });
  }

  removeEventListener(type: string, fn: (ev: unknown) => void, opts?: boolean | { capture?: boolean }): void {
    const capture = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
    const list = this.listeners.get(type);
    if (!list) return;
    const idx = list.findIndex((e) => e.fn === fn && e.capture === capture);
    if (idx >= 0) list.splice(idx, 1);
  }

  dispatch(type: string, ev: Record<string, unknown> = {}): { propagationStopped: boolean } {
    const list = this.listeners.get(type) ?? [];
    const ordered = [...list.filter((e) => e.capture), ...list.filter((e) => !e.capture)];
    let immediateStopped = false;
    let propagationStopped = false;
    const wrapped = {
      button: 0,
      pointerId: 1,
      detail: 1,
      ...ev,
      target: ev.target ?? this,
      preventDefault: () => {},
      stopPropagation: () => {
        propagationStopped = true;
      },
      stopImmediatePropagation: () => {
        immediateStopped = true;
        propagationStopped = true;
      },
    };
    for (const entry of ordered) {
      if (immediateStopped) break;
      entry.fn(wrapped);
    }
    return { propagationStopped };
  }

  click(): void {
    this.dispatch('click', {});
  }

  getBoundingClientRect() {
    return { left: 0, top: 0, width: this.width, height: this.height, right: this.width, bottom: this.height };
  }

  queryAll(pred: (el: MiniEl) => boolean): MiniEl[] {
    const out: MiniEl[] = [];
    const walk = (node: MiniEl) => {
      for (const ch of node.children) {
        if (pred(ch)) out.push(ch);
        walk(ch);
      }
    };
    walk(this);
    return out;
  }

  getContext(id: string) {
    if (id === 'webgl2' && this.glFactory) return this.glFactory();
    if (id === '2d') {
      if (!this._ctx2d) {
        const stack: Array<{ fillStyle: string; strokeStyle: string; lineWidth: number }> = [];
        const ctx: Record<string, unknown> = {
          fillStyle: '#000',
          strokeStyle: '#000',
          lineWidth: 1,
          globalAlpha: 1,
          font: '',
          textAlign: 'left',
          textBaseline: 'alphabetic',
          save: () => {
            stack.push({
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            });
          },
          restore: () => {
            const prev = stack.pop();
            if (prev) Object.assign(ctx, prev);
          },
          clearRect: () => {
            this.drawOps.length = 0;
          },
          beginPath: () => {},
          closePath: () => {},
          moveTo: () => {},
          lineTo: () => {},
          rect: (x: number, y: number, w: number, h: number) =>
            this.drawOps.push({
              op: 'rect',
              args: [x, y, w, h],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          roundRect: (x: number, y: number, w: number, h: number) =>
            this.drawOps.push({
              op: 'roundRect',
              args: [x, y, w, h],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          clip: () => {},
          setLineDash: () => {},
          measureText: (t: string) => ({ width: t.length * 7 }),
          fill: () =>
            this.drawOps.push({
              op: 'fill',
              args: [],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          stroke: () =>
            this.drawOps.push({
              op: 'stroke',
              args: [],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          arc: (x: number, y: number, r: number) =>
            this.drawOps.push({
              op: 'arc',
              args: [x, y, r],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          fillRect: (x: number, y: number, w: number, h: number) =>
            this.drawOps.push({
              op: 'fillRect',
              args: [x, y, w, h],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          strokeRect: (x: number, y: number, w: number, h: number) =>
            this.drawOps.push({
              op: 'strokeRect',
              args: [x, y, w, h],
              fillStyle: String(ctx.fillStyle),
              strokeStyle: String(ctx.strokeStyle),
              lineWidth: Number(ctx.lineWidth),
            }),
          fillText: () => {},
        };
        this._ctx2d = ctx;
      }
      return this._ctx2d;
    }
    return null;
  }
}

class MiniDoc {
  readonly head: MiniEl;
  readonly body: MiniEl;
  readonly documentElement: MiniEl;
  readonly defaultView: MiniEl;
  private readonly glFactory: () => WebGL2RenderingContext;
  private readonly listeners = new Map<string, Array<(ev: unknown) => void>>();

  constructor(glFactory: () => WebGL2RenderingContext) {
    this.glFactory = glFactory;
    this.documentElement = new MiniEl('html', this, glFactory);
    this.head = new MiniEl('head', this, glFactory);
    this.body = new MiniEl('body', this, glFactory);
    this.defaultView = new MiniEl('window', this, null);
    this.documentElement.appendChild(this.head);
    this.documentElement.appendChild(this.body);
  }

  createElement(tag: string): MiniEl {
    return new MiniEl(tag, this, tag.toLowerCase() === 'canvas' ? this.glFactory : null);
  }

  createElementNS(_ns: string, tag: string): MiniEl {
    return new MiniEl(tag, this, null);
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
}

describe('Markup Selection Capsule UE (2B + 3B) — Cycle 1: unified capsule, zero parrot toast, centering & top-edge flip', () => {
  it('renders [kind | delete] without box-in-box or toast for text/stamp/rev-cloud-leader/rect, [图片 | 查看照片 delete] for photo-pin, centers accurately and flips below near top edge', async () => {
    expect((REMIX_ICON_PATHS as Record<string, string>)['deleteBin']).toBeTruthy();
    expect(getSdkStrings('zh').annViewPhoto).toBe('查看照片');
    expect(getSdkStrings('en').annViewPhoto).toBe('View photos');
    expect(getSdkStrings('zh-tw').annViewPhoto).toBe('查看照片');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-cap-btn');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-cap-label');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-cap-sep');

    const buf = await buildModelCompactXcf();
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const toastEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'toast')[0]!;

    try {
      await sdk.render(buf);
      const envelopes: XCadAnnotationEnvelope[] = [
        { localId: 'ann-text', kind: 'text', content: { kind: 'text', params: [30, 40, 60, 55, 0], text: '你好' } },
        { localId: 'ann-stamp', kind: 'stamp', content: { kind: 'stamp', params: [50, 50, 12, 0, 0], stampTitle: '合格' } },
        {
          localId: 'ann-review',
          kind: 'rev-cloud-leader',
          content: { kind: 'rev-cloud-leader', params: [4, 3, 1, 0, 62, 42, 82, 54, 20, 35, 45, 55], text: '好的' },
        },
        { localId: 'ann-rect', kind: 'rect', content: { kind: 'rect', params: [20, 20, 70, 50] } },
        {
          localId: 'ann-photo-empty',
          kind: 'photo-pin',
          content: { kind: 'photo-pin', params: [40, 40, 6] },
        },
        {
          localId: 'ann-photo-full',
          kind: 'photo-pin',
          content: {
            kind: 'photo-pin',
            params: [40, 40, 6],
            attachments: [{ imageUrl: 'data:image/png;base64,AAA=', caption: '现场照' }],
          },
        },
      ];
      sdk.annotations.show(envelopes);

      const expectedLabels: Record<string, string> = {
        'ann-text': '文字',
        'ann-stamp': '图章',
        'ann-review': '审图',
        'ann-rect': '矩形',
        'ann-photo-empty': '图片',
      };
      for (const [id, label] of Object.entries(expectedLabels)) {
        expect(sdk.annotations.select(id)).toBe(true);
        const cap = stage.queryAll((el) => el.getAttribute('data-xcad-ann-capsule') === '1')[0]!;
        expect(cap).toBeTruthy();
        expect(cap.getAttribute('role')).toBe('toolbar');
        expect(cap.getAttribute('aria-label')).toBe(label);
        expect(cap.queryAll((el) => el.classList.contains('xcad-sdk-cap-label'))[0]?.textContent).toBe(label);
        expect(cap.queryAll((el) => el.classList.contains('xcad-sdk-cap-sep'))).toHaveLength(1);
        // Zero box-in-box .xcad-sdk-btn and zero inspect button on non-photo (or empty photo without hook)
        expect(cap.queryAll((el) => el.classList.contains('xcad-sdk-btn'))).toHaveLength(0);
        expect(cap.queryAll((el) => el.getAttribute('data-xcad-ann-action') === 'inspect')).toHaveLength(0);
        const delBtn = cap.queryAll((el) => el.getAttribute('data-xcad-ann-action') === 'delete')[0]!;
        expect(delBtn.classList.contains('xcad-sdk-cap-btn')).toBe(true);
        expect(delBtn.classList.contains('is-danger')).toBe(true);
        expect(delBtn.textContent).toBe('删除');
        expect(delBtn.queryAll((el) => el.tagName === 'SVG')).toHaveLength(1);
        // pointerdown stops propagation on capsule
        expect(cap.dispatch('pointerdown').propagationStopped).toBe(true);
        expect(toastEl.classList.contains('is-open')).toBe(false);
      }

      // Photo-pin with attachment shows [图片 | 查看照片 · 删除] and opens lightbox
      expect(sdk.annotations.select('ann-photo-full')).toBe(true);
      const photoCap = stage.queryAll((el) => el.getAttribute('data-xcad-ann-capsule') === '1')[0]!;
      const inspectBtn = photoCap.queryAll((el) => el.getAttribute('data-xcad-ann-action') === 'inspect')[0]!;
      expect(inspectBtn).toBeTruthy();
      expect(inspectBtn.classList.contains('xcad-sdk-cap-btn')).toBe(true);
      expect(inspectBtn.textContent).toBe('查看照片');
      expect(inspectBtn.queryAll((el) => el.tagName === 'SVG')).toHaveLength(1);
      inspectBtn.click();
      expect(stage.queryAll((el) => el.getAttribute('data-xcad-ann-lightbox') === '1')).toHaveLength(1);
      expect(toastEl.classList.contains('is-open')).toBe(false);

      // Centering & top-edge auto-flip: rect near top of viewport (screen y ~ 10px) flips BELOW bbox
      const viewer = sdk.getViewer();
      const topLeftW = viewer.screenToWcs(300, 10);
      const botRightW = viewer.screenToWcs(420, 50);
      sdk.annotations.show([
        {
          localId: 'ann-top-edge',
          kind: 'rect',
          content: { kind: 'rect', params: [topLeftW.x, botRightW.y, botRightW.x, topLeftW.y] },
        },
      ]);
      expect(sdk.annotations.select('ann-top-edge')).toBe(true);
      const topCap = stage.queryAll((el) => el.getAttribute('data-xcad-ann-capsule') === '1')[0]!;
      // Center of [300..420] is 360; capW = 108 -> left = round(360 - 54) = 306
      expect(Number.parseInt(topCap.style.left, 10)).toBeCloseTo(306, 0);
      // Top of bbox is 10px -> 10 - 34 - 8 < 8 -> flips below to 50 + 8 = 58px!
      expect(Number.parseInt(topCap.style.top, 10)).toBeGreaterThanOrEqual(56);
    } finally {
      sdk.destroy();
    }
  });
});

describe('Markup Selection Capsule UE (2B + 3B) — Cycle 2: theme-aware blue circle/square grips, hidden center dot & whole-box drag', () => {
  it('draws #60a5fa/#2563eb circle/square grips with theme backdrop halo, hides center dot on text/stamp/rev-cloud-leader, and supports smooth >=3px whole-box drag without jump or false modify', async () => {
    const buf = await buildModelCompactXcf();
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvas = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlay = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

    try {
      await sdk.render(buf);
      const viewer = sdk.getViewer();

      // 1. Rect grips in dark theme: 8x8 corner/edge squares + r=4.5 center circle in #60a5fa with #111318 halo (lw 1.6), zero #f59e0b
      sdk.annotations.show([
        { localId: 'r1', kind: 'rect', content: { kind: 'rect', params: [20, 20, 70, 60] } },
      ]);
      expect(sdk.annotations.select('r1')).toBe(true);
      const darkBlueRects = overlay.drawOps.filter(
        (o) => o.op === 'fillRect' && o.fillStyle === '#60a5fa' && o.args[2] === 8 && o.args[3] === 8,
      );
      const darkBlueArcs = overlay.drawOps.filter(
        (o) => o.op === 'arc' && o.fillStyle === '#60a5fa' && o.strokeStyle === '#111318' && o.lineWidth === 1.6 && o.args[2] === 4.5,
      );
      expect(darkBlueRects.length).toBeGreaterThanOrEqual(4);
      expect(darkBlueArcs.length).toBe(1);
      expect(overlay.drawOps.some((o) => o.fillStyle === '#f59e0b')).toBe(false);

      // Cycle to light theme -> #2563eb fill + #f8f9fa halo
      const bgBtn = stage.queryAll((el) => el.getAttribute('data-xcad-bg-mode') !== null)[0]!;
      bgBtn.click();
      expect(
        overlay.drawOps.some(
          (o) => o.op === 'arc' && o.fillStyle === '#2563eb' && o.strokeStyle === '#f8f9fa' && o.args[2] === 4.5,
        ),
      ).toBe(true);
      // Cycle to gray theme -> #60a5fa fill + #252a32 halo
      bgBtn.click();
      expect(
        overlay.drawOps.some(
          (o) => o.op === 'arc' && o.fillStyle === '#60a5fa' && o.strokeStyle === '#252a32' && o.args[2] === 4.5,
        ),
      ).toBe(true);
      // Cycle back to dark
      bgBtn.click();

      // 2. Hidden center dots on text, stamp, and rev-cloud-leader
      sdk.annotations.show([
        { localId: 't1', kind: 'text', content: { kind: 'text', params: [20, 20, 60, 40, 0], text: '你好' } },
        { localId: 's1', kind: 'stamp', content: { kind: 'stamp', params: [50, 50, 12, 0, 0], stampTitle: '合格' } },
        {
          localId: 'rv1',
          kind: 'rev-cloud-leader',
          content: { kind: 'rev-cloud-leader', params: [4, 3, 1, 0, 65, 35, 90, 50, 10, 20, 40, 50], text: '好的' },
        },
      ]);

      // Text: 2 corner resize squares visible, ZERO center r=4.5 circle grip!
      expect(sdk.annotations.select('t1')).toBe(true);
      expect(overlay.drawOps.filter((o) => o.op === 'fillRect' && o.fillStyle === '#60a5fa' && o.args[2] === 8)).toHaveLength(2);
      expect(overlay.drawOps.filter((o) => o.op === 'arc' && o.fillStyle === '#60a5fa' && o.args[2] === 4.5)).toHaveLength(0);

      // Stamp: outer radius/rotate circles (2) visible, center (50,50) circle hidden!
      expect(sdk.annotations.select('s1')).toBe(true);
      const stampCenterPx = viewer.wcsToScreen(50, 50);
      const stampArcs = overlay.drawOps.filter((o) => o.op === 'arc' && o.fillStyle === '#60a5fa' && o.args[2] === 4.5);
      expect(stampArcs).toHaveLength(2);
      expect(
        stampArcs.some(
          (o) => Math.hypot((o.args[0] as number) - stampCenterPx.x, (o.args[1] as number) - stampCenterPx.y) < 2,
        ),
      ).toBe(false);

      // Rev-cloud-leader V2: 4 cloud corner squares visible, text-box center (77.5, 42.5) and cloud center hidden!
      expect(sdk.annotations.select('rv1')).toBe(true);
      const tbCenterPx = viewer.wcsToScreen(77.5, 42.5);
      const rvSquares = overlay.drawOps.filter((o) => o.op === 'fillRect' && o.fillStyle === '#60a5fa' && o.args[2] === 8);
      expect(rvSquares).toHaveLength(4);
      expect(
        rvSquares.some(
          (o) => Math.hypot((o.args[0] as number) + 4 - tbCenterPx.x, (o.args[1] as number) + 4 - tbCenterPx.y) < 2,
        ),
      ).toBe(false);
      expect(overlay.drawOps.filter((o) => o.op === 'arc' && o.fillStyle === '#60a5fa' && o.args[2] === 4.5)).toHaveLength(0);

      // 3. Whole-box smooth drag translation on text (grab off-center inside box, plain click < 3px does NOT emit modify; >= 3px drag shifts by exact delta with zero jump!)
      const events: XCadAnnotationChangeEvent[] = [];
      sdk.on('annotationChange', (e) => events.push(e));
      expect(sdk.annotations.select('t1')).toBe(true);
      const grabPt = viewer.wcsToScreen(26, 26); // off-center inside [20..60, 20..40]
      // Plain click (< 3px movement) -> 0 modify events
      canvas.dispatch('pointerdown', { pointerId: 31, clientX: grabPt.x, clientY: grabPt.y });
      canvas.dispatch('pointermove', { pointerId: 31, clientX: grabPt.x + 1, clientY: grabPt.y + 1 });
      canvas.dispatch('pointerup', { pointerId: 31, clientX: grabPt.x + 1, clientY: grabPt.y + 1 });
      expect(events).toHaveLength(0);

      // Real drag by +40px right, -20px up
      const wBefore = viewer.screenToWcs(grabPt.x, grabPt.y);
      const wAfter = viewer.screenToWcs(grabPt.x + 40, grabPt.y - 20);
      const expectedDx = wAfter.x - wBefore.x;
      const expectedDy = wAfter.y - wBefore.y;
      canvas.dispatch('pointerdown', { pointerId: 32, clientX: grabPt.x, clientY: grabPt.y });
      canvas.dispatch('pointermove', { pointerId: 32, clientX: grabPt.x + 40, clientY: grabPt.y - 20 });
      canvas.dispatch('pointerup', { pointerId: 32, clientX: grabPt.x + 40, clientY: grabPt.y - 20 });
      expect(events).toHaveLength(1);
      expect(events[0]!.action).toBe('modify');
      const movedTextParams = events[0]!.data.content.params;
      expect(movedTextParams[0]!).toBeCloseTo(20 + expectedDx, 3);
      expect(movedTextParams[1]!).toBeCloseTo(20 + expectedDy, 3);
      expect(movedTextParams[2]!).toBeCloseTo(60 + expectedDx, 3);
      expect(movedTextParams[3]!).toBeCloseTo(40 + expectedDy, 3);

      // 4. Whole-box drag on stamp & rev-cloud-leader text box
      expect(sdk.annotations.select('s1')).toBe(true);
      const stampGrab = viewer.wcsToScreen(54, 52); // off-center inside radius 12
      const sw0 = viewer.screenToWcs(stampGrab.x, stampGrab.y);
      const sw1 = viewer.screenToWcs(stampGrab.x + 30, stampGrab.y);
      canvas.dispatch('pointerdown', { pointerId: 33, clientX: stampGrab.x, clientY: stampGrab.y });
      canvas.dispatch('pointermove', { pointerId: 33, clientX: stampGrab.x + 30, clientY: stampGrab.y });
      canvas.dispatch('pointerup', { pointerId: 33, clientX: stampGrab.x + 30, clientY: stampGrab.y });
      expect(events).toHaveLength(2);
      expect(events[1]!.data.content.params[0]!).toBeCloseTo(50 + (sw1.x - sw0.x), 3);
      expect(events[1]!.data.content.params[1]!).toBeCloseTo(50 + (sw1.y - sw0.y), 3);

      expect(sdk.annotations.select('rv1')).toBe(true);
      const rvGrab = viewer.wcsToScreen(70, 40); // off-center inside opinion box [65..90, 35..50]
      const rw0 = viewer.screenToWcs(rvGrab.x, rvGrab.y);
      const rw1 = viewer.screenToWcs(rvGrab.x, rvGrab.y - 24);
      canvas.dispatch('pointerdown', { pointerId: 34, clientX: rvGrab.x, clientY: rvGrab.y });
      canvas.dispatch('pointermove', { pointerId: 34, clientX: rvGrab.x, clientY: rvGrab.y - 24 });
      canvas.dispatch('pointerup', { pointerId: 34, clientX: rvGrab.x, clientY: rvGrab.y - 24 });
      expect(events).toHaveLength(3);
      const movedRv = events[2]!.data.content.params;
      expect(movedRv[4]!).toBeCloseTo(65 + (rw1.x - rw0.x), 3);
      expect(movedRv[5]!).toBeCloseTo(35 + (rw1.y - rw0.y), 3);
      // Cloud region stayed anchored
      expect(movedRv[8]!).toBeCloseTo(10, 3);
    } finally {
      sdk.destroy();
    }
  });
});

describe('Markup Selection Capsule UE (2B + 3B) — Cycle 3: unified measurement selection capsule', () => {
  it('renders [测量长度 | 🗑 删除] and updates dynamically to [测量面积 | 🗑 删除] when switching selected measure cards', async () => {
    const buf = await buildModelCompactXcf();
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvas = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlay = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

    try {
      await sdk.render(buf);
      const viewer = sdk.getViewer();

      // Open measures popover (defaults to length tool) -> measure 2 points
      stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
      canvas.dispatch('click', { clientX: 120, clientY: 220, detail: 1 });
      canvas.dispatch('click', { clientX: 280, clientY: 220, detail: 1 });

      // Pick area tool -> measure 3 vertices + dblclick
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
      canvas.dispatch('click', { clientX: 420, clientY: 220, detail: 1 });
      canvas.dispatch('click', { clientX: 580, clientY: 220, detail: 1 });
      canvas.dispatch('click', { clientX: 580, clientY: 360, detail: 1 });
      canvas.dispatch('dblclick', { defaultPrevented: false });

      const cards = overlay.drawOps
        .filter((o) => o.op === 'roundRect')
        .map((o) => o.args as [number, number, number, number]);
      expect(cards).toHaveLength(2);
      const [lenCard, areaCard] = cards as [[number, number, number, number], [number, number, number, number]];

      // Click length card pill
      canvas.dispatch('pointerdown', { pointerId: 41, clientX: lenCard[0] + 10, clientY: lenCard[1] + 10 });
      doc.defaultView.dispatch('pointerup', { pointerId: 41 });
      const cap1 = stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')[0]!;
      expect(cap1).toBeTruthy();
      expect(cap1.getAttribute('role')).toBe('toolbar');
      expect(cap1.queryAll((el) => el.classList.contains('xcad-sdk-cap-label'))[0]?.textContent).toBe('测量长度');
      expect(cap1.queryAll((el) => el.classList.contains('xcad-sdk-cap-sep'))).toHaveLength(1);
      expect(cap1.queryAll((el) => el.classList.contains('xcad-sdk-btn'))).toHaveLength(0);
      const delBtn = cap1.queryAll((el) => el.getAttribute('data-xcad-measure-action') === 'delete')[0]!;
      expect(delBtn.classList.contains('xcad-sdk-cap-btn')).toBe(true);
      expect(delBtn.classList.contains('is-danger')).toBe(true);
      expect(delBtn.textContent).toBe('删除');
      expect(delBtn.queryAll((el) => el.tagName === 'SVG')).toHaveLength(1);

      // Click area card pill -> same capsule dynamically updates label to '测量面积'
      canvas.dispatch('pointerdown', { pointerId: 42, clientX: areaCard[0] + 10, clientY: areaCard[1] + 10 });
      doc.defaultView.dispatch('pointerup', { pointerId: 42 });
      const cap2 = stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')[0]!;
      expect(cap2.queryAll((el) => el.classList.contains('xcad-sdk-cap-label'))[0]?.textContent).toBe('测量面积');
      expect(cap2.getAttribute('aria-label')).toBe('测量面积');
    } finally {
      sdk.destroy();
    }
  });
});

describe('Markup Selection Capsule UE (2B + 3B) — Cycle 4: Codex review edge cases (hidden guard, overlap precedence, rotated screenBox hit, bottom-edge clamp)', () => {
  it('enforces foreground overlap precedence, rotated view screenBox body-drag hit, visible guard, and bottom-edge capsule clamp', async () => {
    const buf = await buildModelCompactXcf();
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvas = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;

    try {
      await sdk.render(buf);
      const viewer = sdk.getViewer();
      const events: XCadAnnotationChangeEvent[] = [];
      sdk.on('annotationChange', (e) => events.push(e));

      // 1. Overlapping foreground photo-pin on top of selected text -> clicking foreground pin selects pin instead of hijacking into background text drag
      sdk.annotations.show([
        { localId: 'bg-text', kind: 'text', content: { kind: 'text', params: [20, 20, 80, 50, 0], text: '背景文字' } },
        { localId: 'fg-pin', kind: 'photo-pin', content: { kind: 'photo-pin', params: [50, 35, 6] } },
      ]);
      expect(sdk.annotations.select('bg-text')).toBe(true);
      const pinPt = viewer.wcsToScreen(50, 35);
      canvas.dispatch('pointerdown', { pointerId: 51, clientX: pinPt.x, clientY: pinPt.y });
      canvas.dispatch('pointerup', { pointerId: 51, clientX: pinPt.x, clientY: pinPt.y });
      canvas.dispatch('click', { clientX: pinPt.x, clientY: pinPt.y });
      expect(sdk.annotations.getSelectedId()).toBe('fg-pin');
      expect(events).toHaveLength(0);

      // 2. Rotated view (45 deg): screen-space AABB corner outside axis-aligned WCS box still initiates smooth whole-box drag
      sdk.annotations.show([
        { localId: 'rot-text', kind: 'text', content: { kind: 'text', params: [30, 30, 70, 50, 0], text: '旋转文字' } },
      ]);
      viewer.setViewRotationRad(Math.PI / 4);
      expect(sdk.annotations.select('rot-text')).toBe(true);
      // Compute screenBox of [30,30,70,50] under 45-deg rotation and pick a point inside screenBox that is outside unrotated WCS box
      const corners = [
        viewer.wcsToScreen(30, 30),
        viewer.wcsToScreen(70, 30),
        viewer.wcsToScreen(70, 50),
        viewer.wcsToScreen(30, 50),
      ];
      const minSx = Math.min(...corners.map((c) => c.x));
      const minSy = Math.min(...corners.map((c) => c.y));
      // Top-left of screenBox is inside rendered screenBox but outside the rotated WCS rect!
      const rotGrabX = minSx + 2;
      const rotGrabY = minSy + 2;
      canvas.dispatch('pointerdown', { pointerId: 52, clientX: rotGrabX, clientY: rotGrabY });
      canvas.dispatch('pointermove', { pointerId: 52, clientX: rotGrabX + 25, clientY: rotGrabY });
      canvas.dispatch('pointerup', { pointerId: 52, clientX: rotGrabX + 25, clientY: rotGrabY });
      expect(events).toHaveLength(1);
      expect(events[0]!.action).toBe('modify');
      viewer.setViewRotationRad(0);

      // 3. Hidden annotations guard: setVisible(false) prevents dragging invisible selected markup
      expect(sdk.annotations.select('rot-text')).toBe(true);
      sdk.annotations.setVisible(false);
      const tPt = viewer.wcsToScreen(50, 40);
      canvas.dispatch('pointerdown', { pointerId: 53, clientX: tPt.x, clientY: tPt.y });
      canvas.dispatch('pointermove', { pointerId: 53, clientX: tPt.x + 30, clientY: tPt.y });
      canvas.dispatch('pointerup', { pointerId: 53, clientX: tPt.x + 30, clientY: tPt.y });
      expect(events).toHaveLength(1);
      sdk.annotations.setVisible(true);

      // 4. Bottom-edge capsule clamp: markup panned below bottom edge (bt > stageH) still clamps top <= stageH - capH - 8
      const lowTopW = viewer.screenToWcs(300, 720);
      const lowBotW = viewer.screenToWcs(400, 760);
      sdk.annotations.show([
        {
          localId: 'low-rect',
          kind: 'rect',
          content: { kind: 'rect', params: [lowTopW.x, lowBotW.y, lowBotW.x, lowTopW.y] },
        },
      ]);
      expect(sdk.annotations.select('low-rect')).toBe(true);
      const lowCap = stage.queryAll((el) => el.getAttribute('data-xcad-ann-capsule') === '1')[0]!;
      expect(Number.parseInt(lowCap.style.top, 10)).toBeLessThanOrEqual(stage.clientHeight - 34 - 8);
    } finally {
      sdk.destroy();
    }
  });
});

describe('Markup Selection Capsule UE (2B + 3B) — Cycle 5: PR #78 CodeRabbit fixes (general _store hidden-grip precedence & showIncrement capsule refresh)', () => {
  it('lets a foreground body hit outrank a background hidden center grip even when unselected, and refreshes selection capsule when showIncrement adds photos', async () => {
    const buf = await buildModelCompactXcf();
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvas = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;

    try {
      await sdk.render(buf);
      const viewer = sdk.getViewer();

      // 1. Background text [20, 20, 80, 50] (hidden center grip at 50,35) behind foreground line (20,35)-(80,35) (body passes through 50,35, NOT a grip!)
      // Wait: line midpoint (50,35) is Move grip; use diagonal/shifted line (10,35)-(70,35) whose Move grip is at (40,35), so (50,35) is pure body hit on fg-line!
      sdk.annotations.show([
        { localId: 'bg-text-2', kind: 'text', content: { kind: 'text', params: [20, 20, 80, 50, 0], text: '底层文字' } },
        { localId: 'fg-line', kind: 'line', content: { kind: 'line', params: [10, 35, 70, 35] } },
      ]);
      const pt = viewer.wcsToScreen(50, 35);
      canvas.dispatch('click', { clientX: pt.x, clientY: pt.y });
      expect(sdk.annotations.getSelectedId()).toBe('fg-line');

      // 2. Selected empty photo-pin gains 查看照片 button when showIncrement adds attachments
      sdk.annotations.show([
        { localId: 'pin-inc', kind: 'photo-pin', content: { kind: 'photo-pin', params: [40, 40, 6] } },
      ]);
      expect(sdk.annotations.select('pin-inc')).toBe(true);
      expect(stage.queryAll((el) => el.getAttribute('data-xcad-ann-action') === 'inspect')).toHaveLength(0);

      sdk.annotations.showIncrement({
        localId: 'pin-inc',
        kind: 'photo-pin',
        content: {
          kind: 'photo-pin',
          params: [40, 40, 6],
          attachments: [{ imageUrl: 'data:image/png;base64,BBB=', caption: '后补照片' }],
        },
      });
      const inspectBtn = stage.queryAll((el) => el.getAttribute('data-xcad-ann-action') === 'inspect')[0]!;
      expect(inspectBtn).toBeTruthy();
      expect(inspectBtn.textContent).toBe('查看照片');
      inspectBtn.click();
      const lbImg = stage.queryAll((el) => el.getAttribute('data-xcad-lightbox-img') === '1')[0]!;
      expect(lbImg.src).toBe('data:image/png;base64,BBB=');
    } finally {
      sdk.destroy();
    }
  });
});
