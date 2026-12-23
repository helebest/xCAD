import { deflateSync } from 'node:zlib';
import { describe, expect, it, vi } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_ACTIVE,
  LAYOUT_FLAG_UCSICON_OFF,
  SUBFRAME_KIND_LOD0,
  SUBFRAME_KIND_TILE,
  XCF_HEADER_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LAYM_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_SUBF_RECORD_BYTES,
  XCF_TIL0_RECORD_BYTES,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import {
  XCAD_SDK_SCOPED_CSS,
  XCadClient,
  XCadSDK,
  XCadViewer,
  getSdkStrings,
  resolveStandaloneXcfSource,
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

function makeHeadChunk(layoutKind = 0): Uint8Array {
  const head = new Uint8Array(64);
  const dv = new DataView(head.buffer);
  dv.setFloat64(0, 0, true);
  dv.setFloat64(8, 0, true);
  dv.setFloat64(16, 100, true);
  dv.setFloat64(24, 100, true);
  dv.setFloat32(48, 1.0, true);
  dv.setUint16(52, 4, true);
  dv.setUint8(54, 1);
  dv.setUint8(55, layoutKind);
  dv.setUint16(58, 3, true);
  return head;
}

function makeLineChunk(p0: [number, number], p1: [number, number], order = 1): Uint8Array {
  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const dv = new DataView(lin.buffer);
  dv.setFloat32(0, p0[0], true);
  dv.setFloat32(4, p0[1], true);
  dv.setFloat32(8, p1[0], true);
  dv.setFloat32(12, p1[1], true);
  lin[16] = 255;
  lin[17] = 255;
  lin[18] = 255;
  lin[19] = 255;
  dv.setUint16(20, 0, true);
  dv.setUint32(24, order & XCF_MAX_DRAW_ORDER, true);
  return lin;
}

async function finalizeFrame(
  mode: number,
  chunks: Uint8Array[],
  compression: 'raw' | 'deflate' = 'deflate',
): Promise<{
  bytes: Uint8Array;
  buffer: ArrayBuffer;
  lo: number;
  hi: number;
  rawLo: number;
  rawHi: number;
  rawLen: number;
}> {
  const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
  const raw = new Uint8Array(rawLen);
  let off = 0;
  for (const c of chunks) {
    raw.set(c, off);
    off += c.byteLength;
  }
  const rawHdr = new Uint8Array(XCF_HEADER_BYTES);
  rawHdr.set([88, 67, 70, 49]);
  const rawDv = new DataView(rawHdr.buffer);
  rawDv.setUint16(4, 1, true);
  rawDv.setUint16(6, mode & 0x0f, true);
  rawDv.setUint32(8, chunks.length, true);
  rawDv.setUint32(12, rawLen, true);
  const [rawLo, rawHi] = await computeXcfRawChecksumParts(rawHdr, raw);

  const compCode = compression === 'deflate' ? 1 : 0;
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  hdr.set([88, 67, 70, 49]);
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, (mode & 0x0f) | (compCode << 4), true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);
  const body = compression === 'deflate' ? new Uint8Array(deflateSync(raw)) : raw;
  const bytes = new Uint8Array(XCF_HEADER_BYTES + body.byteLength);
  bytes.set(hdr, 0);
  bytes.set(body, XCF_HEADER_BYTES);
  return { bytes, buffer: bytes.buffer, lo, hi, rawLo, rawHi, rawLen };
}

async function buildCompactXcf(opts: {
  activeIndex?: 0 | 1;
  ucsIconOff?: boolean;
  paperName?: string;
} = {}): Promise<ArrayBuffer> {
  const activeIndex = opts.activeIndex ?? 0;
  const paperName = opts.paperName ?? 'Layout1';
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
  const [lay1Off, lay1Len] = pushStr(paperName);
  const [lay1GlobalOff, lay1GlobalLen] = pushStr('*Paper_Space');
  const strPool = new Uint8Array(strLen);
  let sp = 0;
  for (const p of strParts) {
    strPool.set(p, sp);
    sp += p.byteLength;
  }

  const lay0 = new Uint8Array(2 * XCF_LAY0_RECORD_BYTES);
  const layDv = new DataView(lay0.buffer);
  layDv.setUint32(32, lay0Off, true);
  layDv.setUint32(36, lay0Len, true);
  layDv.setUint32(40, 1, true);
  layDv.setUint16(44, 0, true);
  lay0[46] = 0;
  lay0[47] = (activeIndex === 0 ? LAYOUT_FLAG_ACTIVE : 0) | (opts.ucsIconOff && activeIndex === 0 ? LAYOUT_FLAG_UCSICON_OFF : 0);

  const l1 = XCF_LAY0_RECORD_BYTES;
  layDv.setUint32(l1 + 32, lay1Off, true);
  layDv.setUint32(l1 + 36, lay1Len, true);
  layDv.setUint32(l1 + 40, 1, true);
  layDv.setUint16(l1 + 44, 1, true);
  lay0[l1 + 46] = 1;
  lay0[l1 + 47] = (activeIndex === 1 ? LAYOUT_FLAG_ACTIVE : 0) | (opts.ucsIconOff && activeIndex === 1 ? LAYOUT_FLAG_UCSICON_OFF : 0);

  const laym = new Uint8Array(2 * XCF_LAYM_RECORD_BYTES);
  const laymDv = new DataView(laym.buffer);
  laymDv.setBigUint64(0, 0x1fn, true);
  laymDv.setUint32(8, lay0GlobalOff, true);
  laymDv.setUint32(12, lay0GlobalLen, true);
  laymDv.setBigUint64(16, 0x2an, true);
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

  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', makeHeadChunk(activeIndex === 1 ? 1 : 0));
  pushChunk(chunks, 'STR0', strPool);
  pushChunk(chunks, 'LAY0', lay0);
  pushChunk(chunks, 'LAYM', laym);
  pushChunk(chunks, 'LYR0', lyr);
  pushChunk(chunks, 'LIN0', makeLineChunk([0, 0], [80, 40], 1));
  return (await finalizeFrame(XCF_MODE_COMPACT, chunks, 'deflate')).buffer;
}

async function buildProgressiveArchiveXcf(): Promise<{
  bytes: Uint8Array;
  lod0End: number;
}> {
  const tileChunks: Uint8Array[] = [];
  pushChunk(tileChunks, 'HEAD', makeHeadChunk(0));
  pushChunk(tileChunks, 'LIN0', makeLineChunk([20, 20], [90, 90], 2));
  const tile0 = await finalizeFrame(XCF_MODE_PROGRESSIVE_TILE, tileChunks, 'raw');

  const lod0Chunks: Uint8Array[] = [];
  pushChunk(lod0Chunks, 'HEAD', makeHeadChunk(0));
  pushChunk(lod0Chunks, 'STR0', new TextEncoder().encode('0'));
  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const lyrDv = new DataView(lyr.buffer);
  lyrDv.setUint32(0, 0, true);
  lyrDv.setUint32(4, 1, true);
  lyrDv.setUint16(16, 0, true);
  lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);
  pushChunk(lod0Chunks, 'LYR0', lyr);
  pushChunk(lod0Chunks, 'LIN0', makeLineChunk([0, 0], [50, 50], 1));
  const til = new Uint8Array(XCF_TIL0_RECORD_BYTES);
  const tilDv = new DataView(til.buffer);
  tilDv.setFloat32(0, 0, true);
  tilDv.setFloat32(4, 0, true);
  tilDv.setFloat32(8, 100, true);
  tilDv.setFloat32(12, 100, true);
  tilDv.setUint32(16, 0, true);
  tilDv.setUint32(20, 1, true);
  tilDv.setUint32(24, tile0.rawLen, true);
  tilDv.setUint32(28, 1, true);
  tilDv.setUint32(32, tile0.rawLo, true);
  tilDv.setUint32(36, tile0.rawHi, true);
  tilDv.setUint16(40, 0, true);
  pushChunk(lod0Chunks, 'TIL0', til);
  const lod0 = await finalizeFrame(XCF_MODE_PROGRESSIVE_LOD0, lod0Chunks, 'deflate');

  const subfLen = 2 * XCF_SUBF_RECORD_BYTES;
  const subfChunkLen = 8 + align8(subfLen);
  const blobChunkStart = XCF_HEADER_BYTES + subfChunkLen;
  const lod0Offset = blobChunkStart + 8;
  const tile0Offset = lod0Offset + lod0.bytes.byteLength;
  const blobPayloadLen = lod0.bytes.byteLength + tile0.bytes.byteLength;
  const totalRawLen = subfChunkLen + 8 + align8(blobPayloadLen);

  const archive = new Uint8Array(XCF_HEADER_BYTES + totalRawLen);
  const adv = new DataView(archive.buffer);
  archive.set([88, 67, 70, 49]);
  adv.setUint16(4, 1, true);
  adv.setUint16(6, XCF_MODE_PROGRESSIVE_ARCHIVE, true);
  adv.setUint32(8, 2, true);
  adv.setUint32(12, totalRawLen, true);

  archive.set([83, 85, 66, 70], 32);
  adv.setUint32(36, subfLen, true);
  const entries = [
    { offset: lod0Offset, frame: lod0, tileId: 0, kind: SUBFRAME_KIND_LOD0 },
    { offset: tile0Offset, frame: tile0, tileId: 0, kind: SUBFRAME_KIND_TILE },
  ];
  entries.forEach((e, i) => {
    const o = 40 + i * XCF_SUBF_RECORD_BYTES;
    adv.setBigUint64(o, BigInt(e.offset), true);
    adv.setUint32(o + 8, e.frame.bytes.byteLength, true);
    adv.setUint32(o + 12, e.frame.rawLen, true);
    adv.setUint32(o + 16, e.frame.lo, true);
    adv.setUint32(o + 20, e.frame.hi, true);
    adv.setFloat32(o + 24, 0, true);
    adv.setFloat32(o + 28, 0, true);
    adv.setFloat32(o + 32, 100, true);
    adv.setFloat32(o + 36, 100, true);
    adv.setUint32(o + 40, 0, true);
    adv.setUint16(o + 44, e.tileId, true);
    archive[o + 46] = e.kind;
  });

  archive.set([66, 76, 79, 66], blobChunkStart);
  adv.setUint32(blobChunkStart + 4, blobPayloadLen, true);
  archive.set(lod0.bytes, lod0Offset);
  archive.set(tile0.bytes, tile0Offset);

  const [outerLo, outerHi] = await computeXcfRawChecksumParts(
    archive.subarray(0, XCF_HEADER_BYTES),
    archive.subarray(XCF_HEADER_BYTES),
  );
  adv.setUint32(16, outerLo, true);
  adv.setUint32(20, outerHi, true);
  return { bytes: archive, lod0End: lod0Offset + lod0.bytes.byteLength };
}

function createMockGl(): WebGL2RenderingContext {
  const gl = {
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
  };
  return gl as unknown as WebGL2RenderingContext;
}

function createMockCanvas(gl: WebGL2RenderingContext): HTMLCanvasElement {
  return {
    width: 800,
    height: 600,
    clientWidth: 800,
    clientHeight: 600,
    style: {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600 }),
    getContext: (id: string) => (id === 'webgl2' ? gl : null),
    addEventListener: () => {},
    removeEventListener: () => {},
  } as unknown as HTMLCanvasElement;
}

interface Mock2dOp {
  op: string;
  args: unknown[];
  strokeStyle: string;
  fillStyle: string;
  globalAlpha: number;
  lineWidth: number;
}

class MiniEl {
  readonly tagName: string;
  className = '';
  title = '';
  type = '';
  value = '';
  width = 800;
  height = 600;
  clientWidth = 800;
  clientHeight = 600;
  style: Record<string, string> = {};
  parentNode: MiniEl | null = null;
  readonly children: MiniEl[] = [];
  readonly attrs = new Map<string, string>();
  readonly listeners = new Map<string, Array<{ fn: (ev: unknown) => void; capture: boolean }>>();
  readonly ownerDocument: MiniDoc;
  readonly drawOps: Mock2dOp[] = [];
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
    if (k === 'title') this.title = v;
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

  click(): void {
    const list = this.listeners.get('click') ?? [];
    for (const entry of list) {
      entry.fn({ preventDefault: () => {}, stopPropagation: () => {}, stopImmediatePropagation: () => {} });
    }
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
        const stack: Array<{ strokeStyle: string; fillStyle: string; globalAlpha: number; lineWidth: number }> = [];
        const ctx: Record<string, unknown> = {
          strokeStyle: '#000',
          fillStyle: '#000',
          globalAlpha: 1,
          lineWidth: 1,
          lineCap: 'butt',
          lineJoin: 'miter',
          font: '',
          textAlign: 'left',
          textBaseline: 'alphabetic',
          save: () => {
            stack.push({
              strokeStyle: String(ctx.strokeStyle),
              fillStyle: String(ctx.fillStyle),
              globalAlpha: Number(ctx.globalAlpha),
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
          beginPath: () => this.drawOps.push({ op: 'beginPath', args: [], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          closePath: () => this.drawOps.push({ op: 'closePath', args: [], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          moveTo: (x: number, y: number) => this.drawOps.push({ op: 'moveTo', args: [x, y], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          lineTo: (x: number, y: number) => this.drawOps.push({ op: 'lineTo', args: [x, y], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          stroke: () => this.drawOps.push({ op: 'stroke', args: [], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          fill: (...args: unknown[]) => this.drawOps.push({ op: 'fill', args, strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          fillText: (text: string, x: number, y: number) => this.drawOps.push({ op: 'fillText', args: [text, x, y], strokeStyle: String(ctx.strokeStyle), fillStyle: String(ctx.fillStyle), globalAlpha: Number(ctx.globalAlpha), lineWidth: Number(ctx.lineWidth) }),
          arc: () => {},
          rect: () => {},
          fillRect: () => {},
          strokeRect: () => {},
          setLineDash: () => {},
          measureText: (txt: string) => ({ width: txt.length * 7 }),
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
  private readonly glFactory: () => WebGL2RenderingContext;
  private readonly listeners = new Map<string, Array<(ev: unknown) => void>>();

  constructor(glFactory: () => WebGL2RenderingContext) {
    this.glFactory = glFactory;
    this.documentElement = new MiniEl('html', this, glFactory);
    this.head = new MiniEl('head', this, glFactory);
    this.body = new MiniEl('body', this, glFactory);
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

describe('QA-1223 Cycle 1: XCadClient.fetchLayoutXcf streaming download progress', () => {
  it('streams chunks with Content-Length, handles missing Content-Length as null, and falls back to arrayBuffer()', async () => {
    const chunkA = new Uint8Array([1, 2, 3, 4]);
    const chunkB = new Uint8Array([5, 6, 7, 8, 9, 10]);
    const expected = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    const makeStreamResponse = (contentLength: string | null): Response => {
      const stream = new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(chunkA);
          controller.enqueue(chunkB);
          controller.close();
        },
      });
      return new Response(stream, {
        status: 200,
        headers: contentLength !== null ? { 'Content-Length': contentLength } : {},
      });
    };

    const fetchWithLen = vi.fn(async () => makeStreamResponse(String(expected.byteLength)));
    const clientA = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: fetchWithLen as unknown as typeof fetch,
    });
    const eventsA: Array<[number, number | null]> = [];
    const bufA = await clientA.fetchLayoutXcf(
      '/api/v1/drawings/d1/layouts/l1/xcf',
      20,
      undefined,
      (loaded, total) => {
        eventsA.push([loaded, total]);
      },
    );
    expect(Array.from(new Uint8Array(bufA))).toEqual(Array.from(expected));
    expect(eventsA).toEqual([
      [4, 10],
      [10, 10],
    ]);

    const fetchNoLen = vi.fn(async () => makeStreamResponse(null));
    const clientB = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: fetchNoLen as unknown as typeof fetch,
    });
    const eventsB: Array<[number, number | null]> = [];
    const bufB = await clientB.fetchLayoutXcf(
      '/api/v1/drawings/d1/layouts/l1/xcf',
      20,
      undefined,
      (loaded, total) => {
        eventsB.push([loaded, total]);
      },
    );
    expect(Array.from(new Uint8Array(bufB))).toEqual(Array.from(expected));
    expect(eventsB).toEqual([
      [4, null],
      [10, null],
    ]);

    const fetchFallback = vi.fn(
      async () =>
        ({
          ok: true,
          status: 200,
          headers: new Headers(),
          body: null,
          arrayBuffer: async () => expected.buffer.slice(0),
        }) as unknown as Response,
    );
    const clientC = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: fetchFallback as unknown as typeof fetch,
    });
    const eventsC: Array<[number, number | null]> = [];
    const bufC = await clientC.fetchLayoutXcf(
      '/api/v1/drawings/d1/layouts/l1/xcf',
      20,
      undefined,
      (loaded, total) => {
        eventsC.push([loaded, total]);
      },
    );
    expect(Array.from(new Uint8Array(bufC))).toEqual(Array.from(expected));
    expect(eventsC).toEqual([[10, 10]]);
  });
});

describe('QA-1223 Cycle 2: StandaloneXcfLoadProgress across standalone-loader and viewer', () => {
  it('reports 206 Range & 200 ReadableStream download progress (using lod0End for ProgressiveArchive) and decode 90% in viewer', async () => {
    const { bytes: archiveBytes, lod0End } = await buildProgressiveArchiveXcf();

    // 1. 206 Partial Content ProgressiveArchive where initial probe returns header+SUBF only
    const rangeEvents: Array<{ phase: string; loadedBytes: number; totalBytes: number | null; percent: number | null }> = [];
    const fetch206 = vi.fn(async (_url: string | URL | Request, init?: RequestInit) => {
      const rangeHeader = (init?.headers as Record<string, string> | undefined)?.Range ?? '';
      const m = /^bytes=(\d+)-(\d+)$/.exec(rangeHeader);
      const start = Number(m?.[1] ?? 0);
      // Cap initial probe to 160 bytes so Lod0 must be fetched in a second Range call
      const requestedEnd = Number(m?.[2] ?? archiveBytes.byteLength - 1);
      const end = start === 0 ? Math.min(159, requestedEnd, archiveBytes.byteLength - 1) : Math.min(requestedEnd, archiveBytes.byteLength - 1);
      const slice = archiveBytes.slice(start, end + 1);
      return new Response(slice, {
        status: 206,
        headers: {
          'Content-Range': `bytes ${start}-${end}/${archiveBytes.byteLength}`,
          'Content-Length': String(slice.byteLength),
        },
      });
    });

    const resolved206 = await resolveStandaloneXcfSource('https://cdn.example/demo.xcf', {
      fetchImpl: fetch206 as unknown as typeof fetch,
      onProgress: (p) => rangeEvents.push(p),
    });
    expect(resolved206.kind).toBe('progressiveArchive');
    if (resolved206.kind === 'progressiveArchive') resolved206.cancel();
    expect(rangeEvents.some((e) => e.phase === 'download' && e.totalBytes === lod0End)).toBe(true);
    expect(rangeEvents[rangeEvents.length - 1]?.percent).toBe(82);

    // 2. 200 OK ReadableStream ProgressiveArchive: target switches to lod0End and stops after Lod0 resolves
    const streamEvents: Array<{ phase: string; loadedBytes: number; totalBytes: number | null; percent: number | null }> = [];
    let pushTail!: () => void;
    const fetch200Stream = vi.fn(async () => {
      const stream = new ReadableStream<Uint8Array>({
        start(controller) {
          const mid = Math.floor(lod0End / 2);
          controller.enqueue(archiveBytes.slice(0, mid));
          controller.enqueue(archiveBytes.slice(mid, lod0End));
          pushTail = () => {
            controller.enqueue(archiveBytes.slice(lod0End));
            controller.close();
          };
        },
      });
      return new Response(stream, {
        status: 200,
        headers: { 'Content-Length': String(archiveBytes.byteLength) },
      });
    });

    const resolved200 = await resolveStandaloneXcfSource('https://cdn.example/stream.xcf', {
      fetchImpl: fetch200Stream as unknown as typeof fetch,
      onProgress: (p) => streamEvents.push(p),
    });
    expect(resolved200.kind).toBe('progressiveArchive');
    const countBeforeTail = streamEvents.length;
    expect(streamEvents.some((e) => e.phase === 'download' && e.totalBytes === lod0End && e.percent === 82)).toBe(true);
    // Streaming remaining tile bytes after Lod0 resolved must not emit stale onProgress callbacks
    pushTail();
    await new Promise((r) => setTimeout(r, 15));
    expect(streamEvents.length).toBe(countBeforeTail);
    if (resolved200.kind === 'progressiveArchive') resolved200.cancel();

    // 3. XCadViewer.loadStandaloneXcf emits { phase: 'decode', percent: 90 } before decode/mount
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);
    const viewerEvents: Array<{ phase: string; loadedBytes: number; totalBytes: number | null; percent: number | null }> = [];
    const viewer = new XCadViewer(createMockCanvas(createMockGl()), { disableWorker: true });
    try {
      await viewer.loadStandaloneXcf('https://cdn.example/compact.xcf', {
        fetchImpl: (async () =>
          new Response(compactBytes, {
            status: 200,
            headers: { 'Content-Length': String(compactBytes.byteLength) },
          })) as unknown as typeof fetch,
        onProgress: (p) => viewerEvents.push(p),
      });
      expect(viewerEvents.some((e) => e.phase === 'download')).toBe(true);
      expect(viewerEvents.some((e) => e.phase === 'decode' && e.percent === 90)).toBe(true);
    } finally {
      viewer.dispose();
    }
  });
});

describe('QA-1223 Cycle 3: XCadSDK.render() automatic progress card, host yield, race guard & error notice', () => {
  it('auto-shows and advances progress card during render(), yields when host opened Tips or autoTips=false, ignores AbortError, and shows clear error UI on failure', async () => {
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);

    // i18n loadFailed strings
    expect(getSdkStrings('en').loadFailed).toBe('Failed to load drawing');
    expect(getSdkStrings('zh').loadFailed).toBe('图纸加载失败');
    expect(getSdkStrings('zh-tw').loadFailed).toBe('圖紙載入失敗');

    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const progressEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;
    const msgEl = progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-msg'))[0]!;
    const toastEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'toast')[0]!;

    try {
      // 1. Auto progress during render(url) with custom progressLabel, opens mid-load and closes on completion
      let seenOpenDuringFetch = false;
      let seenLabel = '';
      await sdk.render('https://cdn.example/auto.xcf', {
        progressLabel: '正在打开一层平面图',
        fetchImpl: (async () => {
          seenOpenDuringFetch = progressEl.classList.contains('is-open');
          seenLabel = msgEl.textContent;
          return new Response(compactBytes, {
            status: 200,
            headers: { 'Content-Length': String(compactBytes.byteLength) },
          });
        }) as unknown as typeof fetch,
      });
      expect(seenOpenDuringFetch).toBe(true);
      expect(seenLabel).toBe('正在打开一层平面图');
      expect(progressEl.classList.contains('is-open')).toBe(false);

      // 2. Host pre-opens Tips.showProgress -> render() yields completely (does not override label or close early)
      sdk.Tips.showProgress('宿主自定义事务', 35);
      await sdk.render(compactBuf.slice(0));
      expect(progressEl.classList.contains('is-open')).toBe(true);
      expect(msgEl.textContent).toBe('宿主自定义事务');
      sdk.Tips.closeProgress();

      // 3. Per-call autoTips: false -> never opens progress card
      let openedWhenDisabled = false;
      await sdk.render('https://cdn.example/quiet.xcf', {
        autoTips: false,
        fetchImpl: (async () => {
          openedWhenDisabled = progressEl.classList.contains('is-open');
          return new Response(compactBytes, { status: 200 });
        }) as unknown as typeof fetch,
      });
      expect(openedWhenDisabled).toBe(false);

      // 4. Failure when an active drawing is already on stage -> closes progress & shows 5s error toast
      await expect(
        sdk.render('https://cdn.example/missing.xcf', {
          fetchImpl: (async () => new Response('Not Found', { status: 404 })) as unknown as typeof fetch,
        }),
      ).rejects.toThrow(/404/);
      expect(progressEl.classList.contains('is-open')).toBe(false);
      expect(toastEl.classList.contains('is-open')).toBe(true);
      expect(toastEl.classList.contains('is-error')).toBe(true);
      expect(toastEl.textContent).toContain('图纸加载失败');
    } finally {
      sdk.destroy();
    }

    // 5. Failure on fresh empty stage (NO previously loaded drawing) -> persistent & dismissible error card, cleared on close or next render()
    const doc2 = new MiniDoc(() => createMockGl());
    const container2 = doc2.createElement('div');
    doc2.body.appendChild(container2);
    const sdk2 = new XCadSDK({
      container: container2 as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage2 = sdk2.getStageElement() as unknown as MiniEl;
    const progressEl2 = stage2.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;
    try {
      await expect(
        sdk2.render('https://cdn.example/404.xcf', {
          fetchImpl: (async () => new Response('Not Found', { status: 404 })) as unknown as typeof fetch,
        }),
      ).rejects.toThrow(/404/);
      expect(progressEl2.classList.contains('is-open')).toBe(false);
      const errorEl = stage2.queryAll((el) => el.getAttribute('data-xcad-tips') === 'error')[0]!;
      expect(errorEl).toBeTruthy();
      expect(errorEl.classList.contains('is-open')).toBe(true);
      expect(errorEl.textContent).toContain('图纸加载失败');
      expect(errorEl.textContent).toContain('404');

      // Dismiss via close button
      const closeBtn = errorEl.queryAll((el) => el.getAttribute('data-xcad-error-close') === '1')[0]!;
      expect(closeBtn).toBeTruthy();
      closeBtn.click();
      expect(errorEl.classList.contains('is-open')).toBe(false);

      // Fail again, then next render() clears error card automatically
      await expect(
        sdk2.render('https://cdn.example/corrupt.xcf', {
          fetchImpl: (async () => new Response(new Uint8Array([1, 2, 3, 4]), { status: 200 })) as unknown as typeof fetch,
        }),
      ).rejects.toThrow();
      expect(errorEl.classList.contains('is-open')).toBe(true);

      // AbortError is ignored silently without showing error UI
      const ac = new AbortController();
      ac.abort();
      await expect(sdk2.render('https://cdn.example/aborted.xcf', { signal: ac.signal })).rejects.toMatchObject({
        name: 'AbortError',
      });
      expect(errorEl.classList.contains('is-open')).toBe(false);

      // Concurrent render() race guard: older render finishing late must not close newer render's progress
      let resolveSlow!: (r: Response) => void;
      const slowPromise = sdk2.render('https://cdn.example/slow.xcf', {
        fetchImpl: (() =>
          new Promise<Response>((res) => {
            resolveSlow = res;
          })) as unknown as typeof fetch,
      });
      await new Promise((r) => setTimeout(r, 5));
      let resolveFast!: (r: Response) => void;
      const fastPromise = sdk2.render('https://cdn.example/fast.xcf', {
        progressLabel: '新请求加载中',
        fetchImpl: (() =>
          new Promise<Response>((res) => {
            resolveFast = res;
          })) as unknown as typeof fetch,
      });
      await new Promise((r) => setTimeout(r, 5));
      // Fail the older slow request while newer fast request is still in-flight
      resolveSlow(new Response('Not Found', { status: 404 }));
      await expect(slowPromise).rejects.toThrow();
      // Newer progress card must STILL be open and NO error card shown!
      expect(progressEl2.classList.contains('is-open')).toBe(true);
      expect(errorEl.classList.contains('is-open')).toBe(false);
      // Finish newer fast request cleanly
      resolveFast(new Response(compactBytes, { status: 200 }));
      await fastPromise;
      expect(progressEl2.classList.contains('is-open')).toBe(false);
      expect(errorEl.classList.contains('is-open')).toBe(false);

      // Scoped CSS tokens for error card & error toast
      expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-error-card');
      expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-toast.is-error');
    } finally {
      sdk2.destroy();
    }
  });
});

describe('QA-1223 Cycle 4: XCadSDK bottom-left $UCSICON coordinate axes & paper set-square', () => {
  it('draws model-space X/Y axes (updating with rotation & theme), paper-space set-square, and suppresses when unloaded or LAYOUT_FLAG_UCSICON_OFF', async () => {
    const modelBuf = await buildCompactXcf({ activeIndex: 0, ucsIconOff: false });
    const paperBuf = await buildCompactXcf({ activeIndex: 1, ucsIconOff: false });
    const offBuf = await buildCompactXcf({ activeIndex: 0, ucsIconOff: true });

    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const overlay = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

    try {
      // 1. Before any layout is loaded: no UCSICON drawn
      expect(overlay.drawOps.filter((o) => o.op === 'fillText')).toHaveLength(0);

      // 2. Model Space: draws X/Y labels + origin square + axes/arrowheads
      await sdk.render(modelBuf);
      const modelTexts = overlay.drawOps.filter((o) => o.op === 'fillText');
      expect(modelTexts.map((o) => o.args[0])).toEqual(['X', 'Y']);
      const darkStroke = overlay.drawOps.find((o) => o.op === 'stroke')!;
      expect(darkStroke.strokeStyle).toBe('#9aa3b2');
      const xPos0 = modelTexts[0]!.args.slice(1) as [number, number];

      // View rotation rotates axis label positions while keeping labels upright
      sdk.getViewer().setViewRotationRad(Math.PI / 2);
      const rotTexts = overlay.drawOps.filter((o) => o.op === 'fillText');
      expect(rotTexts.map((o) => o.args[0])).toEqual(['X', 'Y']);
      const xPosRot = rotTexts[0]!.args.slice(1) as [number, number];
      expect(xPosRot[0]).not.toBeCloseTo(xPos0[0], 1);
      expect(xPosRot[1]).not.toBeCloseTo(xPos0[1], 1);

      // 3. Paper Space: draws 30-60-90 double set-square with translucent blue fill('evenodd') & stroke, no X/Y text
      await sdk.render(paperBuf);
      expect(overlay.drawOps.filter((o) => o.op === 'fillText')).toHaveLength(0);
      const paperFill = overlay.drawOps.find((o) => o.op === 'fill' && o.args[0] === 'evenodd');
      const paperStroke = overlay.drawOps.find((o) => o.op === 'stroke');
      expect(paperFill).toBeTruthy();
      expect(paperFill!.fillStyle).toBe('#60a5fa');
      expect(paperStroke!.strokeStyle).toBe('#60a5fa');

      // Cycle theme to light -> paper icon adapts to #2563eb
      const bgBtn = stage.queryAll((el) => el.getAttribute('data-xcad-bg-mode') !== null)[0]!;
      bgBtn.click();
      const lightPaperStroke = overlay.drawOps.find((o) => o.op === 'stroke');
      expect(lightPaperStroke!.strokeStyle).toBe('#2563eb');

      // 4. LAYOUT_FLAG_UCSICON_OFF suppresses UCSICON completely
      await sdk.render(offBuf);
      expect(overlay.drawOps.filter((o) => o.op === 'fillText')).toHaveLength(0);
      expect(overlay.drawOps.filter((o) => o.op === 'stroke')).toHaveLength(0);
    } finally {
      sdk.destroy();
    }
  });
});

describe('QA-1223 Cycle 5: XCadSDK layout dropdown long Chinese layout name single-line ellipsis', () => {
  it('renders layout names with xcad-sdk-layer-name ellipsis class and full-name title tooltip', async () => {
    const longName = '海绵城市低影响开发雨水系统总平面及溢流井详图布置方案A1加长版';
    const buf = await buildCompactXcf({ activeIndex: 1, paperName: longName });
    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;

    try {
      await sdk.render(buf);
      const layoutBtn = stage.queryAll((el) => el.getAttribute('data-xcad-capsule') === 'layout')[0]!;
      layoutBtn.click();

      const rows = stage.queryAll((el) => el.classList.contains('xcad-sdk-layout-row'));
      expect(rows.length).toBe(2);
      const longRow = rows.find((r) => r.textContent.includes(longName))!;
      expect(longRow).toBeTruthy();
      const nameSpan = longRow.queryAll((el) => el.tagName === 'SPAN')[0]!;
      expect(nameSpan.classList.contains('xcad-sdk-layer-name')).toBe(true);
      expect(nameSpan.getAttribute('title')).toBe(longName);
      expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-layer-name');
      expect(XCAD_SDK_SCOPED_CSS).toContain('text-overflow:ellipsis');
    } finally {
      sdk.destroy();
    }
  });
});

describe('QA-1223 Cycle 6: Codex review P1/P2 regressions (superseded autoTips:false, URL redaction, viewer onProgress guard)', () => {
  it('closes SDK-owned progress when superseded by autoTips:false while preserving host-owned progress, and redacts signed URL query/userinfo from error UI', async () => {
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);

    const doc = new MiniDoc(() => createMockGl());
    const container = doc.createElement('div');
    doc.body.appendChild(container);
    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const progressEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;

    try {
      // 1. P1: In-flight render() opens SDK-owned progress; superseded by render(..., { autoTips: false }) -> closes overlay
      let resolveFirst!: (r: Response) => void;
      const first = sdk.render('https://cdn.example/first.xcf', {
        fetchImpl: (() =>
          new Promise<Response>((res) => {
            resolveFirst = res;
          })) as unknown as typeof fetch,
      });
      await new Promise((r) => setTimeout(r, 5));
      expect(progressEl.classList.contains('is-open')).toBe(true);

      await sdk.render(compactBuf.slice(0), { autoTips: false });
      expect(progressEl.classList.contains('is-open')).toBe(false);

      resolveFirst(new Response(compactBytes, { status: 200 }));
      await first;
      expect(progressEl.classList.contains('is-open')).toBe(false);

      // Host-owned progress is still preserved even when render() passes autoTips: false
      sdk.Tips.showProgress('宿主事务中', 50);
      await sdk.render(compactBuf.slice(0), { autoTips: false });
      expect(progressEl.classList.contains('is-open')).toBe(true);
      sdk.Tips.closeProgress();
    } finally {
      sdk.destroy();
    }

    // 2. P2: Redact query, fragment, and userinfo from signed URLs in error card and error toast
    const doc2 = new MiniDoc(() => createMockGl());
    const container2 = doc2.createElement('div');
    doc2.body.appendChild(container2);
    const sdk2 = new XCadSDK({
      container: container2 as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage2 = sdk2.getStageElement() as unknown as MiniEl;
    try {
      const signedUrl = 'https://alice:secret@cdn.example/artifacts/a1.xcf?exp=1799999999&sig=deadbeef#top';
      await expect(
        sdk2.render(signedUrl, {
          fetchImpl: (async () => new Response('Forbidden', { status: 403 })) as unknown as typeof fetch,
        }),
      ).rejects.toThrow(/sig=deadbeef/);
      const errorEl = stage2.queryAll((el) => el.getAttribute('data-xcad-tips') === 'error')[0]!;
      expect(errorEl.classList.contains('is-open')).toBe(true);
      expect(errorEl.textContent).toContain('https://cdn.example/artifacts/a1.xcf');
      expect(errorEl.textContent).not.toContain('deadbeef');
      expect(errorEl.textContent).not.toContain('secret');
      expect(errorEl.textContent).not.toContain('exp=');
    } finally {
      sdk2.destroy();
    }
  });

  it('guards XCadViewer.loadStandaloneXcf onProgress against superseded/disposed loads and cancels progressive archive stream if decode onProgress throws', async () => {
    const { bytes: archiveBytes, lod0End } = await buildProgressiveArchiveXcf();
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);

    // 1. Throwing inside decode onProgress cancels the progressive archive stream
    let streamCancelled = false;
    const viewer1 = new XCadViewer(createMockCanvas(createMockGl()), { disableWorker: true });
    try {
      const fetchStream = vi.fn(async () => {
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(archiveBytes.slice(0, lod0End));
          },
          cancel() {
            streamCancelled = true;
          },
        });
        return new Response(stream, {
          status: 200,
          headers: { 'Content-Length': String(archiveBytes.byteLength) },
        });
      });

      await expect(
        viewer1.loadStandaloneXcf('https://cdn.example/throw-decode.xcf', {
          fetchImpl: fetchStream as unknown as typeof fetch,
          onProgress: (p) => {
            if (p.phase === 'decode') throw new Error('boom in decode callback');
          },
        }),
      ).rejects.toThrow('boom in decode callback');
      expect(streamCancelled).toBe(true);
    } finally {
      viewer1.dispose();
    }

    // 2. Superseded load does not fire stale onProgress callbacks
    const viewer2 = new XCadViewer(createMockCanvas(createMockGl()), { disableWorker: true });
    try {
      const staleEvents: string[] = [];
      let resolveSlow!: (r: Response) => void;
      const slow = viewer2.loadStandaloneXcf('https://cdn.example/slow-viewer.xcf', {
        fetchImpl: (() =>
          new Promise<Response>((res) => {
            resolveSlow = res;
          })) as unknown as typeof fetch,
        onProgress: (p) => staleEvents.push(p.phase),
      });
      await new Promise((r) => setTimeout(r, 5));
      const beforeSupersede = staleEvents.length;

      // Newer load supersedes slow
      await viewer2.loadStandaloneXcf('https://cdn.example/fast-viewer.xcf', {
        fetchImpl: (async () => new Response(compactBytes, { status: 200 })) as unknown as typeof fetch,
      });

      // Now slow response arrives late -> must NOT emit further onProgress events
      resolveSlow(new Response(compactBytes, { status: 200 }));
      await slow;
      expect(staleEvents.length).toBe(beforeSupersede);
    } finally {
      viewer2.dispose();
    }
  });
});

describe('QA-1223 Cycle 7: PR #74 CodeRabbit review hardening (Content-Encoding, reader cancel on throw, monotonic 206, relative/paren URL redaction, mid-render host Tips takeover)', () => {
  it('treats Content-Length as null when Content-Encoding is compressed (gzip) in fetchLayoutXcf & standalone-loader, keeping determinate totalBytes for identity/absent', async () => {
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);

    // 1. XCadClient.fetchLayoutXcf with Content-Encoding: gzip -> totalBytes is null
    const makeEncodedResp = (encoding?: string) => {
      const stream = new ReadableStream<Uint8Array>({
        start(c) {
          c.enqueue(compactBytes.slice(0, 64));
          c.enqueue(compactBytes.slice(64));
          c.close();
        },
      });
      const headers: Record<string, string> = { 'Content-Length': '50' };
      if (encoding !== undefined) headers['Content-Encoding'] = encoding;
      return new Response(stream, { status: 200, headers });
    };

    const clientGzip = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: (async () => makeEncodedResp('gzip')) as unknown as typeof fetch,
    });
    const gzipTotals: Array<number | null> = [];
    await clientGzip.fetchLayoutXcf('/api/v1/drawings/d1/layouts/l1/xcf', 5, undefined, (_l, t) => {
      gzipTotals.push(t);
    });
    expect(gzipTotals.length).toBeGreaterThan(0);
    expect(gzipTotals.every((t) => t === null)).toBe(true);

    const clientId = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: (async () => makeEncodedResp('identity')) as unknown as typeof fetch,
    });
    const idTotals: Array<number | null> = [];
    await clientId.fetchLayoutXcf('/api/v1/drawings/d1/layouts/l1/xcf', 5, undefined, (_l, t) => {
      idTotals.push(t);
    });
    expect(idTotals.every((t) => t === 50)).toBe(true);

    // 2. standalone-loader 200 stream with Content-Encoding: br -> mid-stream totalBytes is null
    const loaderEvents: Array<{ loadedBytes: number; totalBytes: number | null; percent: number | null }> = [];
    await resolveStandaloneXcfSource('https://cdn.example/compressed.xcf', {
      fetchImpl: (async () => makeEncodedResp('br')) as unknown as typeof fetch,
      onProgress: (p) => {
        if (p.phase === 'download') loaderEvents.push(p);
      },
    });
    expect(loaderEvents[0]?.totalBytes).toBeNull();
    expect(loaderEvents[0]?.percent).toBeNull();
  });

  it('cancels stream reader when _onProgress throws and keeps 206 ProgressiveArchive LOD0 progress monotonic when probe overlaps lod0', async () => {
    const { bytes: archiveBytes, lod0End } = await buildProgressiveArchiveXcf();

    // 1. Reader cancel when onProgress throws in IncrementalArchiveStreamBuffer._pump()
    let cancelled = false;
    const fetchThrowStream = vi.fn(async () => {
      const stream = new ReadableStream<Uint8Array>({
        start(c) {
          c.enqueue(archiveBytes.slice(0, 64));
        },
        cancel() {
          cancelled = true;
        },
      });
      return new Response(stream, {
        status: 200,
        headers: { 'Content-Length': String(archiveBytes.byteLength) },
      });
    });
    await expect(
      resolveStandaloneXcfSource('https://cdn.example/throw-prog.xcf', {
        fetchImpl: fetchThrowStream as unknown as typeof fetch,
        onProgress: (p) => {
          if (p.phase === 'download') throw new Error('progress listener threw');
        },
      }),
    ).rejects.toThrow('progress listener threw');
    expect(cancelled).toBe(true);

    // 2. Monotonic 206 ProgressiveArchive LOD0 progress when initial probe overlaps lod0
    const probeLen = Math.min(lod0End - 24, 240); // strictly > lod0.fileOffset (144) and < lod0End
    const loadedSeq: number[] = [];
    const fetchOverlap206 = vi.fn(async (_url: string | URL | Request, init?: RequestInit) => {
      const rangeHeader = (init?.headers as Record<string, string> | undefined)?.Range ?? '';
      const m = /^bytes=(\d+)-(\d+)$/.exec(rangeHeader);
      const start = Number(m?.[1] ?? 0);
      const requestedEnd = Number(m?.[2] ?? archiveBytes.byteLength - 1);
      const end = start === 0 ? Math.min(probeLen - 1, requestedEnd) : Math.min(requestedEnd, archiveBytes.byteLength - 1);
      const slice = archiveBytes.slice(start, end + 1);
      if (start > 0) {
        // Stream LOD0 in small chunks so lod0.fileOffset + firstChunk < probeLen
        const stream = new ReadableStream<Uint8Array>({
          start(c) {
            c.enqueue(slice.slice(0, 16));
            c.enqueue(slice.slice(16));
            c.close();
          },
        });
        return new Response(stream, {
          status: 206,
          headers: {
            'Content-Range': `bytes ${start}-${end}/${archiveBytes.byteLength}`,
            'Content-Length': String(slice.byteLength),
          },
        });
      }
      return new Response(slice, {
        status: 206,
        headers: {
          'Content-Range': `bytes ${start}-${end}/${archiveBytes.byteLength}`,
          'Content-Length': String(slice.byteLength),
        },
      });
    });

    const res206 = await resolveStandaloneXcfSource('https://cdn.example/overlap.xcf', {
      fetchImpl: fetchOverlap206 as unknown as typeof fetch,
      onProgress: (p) => {
        if (p.phase === 'download') loadedSeq.push(p.loadedBytes);
      },
    });
    if (res206.kind === 'progressiveArchive') res206.cancel();
    expect(loadedSeq.length).toBeGreaterThanOrEqual(2);
    for (let i = 1; i < loadedSeq.length; i += 1) {
      expect(loadedSeq[i]!).toBeGreaterThanOrEqual(loadedSeq[i - 1]!);
    }
  });

  it('redacts relative, protocol-relative, and paren-containing URL queries in error UI and preserves host Tips.showProgress() opened mid-render()', async () => {
    const compactBuf = await buildCompactXcf({ activeIndex: 0 });
    const compactBytes = new Uint8Array(compactBuf);

    // 1. Relative URL, protocol-relative URL, and query containing ')' are all redacted in error UI while err is rethrown untouched
    for (const badUrl of [
      '/api/files/drawing.xcf?sig=secret_rel&exp=999',
      '//cdn.example/files/drawing.xcf?sig=a)b_proto#frag',
      'https://user:pw@cdn.example/files/drawing.xcf?sig=a)b_full',
    ]) {
      const doc = new MiniDoc(() => createMockGl());
      const container = doc.createElement('div');
      doc.body.appendChild(container);
      const sdk = new XCadSDK({ container: container as unknown as HTMLElement, disableWorker: true });
      const stage = sdk.getStageElement() as unknown as MiniEl;
      try {
        await expect(
          sdk.render(badUrl, {
            fetchImpl: (async () => new Response('Denied', { status: 403 })) as unknown as typeof fetch,
          }),
        ).rejects.toThrow(/sig=/);
        const errorEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'error')[0]!;
        expect(errorEl.classList.contains('is-open')).toBe(true);
        expect(errorEl.textContent).not.toContain('sig=');
        expect(errorEl.textContent).not.toContain('secret_rel');
        expect(errorEl.textContent).not.toContain('b_proto');
        expect(errorEl.textContent).not.toContain('b_full');
        expect(errorEl.textContent).not.toContain('pw@');
      } finally {
        sdk.destroy();
      }
    }

    // 2. Host calling sdk.Tips.showProgress() mid-render() takes over progress ownership cleanly
    const doc2 = new MiniDoc(() => createMockGl());
    const container2 = doc2.createElement('div');
    doc2.body.appendChild(container2);
    const sdk2 = new XCadSDK({ container: container2 as unknown as HTMLElement, disableWorker: true });
    const stage2 = sdk2.getStageElement() as unknown as MiniEl;
    const progressEl = stage2.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;
    const msgEl = progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-msg'))[0]!;
    try {
      let resolveFetch!: (r: Response) => void;
      const p = sdk2.render('https://cdn.example/mid-takeover.xcf', {
        progressLabel: 'SDK自动加载',
        fetchImpl: (() =>
          new Promise<Response>((res) => {
            resolveFetch = res;
          })) as unknown as typeof fetch,
      });
      await new Promise((r) => setTimeout(r, 5));
      expect(progressEl.classList.contains('is-open')).toBe(true);
      expect(msgEl.textContent).toBe('SDK自动加载');

      // Host takes over mid-render
      sdk2.Tips.showProgress('宿主接管进度', 60);
      resolveFetch(
        new Response(compactBytes, {
          status: 200,
          headers: { 'Content-Length': String(compactBytes.byteLength) },
        }),
      );
      await p;
      // SDK must NOT have overwritten host label or closed host progress card
      expect(progressEl.classList.contains('is-open')).toBe(true);
      expect(msgEl.textContent).toBe('宿主接管进度');

      // Even a subsequent render(..., { autoTips: false }) must preserve host's progress card
      await sdk2.render(compactBuf.slice(0), { autoTips: false });
      expect(progressEl.classList.contains('is-open')).toBe(true);
      expect(msgEl.textContent).toBe('宿主接管进度');
      sdk2.Tips.closeProgress();
    } finally {
      sdk2.destroy();
    }
  });
});
