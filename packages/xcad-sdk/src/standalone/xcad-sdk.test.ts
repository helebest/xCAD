import { deflateSync } from 'node:zlib';
import { describe, expect, it, vi } from 'vitest';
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
import { getSdkStrings } from './i18n.js';
import { REMIX_ICON_PATHS, SDK_ICON_REMIX_COMPONENTS } from './icons.js';
import {
  SharedGpuContext,
  XCAD_SDK_SCOPED_CSS,
  XCadSDK,
  isToolbarGroupHidden,
  isToolbarItemHidden,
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

async function buildMultiLayoutCompactXcf(activeIndex: 0 | 1, insUnits = 4): Promise<ArrayBuffer> {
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
  const [lyr1Off, lyr1Len] = pushStr('WALL');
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
  hdv.setFloat64(0, 0, true);
  hdv.setFloat64(8, 0, true);
  hdv.setFloat64(16, 100, true);
  hdv.setFloat64(24, 100, true);
  hdv.setFloat32(48, 1.0, true);
  hdv.setUint16(52, insUnits, true);
  hdv.setUint8(54, 1);
  hdv.setUint8(55, activeIndex === 1 ? 1 : 0);
  hdv.setUint16(58, 3, true); // encoderVersion = 3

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
  lyrDv.setUint16(b1 + 18, LAYER_FLAG_VISIBLE, true);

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
  hdr[0] = 'X'.charCodeAt(0);
  hdr[1] = 'C'.charCodeAt(0);
  hdr[2] = 'F'.charCodeAt(0);
  hdr[3] = '1'.charCodeAt(0);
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

function createMockGlTracker() {
  const live = { programs: 0, vaos: 0, buffers: 0, fbos: 0, renderbuffers: 0, textures: 0 };
  let loseContextCount = 0;
  let liveAtLoseContext = -1;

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
    getParameter(p: number) {
      if (p === 0x8d57) return 4;
      if (p === 0x88ff) return 256;
      if (p === 0x84e8) return 4096;
      return 0;
    },
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => {
      live.programs += 1;
      return {};
    },
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {
      live.programs -= 1;
    },
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    getUniformLocation: () => ({}),
    createBuffer: () => {
      live.buffers += 1;
      return {};
    },
    deleteBuffer: () => {
      live.buffers -= 1;
    },
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: () => {},
    createVertexArray: () => {
      live.vaos += 1;
      return {};
    },
    deleteVertexArray: () => {
      live.vaos -= 1;
    },
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    createFramebuffer: () => {
      live.fbos += 1;
      return {};
    },
    deleteFramebuffer: () => {
      live.fbos -= 1;
    },
    bindFramebuffer: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    createRenderbuffer: () => {
      live.renderbuffers += 1;
      return {};
    },
    deleteRenderbuffer: () => {
      live.renderbuffers -= 1;
    },
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample: () => {},
    renderbufferStorage: () => {},
    createTexture: () => {
      live.textures += 1;
      return {};
    },
    deleteTexture: () => {
      live.textures -= 1;
    },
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
    getExtension: (name: string) => {
      if (name === 'WEBGL_lose_context') {
        return {
          loseContext: () => {
            loseContextCount += 1;
            liveAtLoseContext =
              live.programs + live.vaos + live.buffers + live.fbos + live.renderbuffers + live.textures;
          },
        };
      }
      return null;
    },
  } as unknown as WebGL2RenderingContext;

  return {
    gl,
    live,
    getLoseContextCount: () => loseContextCount,
    getLiveAtLoseContext: () => liveAtLoseContext,
  };
}

class MiniEl {
  readonly tagName: string;
  className = '';
  title = '';
  private _text = '';
  get textContent(): string {
    if (this._text) return this._text;
    if (this.children.length > 0 && this.children.every((c) => c.tagName === 'SPAN')) {
      return this.children.map((c) => c.textContent).join('');
    }
    return '';
  }
  set textContent(v: string) {
    this._text = String(v);
  }
  type = '';
  value = '';
  checked = false;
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
  readonly drawnTexts: string[] = [];
  readonly drawOps: Array<Record<string, unknown>> = [];
  private _ctx2d: Record<string, unknown> | null = null;
  readonly classList: {
    add: (...c: string[]) => void;
    remove: (...c: string[]) => void;
    toggle: (c: string, force?: boolean) => void;
    contains: (c: string) => boolean;
  };
  private readonly glFactory: (() => WebGL2RenderingContext) | null;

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
        const has = this.classList.contains(c);
        const next = force !== undefined ? force : !has;
        if (next) this.classList.add(c);
        else this.classList.remove(c);
      },
      contains: (c) => this.className.split(/\s+/).filter(Boolean).includes(c),
    };
  }

  get childElementCount(): number {
    return this.children.length;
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
    if (!list.some((e) => e.fn === fn && e.capture === capture)) {
      list.push({ fn, capture });
    }
  }

  removeEventListener(type: string, fn: (ev: unknown) => void, opts?: boolean | { capture?: boolean }): void {
    const capture = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
    const list = this.listeners.get(type);
    if (!list) return;
    const idx = list.findIndex((e) => e.fn === fn && e.capture === capture);
    if (idx >= 0) list.splice(idx, 1);
  }

  dispatch(type: string, ev: Record<string, unknown> = {}): void {
    const list = this.listeners.get(type) ?? [];
    const ordered = [...list.filter((e) => e.capture), ...list.filter((e) => !e.capture)];
    let immediateStopped = false;
    const origStop = ev.stopImmediatePropagation as (() => void) | undefined;
    const origStopProp = ev.stopPropagation as (() => void) | undefined;
    const origPrevent = ev.preventDefault as (() => void) | undefined;
    const wrappedEv = {
      ...ev,
      preventDefault: () => {
        wrappedEv.defaultPrevented = true;
        origPrevent?.();
      },
      stopPropagation: () => {
        wrappedEv.propagationStopped = true;
        origStopProp?.();
      },
      stopImmediatePropagation: () => {
        immediateStopped = true;
        wrappedEv.propagationStopped = true;
        origStop?.();
      },
    };
    for (const entry of ordered) {
      if (immediateStopped) break;
      entry.fn(wrappedEv);
    }
  }

  click(): void {
    this.dispatch('click', {});
  }

  focus(): void {
    this.ownerDocument.activeElement = this;
  }

  blur(): void {
    if (this.ownerDocument.activeElement === this) {
      this.ownerDocument.activeElement = null;
    }
  }

  requestFullscreen(): Promise<void> {
    this.ownerDocument.fullscreenElement = this;
    this.ownerDocument.dispatch('fullscreenchange');
    return Promise.resolve();
  }

  getBoundingClientRect() {
    return { left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600 };
  }

  getContext(id: string) {
    if (id === 'webgl2' && this.glFactory) return this.glFactory();
    if (id === '2d') {
      if (!this._ctx2d) {
        const nop = () => {};
        const stateStack: Array<{
          strokeStyle: string;
          fillStyle: string;
          lineWidth: number;
          globalAlpha: number;
          font: string;
          dash: number[];
        }> = [];
        let dash: number[] = [];
        let lastTextY = Number.NaN;
        let lastTextX = Number.NEGATIVE_INFINITY;
        const ctx: Record<string, unknown> = {
          strokeStyle: '#000',
          fillStyle: '#000',
          lineWidth: 1,
          globalAlpha: 1,
          font: '',
          textAlign: 'left',
          textBaseline: 'alphabetic',
          save: () => {
            stateStack.push({
              strokeStyle: String(ctx.strokeStyle),
              fillStyle: String(ctx.fillStyle),
              lineWidth: Number(ctx.lineWidth),
              globalAlpha: Number(ctx.globalAlpha),
              font: String(ctx.font),
              dash: [...dash],
            });
          },
          restore: () => {
            const prev = stateStack.pop();
            if (prev) {
              ctx.strokeStyle = prev.strokeStyle;
              ctx.fillStyle = prev.fillStyle;
              ctx.lineWidth = prev.lineWidth;
              ctx.globalAlpha = prev.globalAlpha;
              ctx.font = prev.font;
              dash = prev.dash;
            }
          },
          beginPath: nop,
          closePath: nop,
          moveTo: nop,
          lineTo: nop,
          arc: nop,
          ellipse: nop,
          rect: (x: number, y: number, w: number, h: number) => {
            this.drawOps.push({ op: 'rect', x, y, w, h });
          },
          roundRect: (x: number, y: number, w: number, h: number, r: number) => {
            this.drawOps.push({ op: 'roundRect', x, y, w, h, r });
          },
          stroke: () => {
            this.drawOps.push({
              op: 'stroke',
              strokeStyle: ctx.strokeStyle,
              lineWidth: ctx.lineWidth,
              globalAlpha: ctx.globalAlpha,
              dash: [...dash],
            });
          },
          fill: () => {
            this.drawOps.push({
              op: 'fill',
              fillStyle: ctx.fillStyle,
              globalAlpha: ctx.globalAlpha,
            });
          },
          fillRect: (x: number, y: number, w: number, h: number) => {
            this.drawOps.push({
              op: 'fillRect',
              x,
              y,
              w,
              h,
              fillStyle: ctx.fillStyle,
              globalAlpha: ctx.globalAlpha,
            });
          },
          strokeRect: (x: number, y: number, w: number, h: number) => {
            this.drawOps.push({
              op: 'strokeRect',
              x,
              y,
              w,
              h,
              strokeStyle: ctx.strokeStyle,
              lineWidth: ctx.lineWidth,
            });
          },
          setLineDash: (d: number[]) => {
            dash = [...d];
          },
          translate: nop,
          rotate: nop,
          scale: nop,
          clearRect: () => {
            this.drawnTexts.length = 0;
            this.drawOps.length = 0;
            lastTextY = Number.NaN;
            lastTextX = Number.NEGATIVE_INFINITY;
          },
          measureText: (txt: string) => ({ width: txt.length * 7 }),
          fillText: (txt: string, x?: number, y?: number) => {
            this.drawOps.push({
              op: 'fillText',
              text: txt,
              x,
              y,
              font: ctx.font,
              fillStyle: ctx.fillStyle,
              globalAlpha: ctx.globalAlpha,
            });
            if (
              typeof y === 'number' &&
              Math.abs(y - lastTextY) < 0.01 &&
              typeof x === 'number' &&
              x > lastTextX &&
              this.drawnTexts.length > 0
            ) {
              this.drawnTexts[this.drawnTexts.length - 1] += ` ${txt}`;
            } else {
              this.drawnTexts.push(txt);
            }
            lastTextY = typeof y === 'number' ? y : Number.NaN;
            lastTextX = typeof x === 'number' ? x : Number.NEGATIVE_INFINITY;
          },
          strokeText: nop,
        };
        this._ctx2d = ctx;
      }
      return this._ctx2d;
    }
    return null;
  }

  getRootNode() {
    return this.ownerDocument;
  }

  queryAll(pred: (el: MiniEl) => boolean): MiniEl[] {
    const out: MiniEl[] = [];
    const walk = (n: MiniEl) => {
      for (const c of n.children) {
        if (pred(c)) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }

  querySelector(selector: string): MiniEl | null {
    const m = /^style\[([^=]+)="([^"]+)"\]$/.exec(selector);
    if (m) {
      return (
        this.queryAll((el) => el.tagName === 'STYLE' && el.getAttribute(m[1]!) === m[2]!)[0] ?? null
      );
    }
    return null;
  }
}

class MiniDoc {
  readonly head: MiniEl;
  readonly body: MiniEl;
  readonly documentElement: MiniEl;
  readonly listeners = new Map<string, Set<(ev: unknown) => void>>();
  readonly defaultView: {
    readonly listeners: Map<string, Set<(ev: unknown) => void>>;
    addEventListener: (type: string, fn: (ev: unknown) => void) => void;
    removeEventListener: (type: string, fn: (ev: unknown) => void) => void;
    dispatch: (type: string, ev?: Record<string, unknown>) => void;
  };
  activeElement: MiniEl | null = null;
  fullscreenElement: MiniEl | null = null;
  private readonly glFactory: () => WebGL2RenderingContext;

  constructor(glFactory: () => WebGL2RenderingContext) {
    this.glFactory = glFactory;
    this.documentElement = new MiniEl('html', this);
    this.head = new MiniEl('head', this);
    this.body = new MiniEl('body', this);
    this.documentElement.appendChild(this.head);
    this.documentElement.appendChild(this.body);
    const winListeners = new Map<string, Set<(ev: unknown) => void>>();
    this.defaultView = {
      listeners: winListeners,
      addEventListener: (type, fn) => {
        let set = winListeners.get(type);
        if (!set) {
          set = new Set();
          winListeners.set(type, set);
        }
        set.add(fn);
      },
      removeEventListener: (type, fn) => {
        winListeners.get(type)?.delete(fn);
      },
      dispatch: (type, ev = {}) => {
        const set = winListeners.get(type);
        if (!set) return;
        for (const fn of [...set]) fn(ev);
      },
    };
  }

  createElement(tag: string): MiniEl {
    return new MiniEl(tag, this, tag === 'canvas' ? this.glFactory : null);
  }

  createElementNS(_ns: string, tag: string): MiniEl {
    return new MiniEl(tag, this);
  }

  addEventListener(type: string, fn: (ev: unknown) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(fn);
  }

  removeEventListener(type: string, fn: (ev: unknown) => void): void {
    this.listeners.get(type)?.delete(fn);
  }

  dispatch(type: string, ev: Record<string, unknown> = {}): void {
    const set = this.listeners.get(type);
    if (!set) return;
    for (const fn of [...set]) {
      fn(ev);
    }
  }

  querySelector(sel: string): MiniEl | null {
    return this.head.querySelector(sel) ?? this.body.querySelector(sel);
  }

  exitFullscreen(): Promise<void> {
    this.fullscreenElement = null;
    this.dispatch('fullscreenchange');
    return Promise.resolve();
  }
}

describe('Iteration 2: XCadSDK standalone lifecycle, WEBGL_lose_context, CSS isolation & 6+2 HUD', () => {
  it('calls WEBGL_lose_context.loseContext() strictly after deleting all GL handles when loseContextOnDispose=true', () => {
    const t1 = createMockGlTracker();
    const ctx1 = new SharedGpuContext(t1.gl, { loseContextOnDispose: true });
    expect(ctx1.getAllocatedResourceCount()).toBeGreaterThan(0);
    ctx1.dispose();
    expect(ctx1.getAllocatedResourceCount()).toBe(0);
    expect(t1.getLoseContextCount()).toBe(1);
    expect(t1.getLiveAtLoseContext()).toBe(0);

    // Default (loseContextOnDispose omitted/false) must NOT force loseContext
    const t2 = createMockGlTracker();
    const ctx2 = new SharedGpuContext(t2.gl);
    ctx2.dispose();
    expect(t2.getLoseContextCount()).toBe(0);
  });

  it('scopes 100% of XCAD_SDK_SCOPED_CSS selectors strictly under .xcad-sdk-stage and styles capsule SVGs (EI-03)', () => {
    const withoutComments = XCAD_SDK_SCOPED_CSS.replace(/\/\*[\s\S]*?\*\//g, '');
    const blocks = withoutComments.split('}').map((b) => b.trim()).filter(Boolean);
    expect(blocks.length).toBeGreaterThan(10);
    for (const block of blocks) {
      const selectorPart = block.split('{')[0]!.trim();
      const selectors = selectorPart.split(',').map((s) => s.trim()).filter(Boolean);
      for (const sel of selectors) {
        expect(sel.startsWith('.xcad-sdk-stage')).toBe(true);
      }
    }
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-capsule svg');
    expect(XCAD_SDK_SCOPED_CSS).toContain('white-space: nowrap;');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage[data-xcad-theme="light"]');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage[data-xcad-theme="gray"]');
    expect(XCAD_SDK_SCOPED_CSS).not.toContain('xcad-sdk-monochrome');
    expect(XCAD_SDK_SCOPED_CSS).not.toContain('rgba(59,130,246');
    expect(XCAD_SDK_SCOPED_CSS).not.toContain('background:#2563eb');
    expect(XCAD_SDK_SCOPED_CSS).not.toContain('xcad-sdk-popover-footer');
    expect(XCAD_SDK_SCOPED_CSS).not.toContain('xcad-sdk-done-btn');
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage .xcad-sdk-swatch-dot { width:14px; height:14px; border-radius:6px; display:block }',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage .xcad-sdk-swatch-btn[data-xcad-ann-color="contrast"] .xcad-sdk-swatch-dot { border:1px solid var(--bd) }',
    );
  });

  it('enforces pure 7-item left rail (zero tools/save nodes) and toolbarHideItems whole-group hiding (EI-03)', () => {
    expect(isToolbarGroupHidden('measures', { measures: [] }, false)).toBe(true);
    expect(isToolbarGroupHidden('viewport', { viewport: ['fullscreen'] }, false)).toBe(false);
    expect(isToolbarItemHidden('viewport', 'fullscreen', { viewport: ['fullscreen'] }, false)).toBe(true);
    expect(isToolbarItemHidden('viewport', 'fit', { viewport: ['fullscreen'] }, false)).toBe(false);

    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });

    const stage = sdk.getStageElement() as unknown as MiniEl;
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-group') === 'save')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-group') === 'tools')).toHaveLength(0);

    const leftEntries = stage.queryAll((el) => el.getAttribute('data-xcad-entry') !== null);
    expect(leftEntries.map((el) => el.getAttribute('data-xcad-entry'))).toEqual([
      'fullscreen',
      'fit',
      'zoomWindow',
      'pan',
      'measures',
      'annotations',
      'bgColor',
    ]);
    // Pan is active by default; clicking 外观 cycles dark -> light -> gray without stealing pan active state
    const panBtn = leftEntries.find((el) => el.getAttribute('data-xcad-entry') === 'pan')!;
    const bgBtn = leftEntries.find((el) => el.getAttribute('data-xcad-entry') === 'bgColor')!;
    expect(panBtn.classList.contains('is-active')).toBe(true);
    bgBtn.click();
    expect(stage.getAttribute('data-xcad-theme')).toBe('light');
    expect(bgBtn.getAttribute('data-xcad-bg-mode')).toBe('light');
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(bgBtn.classList.contains('is-active')).toBe(false);
    bgBtn.click();
    expect(stage.getAttribute('data-xcad-theme')).toBe('gray');
    bgBtn.click();
    expect(stage.getAttribute('data-xcad-theme')).toBe('dark');

    const capsules = stage.queryAll((el) => el.getAttribute('data-xcad-capsule') !== null);
    expect(capsules.map((el) => el.getAttribute('data-xcad-capsule'))).toEqual([
      'layout',
      'layer',
    ]);

    sdk.destroy();

    // Pure headless mode (isHideToolbar: true) renders 0 toolbar/capsule nodes
    const sdkHeadless = new XCadSDK({
      container: container as unknown as HTMLElement,
      isHideToolbar: true,
      disableWorker: true,
    });
    const headlessStage = sdkHeadless.getStageElement() as unknown as MiniEl;
    expect(headlessStage.queryAll((el) => el.getAttribute('data-xcad-bar') !== null)).toHaveLength(0);
    sdkHeadless.destroy();
  });

  it('supports paper-space layoutInfo, changeLayout/switchLayer events, requireAuth, hot-swap render, and 12x destroy/recreate cycles with 0 leaks (EI-09, EI-11)', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const paperBuf = await buildMultiLayoutCompactXcf(1);

    const tracker = createMockGlTracker();
    let glCreatedCount = 0;
    const doc = new MiniDoc(() => {
      glCreatedCount += 1;
      return tracker.gl;
    });
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    // 1. requireAuth blocks render until setAccessToken succeeds
    const authSdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      requireAuth: true,
      disableWorker: true,
    });
    await expect(authSdk.render(modelBuf.slice(0))).rejects.toThrow(/access token/i);
    expect(authSdk.setAccessToken('')).toBe(false);
    expect(authSdk.setAccessToken('tok-valid')).toBe(true);
    await authSdk.render(paperBuf.slice(0), { fileId: 'file-101' });

    // Active paper-space layoutInfo matches TAG_LAYM + LAYOUT_FLAG_ACTIVE + encoderVersion
    expect(authSdk.layoutInfo).toEqual({
      id: 1,
      handle: '1A2B',
      globalName: '*Paper_Space',
      nickName: '布局1',
      isModel: false,
      isActive: true,
      encoderVersion: 3,
    });
    expect(authSdk.layouts).toHaveLength(2);
    expect(authSdk.layers.map((l) => ({ name: l.name, status: l.status }))).toEqual([
      { name: '0', status: true },
      { name: 'WALL', status: true },
    ]);
    expect(authSdk.allowAnnotationModify).toBe(false);
    expect(authSdk.measures.setProportion(2.5)).toBe(2.5);
    expect(authSdk.measures.proportion).toBe(2.5);

    // Clicking layout capsule & selecting Model emits exact changeLayout payload
    const layoutEvents: unknown[] = [];
    authSdk.on('changeLayout', (ev) => layoutEvents.push(ev));
    const stage = authSdk.getStageElement() as unknown as MiniEl;
    stage.queryAll((el) => el.getAttribute('data-xcad-capsule') === 'layout')[0]!.click();
    stage.queryAll((el) => el.getAttribute('data-xcad-layout-global') === '*Model_Space')[0]!.click();
    expect(layoutEvents).toEqual([
      { id: 0, nickName: 'Model', globalName: '*Model_Space', handle: '1F' },
    ]);

    // Clicking layer capsule -> verify instant filter, Show/Hide all & [data-xcad-layer-all="1"]
    const layerEvents: unknown[] = [];
    authSdk.on('switchLayer', (ev) => layerEvents.push(ev));
    stage.queryAll((el) => el.getAttribute('data-xcad-capsule') === 'layer')[0]!.click();
    const filterInput = stage.queryAll((el) => el.getAttribute('data-xcad-layer-filter') === '1')[0]!;
    expect(filterInput).toBeTruthy();
    filterInput.value = 'WALL';
    filterInput.dispatch('input');
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-layer-id') !== null)).toHaveLength(1);
    filterInput.value = '';
    filterInput.dispatch('input');
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-layer-id') !== null)).toHaveLength(2);
    const allCb = stage.queryAll((el) => el.getAttribute('data-xcad-layer-all') === '1')[0]!;
    allCb.checked = false;
    allCb.dispatch('change');
    expect(layerEvents).toEqual([{ all: true, status: false }]);
    expect(authSdk.layers.every((l) => l.status === false)).toBe(true);

    // Measure sub-panel: 2x3 grid, zero ledger switch, zero header trash button, and zero bottom arc bar
    stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'measures')[0]!.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(1);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') !== null)).toHaveLength(6);
    expect(stage.queryAll((el) => el.textContent.includes('测量台账'))).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'clearMeasures')).toHaveLength(0);
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'arc')[0]!.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-arc-bar') === '1')).toHaveLength(0);
    expect(stage.getAttribute('data-xcad-arc-bar')).toBeNull();

    // Same-instance hot-swap render(modelBuf) reuses the exact same WebGL2 context!
    const glCountBeforeHotSwap = glCreatedCount;
    await authSdk.render(modelBuf.slice(0));
    expect(glCreatedCount).toBe(glCountBeforeHotSwap);
    expect(authSdk.layoutInfo?.globalName).toBe('*Model_Space');
    expect(authSdk.layoutInfo?.isModel).toBe(true);

    // enable/disable zoom & pan controls
    authSdk.disableZoom();
    expect(authSdk.getViewer().isZoomEnabled()).toBe(false);
    authSdk.enableZoom(1.5);
    expect(authSdk.getViewer().isZoomEnabled()).toBe(true);
    authSdk.disablePan();
    expect(authSdk.getViewer().isPanEnabled()).toBe(false);
    authSdk.enablePan(1.2);
    expect(authSdk.getViewer().isPanEnabled()).toBe(true);

    authSdk.destroy();
    expect(authSdk.isDisposed()).toBe(true);

    // 2. 12 consecutive destroy/recreate cycles on one container: 0 leaked GL handles, 12 loseContext calls, style tag injected only once
    const loseBefore = tracker.getLoseContextCount();
    const fetchSpy = vi.fn();
    for (let round = 0; round < 12; round += 1) {
      const sdk = new XCadSDK({
        container: container as unknown as HTMLElement,
        apiHost: '',
        disableWorker: true,
      });
      await sdk.render((round % 2 === 0 ? modelBuf : paperBuf).slice(0), {
        fetchImpl: fetchSpy as unknown as typeof fetch,
      });
      sdk.destroy();
    }
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(tracker.getLoseContextCount() - loseBefore).toBe(12);
    expect(tracker.live).toEqual({
      programs: 0,
      vaos: 0,
      buffers: 0,
      fbos: 0,
      renderbuffers: 0,
      textures: 0,
    });
    expect(
      doc.head.queryAll((el) => el.getAttribute('data-xcad-sdk-styles') === '1'),
    ).toHaveLength(1);
    expect(container.children).toHaveLength(0);
  });

  it('guards disableZoom() against zoom-window & dblclick, intercepts area dblclick without fitExtents reset, resets HUD search/bookmarks on hot render(), and updates zoom on bookmark jump', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const paperBuf = await buildMultiLayoutCompactXcf(1);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    // 1. disableZoom() blocks zoom-window tool activation AND dblclick fitExtents()
    sdk.zoom = 250;
    const zoomedBefore = sdk.zoom;
    sdk.disableZoom();
    sdk.getViewer().setTool('zoom-window');
    expect(sdk.getViewer().getTool()).toBe('pan');
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    canvasEl.dispatch('dblclick', { defaultPrevented: false });
    expect(sdk.zoom).toBeCloseTo(zoomedBefore, 4);
    sdk.enableZoom();

    // 2. Area measurement dblclick prevents camera reset and ignores detail>=2 duplicate click
    const measureEvents: unknown[] = [];
    sdk.on('measureResult', (ev) => measureEvents.push(ev));
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'area')[0]!.click();
    sdk.zoom = 300;
    const zoomDuringArea = sdk.zoom;
    canvasEl.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 100, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 200, detail: 2 });
    let stopped = false;
    let prevented = false;
    canvasEl.dispatch('dblclick', {
      defaultPrevented: false,
      preventDefault: () => {
        prevented = true;
      },
      stopImmediatePropagation: () => {
        stopped = true;
      },
    });
    expect(prevented).toBe(true);
    expect(stopped).toBe(true);
    expect(measureEvents).toHaveLength(1);
    expect(sdk.zoom).toBeCloseTo(zoomDuringArea, 4);

    // 3. Programmatic searchText() works without tools rail group & hot render() resets active measure/annotation state
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'tools')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'save')).toHaveLength(0);
    const searchHits = await sdk.searchText('NONEXISTENT');
    expect(Array.isArray(searchHits)).toBe(true);

    // Hot-swap render() clears active measurement/annotation tools cleanly
    await sdk.render(paperBuf.slice(0));
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!.classList.contains('is-active')).toBe(
      true,
    );

    sdk.destroy();
  });

  it('QA regressions A1/A6/B: 3-point arc uses viewer true-scale API, suppresses toast over arc bar, resets bar on clear, and preserves unique paper fallback globalNames', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    // A1 + B: Spy on viewer.measureDirectedArcFrom3PointsWorld to simulate scaled paper viewport (10x true scale)
    const viewer = sdk.getViewer();
    const arcSpy = vi.spyOn(viewer, 'measureDirectedArcFrom3PointsWorld').mockReturnValue({
      kind: 'arc',
      mode: 'three-point',
      space: {
        kind: 'viewport',
        spaceCode: 1,
        viewportId: 1,
        viewportScale: 0.1,
        linearScale: 10,
      },
      spaceKey: 'vp:1',
      rawArcLength: 1570.8,
      rawRadius: 500,
      rawChordLength: 1000,
      centralAngleDeg: 180,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: Math.PI,
      pointsRte: [
        [-50, 0],
        [50, 0],
        [0, 50],
      ],
    });
    const measureEvents: Array<{ kind: string; value: number; detail: Record<string, number> }> = [];
    sdk.on('measureResult', (ev) => measureEvents.push(ev));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'arc')[0]!.click();

    expect(stage.getAttribute('data-xcad-arc-bar')).toBeNull();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-arc-bar') === '1')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'clearMeasures')).toHaveLength(0);
    const hintTextEl = stage.queryAll((el) => el.getAttribute('data-xcad-measure-hint-text') === '1')[0]!;
    expect(hintTextEl.textContent).toBe('单击圆弧图元，或依次拾取起点、端点、弧上一点');
    canvasEl.dispatch('click', { clientX: 100, clientY: 200 });
    expect(hintTextEl.textContent).toBe('指定圆弧端点');
    canvasEl.dispatch('click', { clientX: 200, clientY: 200 });
    expect(hintTextEl.textContent).toBe('指定圆弧上一点');
    canvasEl.dispatch('pointermove', { clientX: 150, clientY: 150 });
    expect(arcSpy).toHaveBeenCalledTimes(1);
    const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;
    expect(overlayEl.drawnTexts).toContain('弧长 1570.80 mm');
    expect(overlayEl.drawnTexts).toContain('半径 500.00 mm · 弦长 1000.00 mm · 角度 180.00°');
    canvasEl.dispatch('click', { clientX: 150, clientY: 150 });
    expect(arcSpy).toHaveBeenCalledTimes(2);
    expect(hintTextEl.textContent).toBe('单击圆弧图元，或依次拾取起点、端点、弧上一点');
    expect(overlayEl.drawnTexts).toContain('M1 弧长 1570.80 mm');
    expect(overlayEl.drawnTexts).toContain('半径 500.00 mm · 弦长 1000.00 mm · 角度 180.00°');
    expect(measureEvents).toHaveLength(1);
    expect(measureEvents[0]!.kind).toBe('arc');
    expect(measureEvents[0]!.value).toBeCloseTo(1570.8, 2);
    expect(measureEvents[0]!.detail.radius).toBeCloseTo(500, 2);
    expect(measureEvents[0]!.detail.chordLength).toBeCloseTo(1000, 2);

    // B: Zero bottom measurement bar or bottom toast across all measurement tools (arc, length, coordinate)
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'length')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 100 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 100 });
    expect(measureEvents).toHaveLength(2);
    expect(overlayEl.drawnTexts.some((t) => t.startsWith('M2 长度 '))).toBe(true);
    expect(overlayEl.drawnTexts.some((t) => t.startsWith('ΔX '))).toBe(true);
    const toasts = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'toast');
    expect(toasts).toHaveLength(1);
    expect(toasts.every((t) => !t.classList.contains('is-open'))).toBe(true);

    // A6: Paper layout fallback ordinal increments for EVERY paper layout even when earlier ones carry globalName
    vi.spyOn(viewer, 'loadStandaloneXcf').mockResolvedValueOnce({
      head: {
        magic: 0,
        version: 1,
        layoutKind: 0,
        encoderVersion: 2,
      },
      layouts: [
        { layoutId: 0, name: 'Model', isPaper: false, isActive: true, globalName: '*Model_Space', handleHex: '1F' },
        { layoutId: 1, name: 'Layout1', isPaper: true, isActive: false, globalName: '*Paper_Space', handleHex: '2A' },
        { layoutId: 2, name: 'Layout2', isPaper: true, isActive: false, globalName: '', handleHex: '2B' },
        { layoutId: 3, name: 'Layout3', isPaper: true, isActive: false, globalName: '', handleHex: '2C' },
      ],
    } as never);
    await sdk.render(new ArrayBuffer(8));
    expect(sdk.layouts.map((l) => l.globalName)).toEqual([
      '*Model_Space',
      '*Paper_Space',
      '*Paper_Space0',
      '*Paper_Space1',
    ]);

    // #207 Required #2 & #3: Tips.showProgress(msg, percent), persistent showToast(msg, 0), and hide() dismissing both
    vi.useFakeTimers();
    try {
      const progressEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;
      const toastEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'toast')[0]!;
      sdk.Tips.showProgress('加载中', 42.6);
      expect(progressEl.classList.contains('is-open')).toBe(true);
      expect(progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-msg'))[0]!.textContent).toBe('加载中');
      expect(progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-pct'))[0]!.textContent).toBe('43%');
      sdk.Tips.showProgress('超界', 180);
      expect(progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-msg'))[0]!.textContent).toBe('超界');
      expect(progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-pct'))[0]!.textContent).toBe('100%');

      sdk.Tips.showToast('持久提示', 0);
      expect(toastEl.classList.contains('is-open')).toBe(true);
      vi.advanceTimersByTime(10000);
      expect(toastEl.classList.contains('is-open')).toBe(true);

      sdk.Tips.hide();
      expect(progressEl.classList.contains('is-open')).toBe(false);
      expect(toastEl.classList.contains('is-open')).toBe(false);
    } finally {
      vi.useRealTimers();
    }

    // #207 Recommended: HUD Pan/Zoom highlight syncs when viewer auto-returns to pan after zoom-window
    const zoomBtn = stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'zoomWindow')[0]!;
    const panBtn = stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!;
    zoomBtn.click();
    expect(zoomBtn.classList.contains('is-active')).toBe(true);
    expect(panBtn.classList.contains('is-active')).toBe(false);
    viewer.setTool('pan');
    expect(zoomBtn.classList.contains('is-active')).toBe(false);
    expect(panBtn.classList.contains('is-active')).toBe(true);

    sdk.destroy();
  });

  it('renders Stitch frosted-glass progress card with track/fill width clamping, ARIA attributes, and scoped CSS tokens', () => {
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const progressEl = stage.queryAll((el) => el.getAttribute('data-xcad-tips') === 'progress')[0]!;
    const cardEl = progressEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-card'))[0]!;
    const textEl = cardEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-text'))[0]!;
    const msgEl = textEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-msg'))[0]!;
    const pctEl = textEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-pct'))[0]!;
    const trackEl = cardEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-track'))[0]!;
    const fillEl = trackEl.queryAll((el) => el.classList.contains('xcad-sdk-progress-fill'))[0]!;

    expect(cardEl).toBeTruthy();
    expect(textEl).toBeTruthy();
    expect(msgEl).toBeTruthy();
    expect(pctEl).toBeTruthy();
    expect(trackEl).toBeTruthy();
    expect(fillEl).toBeTruthy();
    expect(trackEl.getAttribute('role')).toBe('progressbar');
    expect(trackEl.getAttribute('aria-valuemin')).toBe('0');
    expect(trackEl.getAttribute('aria-valuemax')).toBe('100');

    // Indeterminate progress (no percent): soft 38% indicator and no aria-valuenow
    sdk.Tips.showProgress('正在准备图纸');
    expect(progressEl.classList.contains('is-open')).toBe(true);
    expect(msgEl.textContent).toBe('正在准备图纸');
    expect(pctEl.textContent).toBe('');
    expect(textEl.textContent).toBe('正在准备图纸');
    expect(trackEl.getAttribute('aria-valuenow')).toBeNull();
    expect(fillEl.style.width).toBe('38%');

    // Determinate fractional percent rounds cleanly and splits single-line truncated message + unparenthesized percentage span
    const longMsg = '正在解析超长示例工程测试图纸文件名_标准办公楼一层平面布置图(送审修改版)_r2.dwg';
    sdk.Tips.showProgress(longMsg, 84);
    expect(msgEl.textContent).toBe(longMsg);
    expect(msgEl.getAttribute('title')).toBe(longMsg);
    expect(trackEl.getAttribute('aria-labelledby')).toBe(msgEl.getAttribute('id'));
    expect(pctEl.textContent).toBe('84%');
    expect(pctEl.textContent).not.toContain('(');
    expect(pctEl.textContent).not.toContain(')');
    expect(trackEl.getAttribute('aria-valuenow')).toBe('84');
    expect(fillEl.style.width).toBe('84%');

    sdk.Tips.showProgress('正在上传 demo.dwg', 42.6);
    expect(msgEl.textContent).toBe('正在上传 demo.dwg');
    expect(msgEl.getAttribute('title')).toBe('正在上传 demo.dwg');
    expect(pctEl.textContent).toBe('43%');
    expect(trackEl.getAttribute('aria-valuenow')).toBe('43');
    expect(fillEl.style.width).toBe('43%');

    // Clamp below 0 and above 100
    sdk.Tips.showProgress('下界', -15);
    expect(msgEl.textContent).toBe('下界');
    expect(pctEl.textContent).toBe('0%');
    expect(trackEl.getAttribute('aria-valuenow')).toBe('0');
    expect(fillEl.style.width).toBe('0%');

    sdk.Tips.showProgress('超界', 180);
    expect(msgEl.textContent).toBe('超界');
    expect(pctEl.textContent).toBe('100%');
    expect(trackEl.getAttribute('aria-valuenow')).toBe('100');
    expect(fillEl.style.width).toBe('100%');

    // Non-finite percent falls back to indeterminate 38% indicator
    sdk.Tips.showProgress('解析中', Number.NaN);
    expect(msgEl.textContent).toBe('解析中');
    expect(pctEl.textContent).toBe('');
    expect(textEl.textContent).toBe('解析中');
    expect(trackEl.getAttribute('aria-valuenow')).toBeNull();
    expect(fillEl.style.width).toBe('38%');

    sdk.Tips.closeProgress();
    expect(progressEl.classList.contains('is-open')).toBe(false);

    // Scoped CSS tokens & Stitch frosted-glass progress rules (400px card + flex msg/pct non-truncation)
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('backdrop-filter:blur(2px)');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-card {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('width:min(400px,calc(100% - 32px))');
    expect(XCAD_SDK_SCOPED_CSS).toContain('backdrop-filter:blur(12px)');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-text {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('display:flex; align-items:baseline; justify-content:space-between; gap:8px');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-msg {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('overflow:hidden; text-overflow:ellipsis; white-space:nowrap');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-pct {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('flex-shrink:0; white-space:nowrap; color:var(--fg)');
    expect(XCAD_SDK_SCOPED_CSS).toContain('font-variant-numeric:tabular-nums');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-track {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('background:var(--sc)');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-progress-fill {');
    expect(XCAD_SDK_SCOPED_CSS).toContain('background:var(--fb)');

    // Post-dispose calls must remain no-ops
    sdk.destroy();
    sdk.Tips.showProgress('已销毁', 80);
    expect(progressEl.classList.contains('is-open')).toBe(false);
  });

  it('aligns embedded cursor states (grab/grabbing/crosshair) with standalone mode, enables 5-mode OSnap by default with hover reticle, and toggles OSnap via F3', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    const viewer = sdk.getViewer();
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;

    // 1. Scoped CSS exposes stage-level grab/grabbing/crosshair and isolates floating overlays to cursor:default
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage{');
    expect(XCAD_SDK_SCOPED_CSS).toContain('cursor:grab');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage[data-xcad-panning="1"]{cursor:grabbing}');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage[data-xcad-cursor="crosshair"]{cursor:crosshair}');
    for (const overlaySel of [
      '.xcad-sdk-left-rail',
      '.xcad-sdk-top-right',
      '.xcad-sdk-popover',
      '.xcad-sdk-stamp-popover',
      '.xcad-sdk-ann-capsule',
      '.xcad-sdk-ann-card',
      '.xcad-sdk-progress',
      '.xcad-sdk-error-card',
      '.xcad-sdk-lightbox',
    ]) {
      expect(XCAD_SDK_SCOPED_CSS).toContain(overlaySel);
    }
    expect(XCAD_SDK_SCOPED_CSS).toContain('cursor:default');

    // 2. Default OSnap enabled with 5 precision modes (endpoint|midpoint|intersection|perpendicular|center = 29, no nearest)
    expect(stage.getAttribute('data-xcad-snap')).toBe('1');
    expect(viewer.getSnapSettings().enabled).toBe(true);
    expect(viewer.getSnapSettings().mask & (1 | 2 | 4 | 16 | 32)).toBe(1 | 2 | 4 | 16 | 32);
    expect(viewer.getSnapSettings().mask & 64).toBe(0);

    vi.spyOn(viewer, 'querySnapAtWorld').mockImplementation(() =>
      viewer.getSnapSettings().enabled
        ? {
            kind: 'intersection',
            kindCode: 16,
            x: 10,
            y: 20,
            rteX: 10,
            rteY: 20,
            slotId: 0,
            entityIdx: 0,
            layerId: 0,
            viewportId: 0,
            distRte: 0.1,
          }
        : null,
    );

    // 3. Default Pan mode: cursor=grab, hovering immediately probes OSnap; left-drag sets data-xcad-panning="1" & pauses OSnap until pointerup
    expect(stage.getAttribute('data-xcad-cursor')).toBe('grab');
    canvasEl.dispatch('pointermove', { clientX: 70, clientY: 70 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBe('intersection');

    canvasEl.dispatch('pointerdown', { button: 0, clientX: 50, clientY: 50 });
    expect(stage.getAttribute('data-xcad-panning')).toBe('1');
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();
    canvasEl.dispatch('pointermove', { clientX: 55, clientY: 55 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();
    canvasEl.dispatch('pointerup', { button: 0, clientX: 60, clientY: 60 });
    expect(stage.getAttribute('data-xcad-panning')).toBeNull();
    canvasEl.dispatch('pointermove', { clientX: 75, clientY: 75 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBe('intersection');

    // 4. Clicking 测量 auto-selects length, switches cursor to crosshair, keeps OSnap active, and middle-drag pauses OSnap cleanly
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    expect(stage.getAttribute('data-xcad-cursor')).toBe('crosshair');
    expect(
      stage
        .queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'length')[0]!
        .classList.contains('is-active'),
    ).toBe(true);
    canvasEl.dispatch('pointermove', { clientX: 80, clientY: 80 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBe('intersection');
    canvasEl.dispatch('pointerdown', { button: 1, clientX: 80, clientY: 80 });
    expect(stage.getAttribute('data-xcad-panning')).toBe('1');
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();
    canvasEl.dispatch('pointerup', { button: 1, clientX: 85, clientY: 85 });
    expect(stage.getAttribute('data-xcad-panning')).toBeNull();
    canvasEl.dispatch('pointermove', { clientX: 82, clientY: 82 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBe('intersection');

    // 5. F3 toggles OSnap OFF -> clears snap hit & sets data-xcad-snap="0"; second F3 re-enables OSnap
    stage.dispatch('pointerdown', { button: 0 });
    doc.dispatch('keydown', {
      key: 'F3',
      repeat: false,
      target: stage,
      preventDefault: () => {},
    });
    expect(viewer.getSnapSettings().enabled).toBe(false);
    expect(stage.getAttribute('data-xcad-snap')).toBe('0');
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();

    doc.dispatch('keydown', {
      key: 'F3',
      repeat: false,
      target: stage,
      preventDefault: () => {},
    });
    expect(viewer.getSnapSettings().enabled).toBe(true);
    expect(stage.getAttribute('data-xcad-snap')).toBe('1');

    // Clicking/focusing a host control outside .xcad-sdk-stage releases F3 ownership
    const hostBtn = doc.createElement('button');
    doc.body.appendChild(hostBtn);
    doc.dispatch('pointerdown', { target: hostBtn });
    let hostF3Prevented = false;
    doc.dispatch('keydown', {
      key: 'F3',
      repeat: false,
      target: hostBtn,
      preventDefault: () => {
        hostF3Prevented = true;
      },
    });
    expect(hostF3Prevented).toBe(false);
    expect(viewer.getSnapSettings().enabled).toBe(true);

    // Traditional Chinese locale completeness + aligned Chinese hints + throwing listener resilience
    const zh = getSdkStrings('zh');
    expect(zh.measureHints.length).toBe('点击图纸两点，测量直线段净距');
    expect(zh.measureHints.area).toBe('依次拾取多边形顶点，双击或右键闭合计算面积');
    expect(zh.measureHints.coordinate).toBe('捕捉任意端点或交点，读取世界坐标系 (X, Y)');
    expect(zh.measureHints.arc).toBe('单击圆弧图元，或依次拾取起点、端点、弧上一点');
    expect(zh.measureHints.angle).toBe('依次拾取角顶点与两条边方向点，测量夹角');
    expect(zh.annHints.freehand).toBe('按住拖动自由绘制手绘线');

    const tw = getSdkStrings('zh-tw');
    expect(tw.loading).toBe('正在載入圖紙…');
    expect(tw.annKinds.highlighter).toBe('螢光筆');
    expect(tw.mTitleLen).toBe('長度');
    expect(tw.mTitleCoord).toBe('座標');
    expect(tw.mTitleSupp).toBe('補角');
    expect(tw.measureHints.length).toBe('點擊圖紙兩點，測量直線段淨距');
    expect(tw.measureHints.area).toBe('依次拾取多邊形頂點，雙擊或右鍵閉合計算面積');
    expect(tw.measureHints.angle).toBe('依次拾取角頂點與兩條邊方向點，測量夾角');
    expect(tw.annHints.freehand).toBe('按住拖動自由繪製手繪線');

    let throwOnce = true;
    const lenCompleted: number[] = [];
    sdk.on('measureResult', (ev) => {
      if (throwOnce) {
        throwOnce = false;
        throw new Error('host listener failure');
      }
      lenCompleted.push(ev.value);
    });
    expect(() => {
      canvasEl.dispatch('click', { clientX: 20, clientY: 20 });
      canvasEl.dispatch('click', { clientX: 120, clientY: 20 });
    }).toThrow('host listener failure');
    // Draft points were cleared BEFORE emitting, so the next 2 clicks complete cleanly!
    canvasEl.dispatch('click', { clientX: 20, clientY: 40 });
    canvasEl.dispatch('click', { clientX: 120, clientY: 40 });
    expect(lenCompleted).toHaveLength(1);

    // Re-activate stage before annotation check
    stage.dispatch('pointerdown', { button: 0, target: stage });

    // 6. Switching to 批注 keeps crosshair cursor and snaps geometric annotation clicks to OSnap vertex
    const annEvents: Array<{ content: { params: number[] } }> = [];
    sdk.on('annotationChange', (ev) => {
      if (ev.action === 'add') annEvents.push(ev.data);
    });
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'annotations')[0]!.click();
    expect(stage.getAttribute('data-xcad-cursor')).toBe('crosshair');
    stage.queryAll((el) => el.getAttribute('data-xcad-ann-tool') === 'line')[0]!.click();
    canvasEl.dispatch('click', { clientX: 40, clientY: 40 });
    canvasEl.dispatch('click', { clientX: 120, clientY: 120 });
    expect(annEvents).toHaveLength(1);
    expect(annEvents[0]!.content.params.slice(0, 2)).toEqual([10, 20]);

    // 7. Clicking 平移 returns cursor to grab while preserving global OSnap enabled & live hover snap; zoom-window pauses OSnap
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!.click();
    expect(stage.getAttribute('data-xcad-cursor')).toBe('grab');
    expect(viewer.getSnapSettings().enabled).toBe(true);
    expect(stage.getAttribute('data-xcad-snap')).toBe('1');
    canvasEl.dispatch('pointermove', { clientX: 78, clientY: 78 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBe('intersection');

    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'zoomWindow')[0]!.click();
    expect(stage.getAttribute('data-xcad-cursor')).toBe('crosshair');
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();
    canvasEl.dispatch('pointermove', { clientX: 79, clientY: 79 });
    expect(stage.getAttribute('data-xcad-snap-hit')).toBeNull();
    expect(viewer.getSnapSettings().enabled).toBe(true);

    sdk.destroy();
  });

  it('uses × close icon returning focus to Pan for measures & annotations sub-panels, omits 完成批注 button, and keeps area measurement polygon-only', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const panBtn = stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!;
    const measureBtn = stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!;
    const annBtn = stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'annotations')[0]!;

    // 1. Measures sub-panel: header renders × (not collapseLeft) with aria-label="关闭", area has no 拾取/闭合区 toggle row
    measureBtn.click();
    const measurePopover = stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')[0]!;
    expect(measurePopover).toBeTruthy();
    expect(measureBtn.classList.contains('is-active')).toBe(true);
    expect(panBtn.classList.contains('is-active')).toBe(false);
    expect(stage.getAttribute('data-xcad-cursor')).toBe('crosshair');

    const measureCloseBtn = measurePopover.queryAll(
      (el) => el.getAttribute('data-xcad-popover-close') === '1',
    )[0]!;
    expect(measureCloseBtn).toBeTruthy();
    expect(measureCloseBtn.getAttribute('aria-label')).toBe('关闭');
    const measureClosePath = measureCloseBtn.queryAll((el) => el.tagName === 'PATH')[0]!;
    expect(measureClosePath.getAttribute('d')).toBe(REMIX_ICON_PATHS.close);

    // Select 测量面积 -> assert polygon-only (no 拾取 / 闭合区 mode switch row) and polygon measurement works
    const measureEvents: Array<{ kind: string; value: number; detail: Record<string, number> }> = [];
    sdk.on('measureResult', (ev) => measureEvents.push(ev));
    measurePopover.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
    const areaPopover = stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')[0]!;
    expect(
      areaPopover.queryAll(
        (el) =>
          el.getAttribute('data-xcad-measure-area-mode') !== null ||
          el.textContent.includes('闭合区'),
      ),
    ).toHaveLength(0);
    expect(
      areaPopover.queryAll((el) => el.getAttribute('data-xcad-measure-hint-text') === '1')[0]!
        .textContent,
    ).toBe('依次拾取多边形顶点，双击或右键闭合计算面积');

    canvasEl.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 100, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });
    expect(measureEvents).toHaveLength(1);
    expect(measureEvents[0]!.kind).toBe('area');
    expect(measureEvents[0]!.value).toBeGreaterThan(0);
    expect(measureEvents[0]!.detail.perimeter).toBeGreaterThan(0);

    // Start a draft vertex + open scale drawer, then click × -> clears draft/tool/scale drawer and returns focus to Pan
    canvasEl.dispatch('click', { clientX: 120, clientY: 120, detail: 1 });
    areaPopover.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'setProportion')[0]!.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-scale-drawer') === '1')).toHaveLength(
      1,
    );
    const activeMeasureCloseBtn = stage.queryAll(
      (el) => el.getAttribute('data-xcad-popover-close') === '1',
    )[0]!;
    activeMeasureCloseBtn.click();

    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(0);
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(measureBtn.classList.contains('is-active')).toBe(false);
    expect(stage.getAttribute('data-xcad-cursor')).toBe('grab');
    // Subsequent canvas clicks do not trigger area or length measurements
    canvasEl.dispatch('click', { clientX: 150, clientY: 150, detail: 1 });
    canvasEl.dispatch('click', { clientX: 250, clientY: 150, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });
    expect(measureEvents).toHaveLength(1);

    // 2. Annotations sub-panel: header renders × with aria-label="关闭", no 完成批注 button, clicking × returns focus to Pan
    annBtn.click();
    const annPopover = stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')[0]!;
    expect(annPopover).toBeTruthy();
    expect(annBtn.classList.contains('is-active')).toBe(true);
    expect(panBtn.classList.contains('is-active')).toBe(false);
    expect(stage.getAttribute('data-xcad-cursor')).toBe('crosshair');
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ann-done') === '1')).toHaveLength(0);
    expect(annPopover.queryAll((el) => el.textContent.includes('完成批注'))).toHaveLength(0);

    const annCloseBtn = annPopover.queryAll(
      (el) => el.getAttribute('data-xcad-popover-close') === '1',
    )[0]!;
    expect(annCloseBtn.getAttribute('aria-label')).toBe('关闭');
    const annClosePath = annCloseBtn.queryAll((el) => el.tagName === 'PATH')[0]!;
    expect(annClosePath.getAttribute('d')).toBe(REMIX_ICON_PATHS.close);

    // Opening 批注 panel defaults to active 'freehand' tool and renders 'edit2' header icon
    const annHeaderIcon = annPopover.queryAll(
      (el) => el.getAttribute('class') === 'xcad-sdk-popover-title-icon',
    )[0]!;
    expect(annHeaderIcon.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
      (REMIX_ICON_PATHS as Record<string, string>).edit2,
    );
    expect(sdk.annotations.getActiveTool()).toBe('freehand');
    expect(
      annPopover.queryAll((el) => el.getAttribute('data-xcad-ann-tool') === 'freehand')[0]!.classList.contains('is-active'),
    ).toBe(true);

    // Selecting 'line', closing to Pan, and re-opening 批注 remembers '_lastAnnotationTool' ('line')
    annPopover.queryAll((el) => el.getAttribute('data-xcad-ann-tool') === 'line')[0]!.click();
    expect(sdk.annotations.getActiveTool()).toBe('line');
    stage.queryAll((el) => el.getAttribute('data-xcad-popover-close') === '1')[0]!.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(0);
    expect(sdk.annotations.getActiveTool()).toBeNull();
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(annBtn.classList.contains('is-active')).toBe(false);
    expect(stage.getAttribute('data-xcad-cursor')).toBe('grab');

    annBtn.click();
    expect(sdk.annotations.getActiveTool()).toBe('line');
    stage.queryAll((el) => el.getAttribute('data-xcad-popover-close') === '1')[0]!.click();
    expect(sdk.annotations.getActiveTool()).toBeNull();

    // When 'freehand' is hidden via toolbarHideItems.annotations, opening 批注 falls back to first visible tool ('arrow')
    const cFallback = doc.createElement('div');
    doc.body.appendChild(cFallback);
    const sdkFallback = new XCadSDK({
      container: cFallback as unknown as HTMLElement,
      disableWorker: true,
      toolbarHideItems: { annotations: ['freehand'] },
    });
    await sdkFallback.render(modelBuf.slice(0));
    const stFallback = sdkFallback.getStageElement() as unknown as MiniEl;
    stFallback.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'annotations')[0]!.click();
    expect(sdkFallback.annotations.getActiveTool()).toBe('arrow');
    sdkFallback.destroy();

    sdk.destroy();
  });

  it('aligns embedded measurement stroke, halo, area fill, rounded card and typography across dark/light/gray themes with standalone mode', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;
    const bgBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'bgColor')[0]!;

    // 1. Create committed length measurement + committed area measurement + active length draft
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 160, detail: 1 });
    canvasEl.dispatch('click', { clientX: 240, clientY: 160, detail: 1 });

    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
    canvasEl.dispatch('click', { clientX: 320, clientY: 180, detail: 1 });
    canvasEl.dispatch('click', { clientX: 460, clientY: 180, detail: 1 });
    canvasEl.dispatch('click', { clientX: 460, clientY: 300, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });

    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'length')[0]!.click();
    canvasEl.dispatch('click', { clientX: 120, clientY: 360, detail: 1 });
    canvasEl.dispatch('pointermove', { clientX: 260, clientY: 360 });

    const expectedThemes = [
      {
        mode: 'dark',
        primary: '#38bdf8',
        area: '#2dd4bf',
        warn: '#fbbf24',
        halo: '#111318',
        pillBg: 'rgba(30,34,43,.96)',
        border: '#2d3340',
        fg: '#f2f4f8',
        sec: '#9aa3b2',
      },
      {
        mode: 'light',
        primary: '#0369a1',
        area: '#0f766e',
        warn: '#b45309',
        halo: '#f8f9fa',
        pillBg: 'rgba(255,255,255,.97)',
        border: '#d8dde6',
        fg: '#14171f',
        sec: '#5c6474',
      },
      {
        mode: 'gray',
        primary: '#56ccf2',
        area: '#4fd1c5',
        warn: '#fbbf24',
        halo: '#252a32',
        pillBg: 'rgba(52,59,71,.96)',
        border: '#464f5e',
        fg: '#eef1f5',
        sec: '#a9b2c1',
      },
    ] as const;

    for (let i = 0; i < expectedThemes.length; i += 1) {
      if (i > 0) bgBtn.click();
      const exp = expectedThemes[i]!;
      expect(stage.getAttribute('data-xcad-theme')).toBe(exp.mode);

      const ops = overlayEl.drawOps;
      const strokes = ops.filter((o) => o.op === 'stroke');
      const fills = ops.filter((o) => o.op === 'fill');
      const roundRects = ops.filter((o) => o.op === 'roundRect');
      const texts = ops.filter((o) => o.op === 'fillText');

      // Zero legacy green colors
      expect(strokes.some((o) => o.strokeStyle === '#34d399' || o.strokeStyle === '#15803d')).toBe(false);
      expect(fills.some((o) => o.fillStyle === '#34d399' || o.fillStyle === '#15803d')).toBe(false);

      // Contrast halo (lineWidth = 1.75 + 2 = 3.75, alpha 0.78) + committed primary + area + draft warning strokes
      expect(
        strokes.some((o) => o.strokeStyle === exp.halo && o.lineWidth === 3.75 && o.globalAlpha === 0.78),
      ).toBe(true);
      expect(strokes.some((o) => o.strokeStyle === exp.primary && o.lineWidth === 1.75)).toBe(true);
      expect(strokes.some((o) => o.strokeStyle === exp.area && o.lineWidth === 1.75)).toBe(true);
      expect(strokes.some((o) => o.strokeStyle === exp.warn && o.lineWidth === 1.75)).toBe(true);

      // Area polygon translucent fill (0.16 unselected)
      expect(fills.some((o) => o.fillStyle === exp.area && o.globalAlpha === 0.16)).toBe(true);

      // 4px rounded cards, elevated surface bg, border (1px committed, 1.25px draft)
      expect(roundRects.length).toBeGreaterThanOrEqual(3);
      expect(roundRects.every((r) => r.r === 4)).toBe(true);
      expect(fills.some((o) => o.fillStyle === exp.pillBg)).toBe(true);
      expect(strokes.some((o) => o.strokeStyle === exp.border && o.lineWidth === 1)).toBe(true);
      expect(strokes.some((o) => o.strokeStyle === exp.warn && o.lineWidth === 1.25)).toBe(true);

      // Typography: kind prefix in secondary 400 11px sans, value in foreground 500 12px sans, subLabel in secondary 400 11px sans
      const kindOp = texts.find((o) => o.text === '长度');
      expect(kindOp).toBeTruthy();
      expect(kindOp!.fillStyle).toBe(exp.sec);
      expect(kindOp!.font).toBe('400 11px "Inter","Noto Sans SC",system-ui,sans-serif');

      const idxOp = texts.find((o) => o.text === 'M1');
      expect(idxOp).toBeTruthy();
      expect(idxOp!.fillStyle).toBe(exp.warn);
      expect(idxOp!.font).toBe('500 11px "Inter","Noto Sans SC",system-ui,sans-serif');

      const valOp = texts.find(
        (o) => typeof o.text === 'string' && /^\d+\.\d{2} mm$/.test(o.text) && o.y === kindOp!.y,
      );
      expect(valOp).toBeTruthy();
      expect(valOp!.fillStyle).toBe(exp.fg);
      expect(valOp!.font).toBe('500 12px "Inter","Noto Sans SC",system-ui,sans-serif');

      const subOp = texts.find((o) => typeof o.text === 'string' && o.text.startsWith('ΔX '));
      expect(subOp).toBeTruthy();
      expect(subOp!.fillStyle).toBe(exp.sec);
      expect(subOp!.font).toBe('400 11px "Inter","Noto Sans SC",system-ui,sans-serif');
    }

    sdk.destroy();
  });

  it('supports measure card hover cursor, dragging with [3,3] leader line, click selection with floating delete capsule, capsule delete, Delete/Backspace delete, and Escape deselect', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
      allowAnnotationModify: true,
    });
    await sdk.render(modelBuf.slice(0));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;
    const measureEvents: unknown[] = [];
    sdk.on('measureResult', (ev) => measureEvents.push(ev));

    // Create 1 length measurement + 1 area measurement
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    canvasEl.dispatch('click', { clientX: 120, clientY: 220, detail: 1 });
    canvasEl.dispatch('click', { clientX: 280, clientY: 220, detail: 1 });

    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
    canvasEl.dispatch('click', { clientX: 420, clientY: 220, detail: 1 });
    canvasEl.dispatch('click', { clientX: 580, clientY: 220, detail: 1 });
    canvasEl.dispatch('click', { clientX: 580, clientY: 360, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });

    expect(measureEvents).toHaveLength(2);
    // Newly created measurements must NOT auto-select or pop up delete capsule
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(0);

    const getCardRects = () =>
      overlayEl.drawOps.filter((o) => o.op === 'roundRect') as Array<{
        x: number;
        y: number;
        w: number;
        h: number;
      }>;
    const initialCards = getCardRects();
    expect(initialCards).toHaveLength(2);
    const lenCard = initialCards[0]!;
    const areaCard = initialCards[1]!;

    // Hovering card sets cursor='move' even while in measure tool; moving away clears it
    canvasEl.dispatch('pointermove', { clientX: lenCard.x + 10, clientY: lenCard.y + 10 });
    expect(canvasEl.style.cursor).toBe('move');
    canvasEl.dispatch('pointermove', { clientX: 5, clientY: 5 });
    expect(canvasEl.style.cursor).toBe('');

    // Clicking/dragging a card in measure mode intercepts pointerdown + trailing click (no accidental point added)
    let downPrevented = false;
    let downStopped = false;
    canvasEl.dispatch('pointerdown', {
      button: 0,
      pointerId: 11,
      clientX: areaCard.x + 12,
      clientY: areaCard.y + 12,
      preventDefault: () => {
        downPrevented = true;
      },
      stopPropagation: () => {
        downStopped = true;
      },
    });
    expect(downPrevented).toBe(true);
    expect(downStopped).toBe(true);

    // Selected area card highlights stroke (#fbbf24, lineWidth 2.4) & fill (alpha 0.24) + shows delete capsule
    expect(
      overlayEl.drawOps.some((o) => o.op === 'stroke' && o.strokeStyle === '#fbbf24' && o.lineWidth === 2.4),
    ).toBe(true);
    expect(
      overlayEl.drawOps.some((o) => o.op === 'fill' && o.fillStyle === '#fbbf24' && o.globalAlpha === 0.24),
    ).toBe(true);
    const capsule1 = stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')[0]!;
    expect(capsule1).toBeTruthy();
    const delBtn1 = capsule1.queryAll((el) => el.getAttribute('data-xcad-measure-action') === 'delete')[0]!;
    expect(delBtn1).toBeTruthy();
    expect(delBtn1.textContent).toBe('删除');

    // Drag card by (+50, -30) via window pointermove -> offsets card & draws [3,3] dashed leader line
    const capTopBeforeDrag = capsule1.style.top;
    const capLeftBeforeDrag = capsule1.style.left;
    doc.defaultView.dispatch('pointermove', {
      pointerId: 11,
      clientX: areaCard.x + 12 + 50,
      clientY: areaCard.y + 12 - 30,
    });
    doc.defaultView.dispatch('pointerup', {
      pointerId: 11,
      clientX: areaCard.x + 12 + 50,
      clientY: areaCard.y + 12 - 30,
    });
    // Trailing click from pointerdown+pointerup must be swallowed
    canvasEl.dispatch('click', { clientX: areaCard.x + 12 + 50, clientY: areaCard.y + 12 - 30, detail: 1 });
    expect(measureEvents).toHaveLength(2);

    const movedCards = getCardRects();
    const movedAreaCard = movedCards[1]!;
    expect(movedAreaCard.x).toBe(areaCard.x + 50);
    expect(movedAreaCard.y).toBe(areaCard.y - 30);
    expect(
      overlayEl.drawOps.some(
        (o) =>
          o.op === 'stroke' &&
          o.strokeStyle === '#fbbf24' &&
          o.lineWidth === 1 &&
          o.globalAlpha === 0.72 &&
          Array.isArray(o.dash) &&
          o.dash[0] === 3 &&
          o.dash[1] === 3,
      ),
    ).toBe(true);
    expect(capsule1.style.left).not.toBe(capLeftBeforeDrag);
    expect(capsule1.style.top).not.toBe(capTopBeforeDrag);

    // Switch to Pan mode: selection & offset persist; Escape deselects & hides capsule
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!.click();
    doc.dispatch('keydown', { key: 'Escape', repeat: false, target: stage, preventDefault: () => {} });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(0);

    // Click moved area card again in Pan mode -> selects & shows delete capsule; clicking Delete removes ONLY area
    canvasEl.dispatch('pointerdown', {
      button: 0,
      pointerId: 12,
      clientX: movedAreaCard.x + 12,
      clientY: movedAreaCard.y + 12,
    });
    doc.defaultView.dispatch('pointerup', { pointerId: 12 });
    const delBtn2 = stage.queryAll((el) => el.getAttribute('data-xcad-measure-action') === 'delete')[0]!;
    expect(delBtn2).toBeTruthy();
    delBtn2.click();

    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(0);
    expect(getCardRects()).toHaveLength(1);
    expect(overlayEl.drawnTexts.some((t) => t.startsWith('M1 长度 '))).toBe(true);
    expect(overlayEl.drawnTexts.some((t) => t.includes('面积 '))).toBe(false);

    // Select remaining length card -> Delete inside <input> is ignored; Delete on stage removes it
    const remainingCard = getCardRects()[0]!;
    canvasEl.dispatch('pointerdown', {
      button: 0,
      pointerId: 13,
      clientX: remainingCard.x + 10,
      clientY: remainingCard.y + 10,
    });
    doc.defaultView.dispatch('pointerup', { pointerId: 13 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(1);

    const inputEl = doc.createElement('input');
    inputEl.type = 'text';
    stage.appendChild(inputEl);
    doc.activeElement = inputEl;
    doc.dispatch('keydown', { key: 'Delete', repeat: false, target: inputEl, preventDefault: () => {} });
    expect(getCardRects()).toHaveLength(1);

    doc.activeElement = null;
    inputEl.remove();
    doc.dispatch('keydown', { key: 'Backspace', repeat: false, target: stage, preventDefault: () => {} });
    expect(getCardRects()).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(0);

    // Escape mid-drag stops active drag listeners & keeps trailing click suppressed; Delete mid-gesture with coordinate tool active also suppresses trailing click
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    canvasEl.dispatch('click', { clientX: 120, clientY: 220, detail: 1 });
    canvasEl.dispatch('click', { clientX: 280, clientY: 220, detail: 1 });
    expect(getCardRects()).toHaveLength(1);
    const coordTile = stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'coordinate')[0]!;
    coordTile.click();
    const cMid = getCardRects()[0]!;
    canvasEl.dispatch('pointerdown', { button: 0, pointerId: 21, clientX: cMid.x + 8, clientY: cMid.y + 8 });
    expect(doc.defaultView.listeners.get('pointermove')?.size ?? 0).toBe(1);
    doc.dispatch('keydown', { key: 'Escape', repeat: false, target: stage, preventDefault: () => {} });
    expect(doc.defaultView.listeners.get('pointermove')?.size ?? 0).toBe(0);
    doc.defaultView.dispatch('pointermove', { pointerId: 21, clientX: cMid.x + 80, clientY: cMid.y + 40 });
    expect(getCardRects()[0]!.x).toBe(cMid.x);
    doc.defaultView.dispatch('pointerup', { pointerId: 21 });
    canvasEl.dispatch('click', { clientX: cMid.x + 8, clientY: cMid.y + 8, detail: 1 });
    expect(getCardRects()).toHaveLength(1);

    // Delete mid-gesture while coordinate tool active suppresses trailing click so no stray coordinate is added
    canvasEl.dispatch('pointerdown', { button: 0, pointerId: 22, clientX: cMid.x + 8, clientY: cMid.y + 8 });
    doc.dispatch('keydown', { key: 'Delete', repeat: false, target: stage, preventDefault: () => {} });
    expect(getCardRects()).toHaveLength(0);
    doc.defaultView.dispatch('pointerup', { pointerId: 22 });
    canvasEl.dispatch('click', { clientX: cMid.x + 8, clientY: cMid.y + 8, detail: 1 });
    expect(getCardRects()).toHaveLength(0);

    // Programmatic sdk.annotations.select(id) clears measurement selection so Delete removes ONLY the annotation
    const lenTileAgain = stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'length')[0]!;
    lenTileAgain.click();
    canvasEl.dispatch('click', { clientX: 120, clientY: 220, detail: 1 });
    canvasEl.dispatch('click', { clientX: 280, clientY: 220, detail: 1 });
    expect(getCardRects()).toHaveLength(1);
    const cardBeforeAnn = getCardRects()[0]!;
    canvasEl.dispatch('pointerdown', { button: 0, pointerId: 23, clientX: cardBeforeAnn.x + 8, clientY: cardBeforeAnn.y + 8 });
    doc.defaultView.dispatch('pointerup', { pointerId: 23 });
    canvasEl.dispatch('click', { clientX: cardBeforeAnn.x + 8, clientY: cardBeforeAnn.y + 8, detail: 1 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(1);

    sdk.annotations.show([
      {
        localId: 'ann-1',
        kind: 'line',
        params: [100, 100, 200, 200],
        colorHex: '#ef4444',
        strokeWidthPx: 2,
      },
    ]);
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'pan')[0]!.click();
    sdk.annotations.select('ann-1');
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')).toHaveLength(0);
    let prevented = false;
    doc.dispatch('keydown', {
      key: 'Delete',
      repeat: false,
      target: stage,
      get defaultPrevented() {
        return prevented;
      },
      preventDefault: () => {
        prevented = true;
      },
    });
    expect(sdk.annotations.data).toHaveLength(0);
    expect(getCardRects()).toHaveLength(1);

    const c3 = getCardRects()[0]!;
    canvasEl.dispatch('pointerdown', { button: 0, pointerId: 14, clientX: c3.x + 8, clientY: c3.y + 8 });
    expect(doc.defaultView.listeners.get('pointermove')?.size ?? 0).toBe(1);
    sdk.destroy();
    expect(doc.defaultView.listeners.get('pointermove')?.size ?? 0).toBe(0);
    expect(doc.defaultView.listeners.get('pointerup')?.size ?? 0).toBe(0);
    expect(doc.defaultView.listeners.get('pointercancel')?.size ?? 0).toBe(0);
  });

  it('unifies fullscreen rail button UX: swaps outward/inward icon & aria-label/title, never adds is-active, blurs on click & fullscreenchange exit, and cleans up listener on destroy', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    // Verify icon path and localized strings exist across zh-cn, en, zh-tw
    expect((REMIX_ICON_PATHS as Record<string, string>).fullscreenExit).toBe(
      'M18 7H22V9H16V3H18V7ZM8 9H2V7H6V3H8V9ZM18 17V21H16V15H22V17H18ZM8 15V21H6V17H2V15H8Z',
    );
    expect((getSdkStrings('zh-cn') as unknown as Record<string, string>).exitFullscreen).toBe('退出全屏');
    expect((getSdkStrings('en') as unknown as Record<string, string>).exitFullscreen).toBe('Exit fullscreen');
    expect((getSdkStrings('zh-tw') as unknown as Record<string, string>).exitFullscreen).toBe('退出全螢幕');

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      language: 'zh-cn',
    });
    await sdk.render(modelBuf.slice(0));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const fsBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'fullscreen')[0]!;
    const panBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'pan')[0]!;
    const getPathD = () => fsBtn.queryAll((el) => el.tagName === 'PATH')[0]?.getAttribute('d') ?? '';

    // 1. Initial non-fullscreen state
    expect(doc.listeners.get('fullscreenchange')?.size ?? 0).toBe(1);
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('0');
    expect(fsBtn.getAttribute('aria-label')).toBe('全屏');
    expect(fsBtn.title).toBe('全屏');
    expect(fsBtn.classList.contains('is-active')).toBe(false);
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(getPathD()).toBe(REMIX_ICON_PATHS.fullscreen);

    // 2. Focus + click -> enters fullscreen, swaps icon to inward fullscreenExit, updates labels, keeps zero is-active, blurs button, preserves pan is-active
    fsBtn.focus();
    expect(doc.activeElement).toBe(fsBtn);
    fsBtn.click();
    expect(doc.fullscreenElement).toBe(stage);
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('1');
    expect(fsBtn.getAttribute('aria-label')).toBe('退出全屏');
    expect(fsBtn.title).toBe('退出全屏');
    expect(fsBtn.queryAll((el) => el.tagName === 'SPAN')[0]?.textContent.trim()).toBe('全屏');
    expect(fsBtn.classList.contains('is-active')).toBe(false);
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(getPathD()).toBe((REMIX_ICON_PATHS as Record<string, string>).fullscreenExit);
    expect(doc.activeElement).toBeNull();

    // 3. Re-focus fullscreen button, then simulate Esc-triggered browser exit (fullscreenchange) -> restores outward icon & blurs
    fsBtn.focus();
    expect(doc.activeElement).toBe(fsBtn);
    doc.fullscreenElement = null;
    doc.dispatch('fullscreenchange');
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('0');
    expect(fsBtn.getAttribute('aria-label')).toBe('全屏');
    expect(fsBtn.title).toBe('全屏');
    expect(fsBtn.classList.contains('is-active')).toBe(false);
    expect(getPathD()).toBe(REMIX_ICON_PATHS.fullscreen);
    expect(doc.activeElement).toBeNull();

    // 4. Unrelated host element entering fullscreen MUST NOT flip this stage's icon, and clicking enters stage fullscreen
    const hostWrapper = doc.createElement('div');
    doc.body.appendChild(hostWrapper);
    doc.fullscreenElement = hostWrapper;
    doc.dispatch('fullscreenchange');
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('0');
    expect(fsBtn.getAttribute('aria-label')).toBe('全屏');
    expect(getPathD()).toBe(REMIX_ICON_PATHS.fullscreen);

    // 5. Clicking enters stage fullscreen, then second click exits cleanly and clears focus
    fsBtn.click();
    expect(doc.fullscreenElement).toBe(stage);
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('1');
    fsBtn.focus();
    fsBtn.click();
    expect(doc.fullscreenElement).toBeNull();
    expect(fsBtn.getAttribute('data-xcad-fullscreen')).toBe('0');
    expect(getPathD()).toBe(REMIX_ICON_PATHS.fullscreen);
    expect(doc.activeElement).toBeNull();

    // 6. Destroying inside a commandTrigger listener must NOT throw on post-trigger rail action
    sdk.on('commandTrigger', (ev) => {
      if (ev.command === 'fit') sdk.destroy();
    });
    const fitBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'fit')[0]!;
    expect(() => fitBtn.click()).not.toThrow();

    // 7. destroy() removes fullscreenchange listener cleanly
    expect(doc.listeners.get('fullscreenchange')?.size ?? 0).toBe(0);
  });

  it('provides 2-item canvas right-click menu in pan mode, honors hidden groups, exits zoom-window/measures/annotations on right-click, cancels mid-drag zoom-window, and cleans up all listeners on destroy', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const glTracker = createMockGlTracker();
    const doc = new MiniDoc(() => glTracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    // Scoped CSS includes ctx-menu & ctx-item under .xcad-sdk-stage
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-ctx-menu');
    expect(XCAD_SDK_SCOPED_CSS).toContain('.xcad-sdk-stage .xcad-sdk-ctx-item');

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      language: 'zh-cn',
    });
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvas = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;

    // 1. Before render() (empty stage): right-click calls preventDefault() and opens NO menu
    let preRenderPrevented = false;
    canvas.dispatch('contextmenu', {
      clientX: 120,
      clientY: 100,
      preventDefault: () => {
        preRenderPrevented = true;
      },
    });
    expect(preRenderPrevented).toBe(true);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);

    // Load drawing
    await sdk.render(modelBuf.slice(0));

    // 2. Pan idle mode: right-click opens 2-item menu (测量 / 批注), clamped inside stageEl
    let panPrevented = false;
    canvas.dispatch('contextmenu', {
      clientX: 790,
      clientY: 590,
      preventDefault: () => {
        panPrevented = true;
      },
    });
    expect(panPrevented).toBe(true);
    const menus = stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1');
    expect(menus).toHaveLength(1);
    const menuEl = menus[0]!;
    expect(menuEl.getAttribute('role')).toBe('menu');
    // Clamped within 800x600 stage with 8px margin
    expect(Number.parseInt(menuEl.style.left || '0', 10)).toBeLessThanOrEqual(800 - 144 - 8);
    expect(Number.parseInt(menuEl.style.top || '0', 10)).toBeLessThanOrEqual(600 - 64 - 8);

    const items = menuEl.queryAll((el) => el.getAttribute('role') === 'menuitem');
    expect(items.map((el) => el.getAttribute('data-xcad-ctx'))).toEqual([
      'measures',
      'annotations',
    ]);
    // Key Issue #5: opening context menu auto-focuses first item & ArrowDown/ArrowUp rove focus
    expect(doc.activeElement).toBe(items[0]);
    menuEl.dispatch('keydown', { key: 'ArrowDown' });
    expect(doc.activeElement).toBe(items[1]);
    menuEl.dispatch('keydown', { key: 'ArrowUp' });
    expect(doc.activeElement).toBe(items[0]);

    // Key Issue #3: ShadowRoot composedPath() containing menuEl keeps menu open on pointerdown
    doc.dispatch('pointerdown', {
      target: doc.body,
      button: 0,
      composedPath: () => [items[0], menuEl, stage, doc.body],
    });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(1);

    // 3. Escape closes context menu FIRST
    doc.dispatch('keydown', { key: 'Escape', target: menuEl });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);

    // 4. Wheel dismisses open context menu
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(1);
    canvas.dispatch('wheel', { deltaY: -100 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);

    // 5. Outside pointerdown dismisses open context menu
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(1);
    doc.dispatch('pointerdown', { target: doc.body, button: 0 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);

    // 6. Clicking 'measures' menu item closes menu and opens measures popover
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    const measureCtxBtn = stage.queryAll((el) => el.getAttribute('data-xcad-ctx') === 'measures')[0]!;
    measureCtxBtn.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(1);

    // 7. In measures mode:
    // 7a. Pick 1 point of length -> right-click clears draft (stays in measures, no menu)
    canvas.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvas.dispatch('contextmenu', { clientX: 150, clientY: 150 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(1);

    // 7b. Switch to area, pick 3 points -> right-click commits area measurement!
    const areaBtn = stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!;
    areaBtn.click();
    const measureEvents: Array<{ kind: string }> = [];
    sdk.on('measureResult', (ev) => measureEvents.push({ kind: ev.kind }));
    canvas.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvas.dispatch('click', { clientX: 200, clientY: 100, detail: 1 });
    canvas.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });
    canvas.dispatch('contextmenu', { clientX: 220, clientY: 220 });
    expect(measureEvents.some((e) => e.kind === 'area')).toBe(true);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(1);

    // 7c. Idle measures mode -> right-click exits back to pan!
    canvas.dispatch('contextmenu', { clientX: 220, clientY: 220 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    const panBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'pan')[0]!;
    expect(panBtn.classList.contains('is-active')).toBe(true);

    // 8. Clicking 'annotations' menu item opens annotations popover; right-click handles draft then idle exits to pan
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    const annCtxBtn = stage.queryAll((el) => el.getAttribute('data-xcad-ctx') === 'annotations')[0]!;
    annCtxBtn.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(1);
    const lineToolBtn = stage.queryAll((el) => el.getAttribute('data-xcad-ann-tool') === 'line')[0]!;
    lineToolBtn.click();
    // Pick 1 point (draft active) -> right-click clears draft without exiting annotations
    canvas.dispatch('click', { clientX: 120, clientY: 120, detail: 1 });
    canvas.dispatch('contextmenu', { clientX: 160, clientY: 160 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(1);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    // Idle annotations -> right-click exits to pan
    canvas.dispatch('contextmenu', { clientX: 160, clientY: 160 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(0);
    expect(panBtn.classList.contains('is-active')).toBe(true);

    // 9. Zoom-window mode: mid-drag right-click cancels drag, exits to pan, never opens menu, and subsequent pointerup does NOT zoom!
    const zoomBtn = stage.queryAll((el) => el.getAttribute('data-xcad-entry') === 'zoomWindow')[0]!;
    zoomBtn.click();
    expect(sdk.getViewer().getTool()).toBe('zoom-window');
    expect(zoomBtn.classList.contains('is-active')).toBe(true);
    const zoomBefore = sdk.zoom;
    canvas.dispatch('pointerdown', { button: 0, pointerId: 7, clientX: 100, clientY: 100 });
    canvas.dispatch('pointermove', { button: 0, pointerId: 7, clientX: 300, clientY: 250 });
    canvas.dispatch('contextmenu', { clientX: 300, clientY: 250 });
    expect(sdk.getViewer().getTool()).toBe('pan');
    expect(zoomBtn.classList.contains('is-active')).toBe(false);
    expect(panBtn.classList.contains('is-active')).toBe(true);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    // Releasing left mouse button after mid-drag right-click exit must NOT trigger zoom!
    canvas.dispatch('pointerup', { button: 0, pointerId: 7, clientX: 300, clientY: 250 });
    expect(sdk.zoom).toBeCloseTo(zoomBefore, 6);

    // Key Issue #2: Escape inside inline <textarea> (Stage-3 review step-back) MUST NOT close annotations sub-panel!
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    stage.queryAll((el) => el.getAttribute('data-xcad-ctx') === 'annotations')[0]!.click();
    const reviewToolBtn = stage.queryAll((el) => el.getAttribute('data-xcad-ann-tool') === 'rev-cloud-leader')[0]!;
    reviewToolBtn.click();
    // Stage 1 (2 pts) -> Stage 2 -> Stage 3 (inline textarea opens)
    canvas.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvas.dispatch('click', { clientX: 200, clientY: 180, detail: 1 });
    canvas.dispatch('click', { clientX: 260, clientY: 140, detail: 1 });
    const inlineTextarea = stage.queryAll((el) => el.getAttribute('data-xcad-ann-text-input') === '1')[0];
    expect(inlineTextarea).toBeDefined();
    let escStopped = false;
    inlineTextarea!.dispatch('keydown', {
      key: 'Escape',
      stopPropagation: () => {
        escStopped = true;
      },
    });
    expect(escStopped).toBe(true);
    // Inline textarea closed & stepped back to Stage 2, while annotations sub-panel remains OPEN!
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ann-text-input') === '1')).toHaveLength(0);
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(1);
    // Exit annotations cleanly
    canvas.dispatch('contextmenu', { clientX: 150, clientY: 150 }); // clears stage-2 draft
    canvas.dispatch('contextmenu', { clientX: 150, clientY: 150 }); // exits to pan
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'annotations')).toHaveLength(0);

    // Key Issue #4a: render() while zoom-window is active resets viewer tool back to pan
    zoomBtn.click();
    expect(sdk.getViewer().getTool()).toBe('zoom-window');
    await sdk.render(modelBuf.slice(0));
    expect(sdk.getViewer().getTool()).toBe('pan');
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(1);
    doc.dispatch('keydown', { key: 'Escape', target: stage });

    // Key Issue #4b: programmatic annotations.setActiveTool('polygon') while measures popover is open closes stale measures & routes right-click to annotations
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    stage.queryAll((el) => el.getAttribute('data-xcad-ctx') === 'measures')[0]!.click();
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(1);
    const addedKinds: string[] = [];
    sdk.on('annotationChange', (ev) => {
      if (ev.action === 'add') addedKinds.push(String(ev.data.kind ?? ev.data.content.kind));
    });
    sdk.annotations.setActiveTool('polygon');
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-popover') === 'measures')).toHaveLength(0);
    canvas.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvas.dispatch('click', { clientX: 200, clientY: 100, detail: 1 });
    canvas.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });
    canvas.dispatch('contextmenu', { clientX: 210, clientY: 210 });
    expect(addedKinds).toContain('polygon');
    // Second right-click on idle programmatic tool exits to pan
    canvas.dispatch('contextmenu', { clientX: 210, clientY: 210 });
    expect(sdk.annotations.getActiveTool()).toBeNull();

    // 10. destroy() removes all listeners cleanly (even if menu is open when destroyed)
    canvas.dispatch('contextmenu', { clientX: 200, clientY: 180 });
    expect(stage.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(1);
    sdk.destroy();
    expect(canvas.listeners.get('contextmenu')?.length ?? 0).toBe(0);
    expect(canvas.listeners.get('wheel')?.length ?? 0).toBe(0);
    expect(doc.listeners.get('pointerdown')?.size ?? 0).toBe(0);
    expect(doc.listeners.get('keydown')?.size ?? 0).toBe(0);

    // 11. Respects toolbarHideItems: hiding measures shows only annotations; hiding both opens nothing
    const c2 = doc.createElement('div');
    doc.body.appendChild(c2);
    const sdkOnlyAnn = new XCadSDK({
      container: c2 as unknown as HTMLElement,
      language: 'zh-cn',
      toolbarHideItems: { measures: [] },
    });
    await sdkOnlyAnn.render(modelBuf.slice(0));
    const st2 = sdkOnlyAnn.getStageElement() as unknown as MiniEl;
    const cv2 = st2.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    cv2.dispatch('contextmenu', { clientX: 150, clientY: 150 });
    expect(
      st2
        .queryAll((el) => el.getAttribute('role') === 'menuitem')
        .map((el) => el.getAttribute('data-xcad-ctx')),
    ).toEqual(['annotations']);
    sdkOnlyAnn.destroy();

    const c3 = doc.createElement('div');
    doc.body.appendChild(c3);
    const sdkNone = new XCadSDK({
      container: c3 as unknown as HTMLElement,
      language: 'zh-cn',
      toolbarHideItems: { measures: [], annotations: [] },
    });
    await sdkNone.render(modelBuf.slice(0));
    const st3 = sdkNone.getStageElement() as unknown as MiniEl;
    const cv3 = st3.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    let preventedWhenHidden = false;
    cv3.dispatch('contextmenu', {
      clientX: 150,
      clientY: 150,
      preventDefault: () => {
        preventedWhenHidden = true;
      },
    });
    expect(preventedWhenHidden).toBe(true);
    expect(st3.queryAll((el) => el.getAttribute('data-xcad-ctx-menu') === '1')).toHaveLength(0);
    sdkNone.destroy();
  });

  it('composites standalone annotations and measurements in sdk.screenshot() across current/extents/window scopes via capCam', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const glTracker = createMockGlTracker();
    const doc = new MiniDoc(() => glTracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    await sdk.render(modelBuf.slice(0));

    // Add one standalone annotation + one committed length measurement
    sdk.annotations.show([
      {
        localId: 'cap-ann-1',
        kind: 'line',
        layoutGlobalName: '*Model_Space',
        content: { kind: 'line', params: [10, 10, 60, 40], color: 'red', lineWidthPx: 2 },
      },
    ]);
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    canvasEl.dispatch('click', { clientX: 120, clientY: 160, detail: 1 });
    canvasEl.dispatch('click', { clientX: 280, clientY: 160, detail: 1 });

    // Spy on viewer.captureViewport and invoke the supplied default drawMarkups/drawMeasurements with a mock capCam
    const viewer = sdk.getViewer();
    const capSpy = vi.spyOn(viewer, 'captureViewport').mockImplementation(async (opts = {}) => {
      const scratch = doc.createElement('canvas');
      const ctx2d = scratch.getContext('2d') as unknown as CanvasRenderingContext2D;
      const fakeCam = {
        scale: 4,
        worldToScreen: (wx: number, wy: number): [number, number] => [wx * 4 + 20, 400 - wy * 4],
      } as never;
      if (opts.includeMarkups !== false) opts.drawMarkups?.(ctx2d, 800, 600, fakeCam);
      if (opts.includeMeasurements !== false) opts.drawMeasurements?.(ctx2d, 800, 600, fakeCam);
      return {
        blob: new Blob(),
        width: 800,
        height: 600,
        watermarkApplied: false,
        _scratch: scratch,
      } as never;
    });

    for (const scope of ['current', 'extents', 'window'] as const) {
      const res = (await sdk.screenshot({
        scope,
        ...(scope === 'window' ? { windowBboxWcs: [0, 0, 100, 100] } : {}),
      })) as unknown as { _scratch: MiniEl };
      expect(capSpy).toHaveBeenCalled();
      const callOpts = capSpy.mock.calls[capSpy.mock.calls.length - 1]![0]!;
      expect(typeof callOpts.drawMarkups).toBe('function');
      expect(typeof callOpts.drawMeasurements).toBe('function');
      // Both annotation stroke and measurement callout text rendered onto capture canvas
      expect(res._scratch.drawOps.some((o) => o.op === 'stroke' && o.strokeStyle === '#f87171')).toBe(
        true,
      );
      expect(res._scratch.drawnTexts.some((t) => t.startsWith('M1 长度 '))).toBe(true);
    }

    // Monochrome & paperThemeOverride='light' both resolve light-mode high-contrast palette
    const monoRes = (await sdk.screenshot({ plotStyle: 'monochrome' })) as unknown as {
      _scratch: MiniEl;
    };
    expect(monoRes._scratch.drawOps.some((o) => o.op === 'stroke' && o.strokeStyle === '#dc2626')).toBe(
      true,
    );
    const paperLightRes = (await sdk.screenshot({ paperThemeOverride: 'light' })) as unknown as {
      _scratch: MiniEl;
    };
    expect(
      paperLightRes._scratch.drawOps.some((o) => o.op === 'stroke' && o.strokeStyle === '#dc2626'),
    ).toBe(true);

    // Off-window measurement labels are excluded during capture (never clamped onto image edge)
    capSpy.mockImplementationOnce(async (opts = {}) => {
      const scratch = doc.createElement('canvas');
      const ctx2d = scratch.getContext('2d') as unknown as CanvasRenderingContext2D;
      const offscreenCam = {
        scale: 4,
        worldToScreen: (wx: number, wy: number): [number, number] => [wx * 4 + 2000, 400 - wy * 4],
      } as never;
      if (opts.includeMeasurements !== false) opts.drawMeasurements?.(ctx2d, 800, 600, offscreenCam);
      return { blob: new Blob(), width: 800, height: 600, watermarkApplied: false, _scratch: scratch } as never;
    });
    const offWinRes = (await sdk.screenshot({ scope: 'window', windowBboxWcs: [0, 0, 10, 10] })) as unknown as {
      _scratch: MiniEl;
    };
    expect(offWinRes._scratch.drawnTexts).toHaveLength(0);

    // Caller-provided custom callbacks are preserved without being overwritten
    const customMarkups = vi.fn();
    const customMeasures = vi.fn();
    await sdk.screenshot({ drawMarkups: customMarkups, drawMeasurements: customMeasures });
    expect(customMarkups).toHaveBeenCalledTimes(1);
    expect(customMeasures).toHaveBeenCalledTimes(1);

    sdk.destroy();
  });

  it('exposes exact RiFileCopyLine copy icon and cross-platform scoped CSS resets + neutral expanded tile style', () => {
    expect(SDK_ICON_REMIX_COMPONENTS.measureScale).toBe('RiPercentLine');
    expect(SDK_ICON_REMIX_COMPONENTS.copy).toBe('RiFileCopyLine');
    expect(REMIX_ICON_PATHS.copy).toBe(
      'M6.9998 6V3C6.9998 2.44772 7.44752 2 7.9998 2H19.9998C20.5521 2 20.9998 2.44772 20.9998 3V17C20.9998 17.5523 20.5521 18 19.9998 18H16.9998V20.9991C16.9998 21.5519 16.5499 22 15.993 22H4.00666C3.45059 22 3 21.5554 3 20.9991L3.0026 7.00087C3.0027 6.44811 3.45264 6 4.00942 6H6.9998ZM5.00242 8L5.00019 20H14.9998V8H5.00242ZM8.9998 6H16.9998V16H18.9998V4H8.9998V6Z',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage input[type="number"]::-webkit-outer-spin-button',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage input[type="number"]::-webkit-inner-spin-button',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain('-moz-appearance:textfield');
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage input[type="search"]::-webkit-search-cancel-button',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage .xcad-sdk-scale-prefix,.xcad-sdk-stage .xcad-sdk-scale-input { font-family:inherit; font-variant-numeric:tabular-nums }',
    );
    expect(XCAD_SDK_SCOPED_CSS).toContain(
      '.xcad-sdk-stage .xcad-sdk-tool-tile.is-expanded{background:var(--sc);border-color:var(--ol);color:var(--fg);font-weight:500}',
    );
  });

  it('decouples setProportion disclosure toggle from active measure tool radio highlight/hint and commits decimal text input only on Enter/blur/Apply', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    await sdk.render(modelBuf.slice(0));

    const stage = sdk.getStageElement() as unknown as MiniEl;
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    // Activate coordinate tool
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'coordinate')[0]!.click();

    const getCoordBtn = () =>
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'coordinate')[0]!;
    const getScaleBtn = () =>
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'setProportion')[0]!;
    const getHintText = () =>
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-hint-text') === '1')[0]!.textContent;

    expect(getCoordBtn().getAttribute('role')).toBe('radio');
    expect(getCoordBtn().getAttribute('aria-checked')).toBe('true');
    expect(getCoordBtn().classList.contains('is-active')).toBe(true);
    expect(getScaleBtn().getAttribute('role')).toBeNull();
    expect(getScaleBtn().getAttribute('aria-expanded')).toBe('false');
    expect(getScaleBtn().classList.contains('is-active')).toBe(false);
    expect(getScaleBtn().classList.contains('is-expanded')).toBe(false);
    expect(getScaleBtn().children).toHaveLength(2);
    expect(getScaleBtn().queryAll((el) => el.tagName === 'SPAN')[0]!.textContent).toBe('设置比例');

    // Open scale drawer -> coordinate tool MUST keep .is-active, aria-checked="true", and its step hint!
    getScaleBtn().click();
    expect(getScaleBtn().getAttribute('aria-expanded')).toBe('true');
    expect(getScaleBtn().classList.contains('is-expanded')).toBe(true);
    expect(getScaleBtn().classList.contains('is-active')).toBe(false);
    expect(getCoordBtn().classList.contains('is-active')).toBe(true);
    expect(getCoordBtn().getAttribute('aria-checked')).toBe('true');
    expect(getHintText()).toBe('捕捉任意端点或交点，读取世界坐标系 (X, Y)');

    // Scale input uses type="text" and inputmode="decimal"
    const getScaleInput = () =>
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-scale-input') === '1')[0]!;
    const scaleInput = getScaleInput();
    expect(scaleInput.type).toBe('text');
    expect(scaleInput.getAttribute('inputmode')).toBe('decimal');
    expect(scaleInput.value).toBe('1');

    // Typing via @input must NOT commit prematurely
    scaleInput.value = '150';
    scaleInput.dispatch('input');
    expect(sdk.measures.proportion).toBe(1);

    // Invalid / malformed values on blur revert input text to current proportion (1) without committing partial prefix
    for (const bad of ['-5', '0', '1:100', '1,5', '100abc']) {
      getScaleInput().value = bad;
      getScaleInput().dispatch('blur');
      expect(sdk.measures.proportion).toBe(1);
      expect(getScaleInput().value).toBe('1');
    }

    // Valid value commits on blur
    getScaleInput().value = '150';
    getScaleInput().dispatch('blur');
    expect(sdk.measures.proportion).toBe(150);
    expect(getScaleInput().value).toBe('150');

    // Valid value commits on Enter
    getScaleInput().value = '50';
    getScaleInput().dispatch('keydown', { key: 'Enter' });
    expect(sdk.measures.proportion).toBe(50);

    // Re-open if closed and commit via Apply button
    if (stage.queryAll((el) => el.getAttribute('data-xcad-measure-scale-drawer') === '1').length === 0) {
      getScaleBtn().click();
    }
    getScaleInput().value = '20';
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-scale-apply') === '1')[0]!.click();
    expect(sdk.measures.proportion).toBe(20);

    sdk.destroy();
  });

  it('renders 图三 plain Chinese + units callouts, live coordinate preview, amber M1..Mn index, and capsule/Ctrl+C copy with check feedback', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const writeText = vi.fn().mockResolvedValue(undefined);
    const origClipboard = Object.getOwnPropertyDescriptor(globalThis.navigator, 'clipboard');
    Object.defineProperty(globalThis.navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    try {
      const sdk = new XCadSDK({
        container: container as unknown as HTMLElement,
        disableWorker: true,
      });
      await sdk.render(modelBuf.slice(0));

      const stage = sdk.getStageElement() as unknown as MiniEl;
      const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
      const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

      // 1. Live coordinate cursor preview before any click
      stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'coordinate')[0]!.click();
      canvasEl.dispatch('pointermove', { clientX: 200, clientY: 200 });
      expect(
        overlayEl.drawnTexts.some((t) => /^坐标 X -?\d+\.\d{2} mm · Y -?\d+\.\d{2} mm$/.test(t)),
      ).toBe(true);

      // Click to commit coordinate as M1
      canvasEl.dispatch('click', { clientX: 120, clientY: 100, detail: 1 });
      expect(
        overlayEl.drawnTexts.some((t) => /^M1 坐标 X -?\d+\.\d{2} mm · Y -?\d+\.\d{2} mm$/.test(t)),
      ).toBe(true);

      // 2. Commit length as M2 -> check 图三 plain Chinese + units format
      stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'length')[0]!.click();
      canvasEl.dispatch('click', { clientX: 120, clientY: 320, detail: 1 });
      canvasEl.dispatch('click', { clientX: 280, clientY: 320, detail: 1 });
      expect(overlayEl.drawnTexts.some((t) => /^M2 长度 \d+\.\d{2} mm$/.test(t))).toBe(true);
      expect(
        overlayEl.drawnTexts.some((t) =>
          /^ΔX -?\d+\.\d{2} mm · ΔY -?\d+\.\d{2} mm · 角度 \d+\.\d{2}°$/.test(t),
        ),
      ).toBe(true);

      // Select M2 card -> check capsule amber M2 index & 复制 button
      const cards = overlayEl.drawOps.filter((o) => o.op === 'roundRect') as Array<{
        x: number;
        y: number;
        w: number;
        h: number;
      }>;
      const m2Card = cards[1]!;
      canvasEl.dispatch('pointerdown', {
        button: 0,
        pointerId: 31,
        clientX: m2Card.x + 10,
        clientY: m2Card.y + 10,
      });
      doc.defaultView.dispatch('pointerup', { pointerId: 31 });

      const capsule = stage.queryAll((el) => el.getAttribute('data-xcad-measure-capsule') === '1')[0]!;
      expect(capsule).toBeTruthy();
      const idxBadge = capsule.queryAll((el) => el.getAttribute('data-xcad-measure-index') !== null)[0]!;
      expect(idxBadge.getAttribute('data-xcad-measure-index')).toBe('M2');
      expect(idxBadge.textContent).toBe('M2');

      const copyBtn = capsule.queryAll((el) => el.getAttribute('data-xcad-measure-action') === 'copy')[0]!;
      expect(copyBtn).toBeTruthy();
      expect(copyBtn.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );

      // Click copy -> writes formatMeasurementCopyText output and switches icon to check ONLY after writeText resolves
      copyBtn.click();
      expect(writeText).toHaveBeenCalledTimes(1);
      const copied1 = writeText.mock.calls[0]![0] as string;
      expect(copied1).toMatch(
        /^M2 长度 \d+\.\d{2} mm（ΔX -?\d+\.\d{2} mm · ΔY -?\d+\.\d{2} mm · 角度 \d+\.\d{2}°）$/,
      );
      expect(copyBtn.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );
      await Promise.resolve();
      await Promise.resolve();
      expect(copyBtn.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.check,
      );

      // Ctrl+C while selected copies the same formatted text
      doc.dispatch('keydown', {
        key: 'c',
        ctrlKey: true,
        repeat: false,
        target: stage,
        preventDefault: () => {},
      });
      expect(writeText).toHaveBeenCalledTimes(2);
      expect(writeText.mock.calls[1]![0]).toBe(copied1);

      // Rejected clipboard writeText MUST NOT show check feedback on newly selected M1
      const m1Card = cards[0]!;
      canvasEl.dispatch('pointerdown', {
        button: 0,
        pointerId: 32,
        clientX: m1Card.x + 10,
        clientY: m1Card.y + 10,
      });
      doc.defaultView.dispatch('pointerup', { pointerId: 32 });
      expect(
        stage
          .queryAll((el) => el.getAttribute('data-xcad-measure-index') !== null)[0]!
          .getAttribute('data-xcad-measure-index'),
      ).toBe('M1');
      const copyBtnM1 = stage.queryAll((el) => el.getAttribute('data-xcad-measure-action') === 'copy')[0]!;
      expect(copyBtnM1.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );
      writeText.mockRejectedValueOnce(new Error('denied'));
      copyBtnM1.click();
      await Promise.resolve();
      await Promise.resolve();
      expect(copyBtnM1.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );

      // Missing clipboard MUST NOT show check feedback
      Object.defineProperty(globalThis.navigator, 'clipboard', {
        configurable: true,
        value: undefined,
      });
      copyBtnM1.click();
      await Promise.resolve();
      expect(copyBtnM1.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );

      // Delayed resolution after switching selection MUST NOT mark newly selected card as copied
      let resolveDelayed!: () => void;
      const delayedWrite = vi.fn(
        () =>
          new Promise<void>((res) => {
            resolveDelayed = res;
          }),
      );
      Object.defineProperty(globalThis.navigator, 'clipboard', {
        configurable: true,
        value: { writeText: delayedWrite },
      });
      copyBtnM1.click();
      canvasEl.dispatch('pointerdown', {
        button: 0,
        pointerId: 33,
        clientX: m2Card.x + 10,
        clientY: m2Card.y + 10,
      });
      doc.defaultView.dispatch('pointerup', { pointerId: 33 });
      resolveDelayed();
      await Promise.resolve();
      await Promise.resolve();
      expect(copyBtnM1.queryAll((el) => el.tagName === 'PATH')[0]!.getAttribute('d')).toBe(
        REMIX_ICON_PATHS.copy,
      );

      sdk.destroy();
    } finally {
      if (origClipboard) {
        Object.defineProperty(globalThis.navigator, 'clipboard', origClipboard);
      } else {
        delete (globalThis.navigator as { clipboard?: unknown }).clipboard;
      }
    }
  });

  it('recalculates committed M1..Mn cards live on committed proportion change without premature typing jump and isolates proportions per layout and file', async () => {
    const modelBuf = await buildMultiLayoutCompactXcf(0);
    const paperBuf = await buildMultiLayoutCompactXcf(1);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });
    await sdk.render(modelBuf.slice(0), { fileId: 'file-A' });

    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

    // 1. Commit M1 length, M2 area, M3 angle at proportion 1
    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });

    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
    canvasEl.dispatch('click', { clientX: 300, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 400, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 400, clientY: 300, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });

    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'angle')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 400, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 400, detail: 1 });
    canvasEl.dispatch('click', { clientX: 100, clientY: 300, detail: 1 });

    const parseCardVal = (prefix: string): number => {
      const line = overlayEl.drawnTexts.find((t) => t.startsWith(prefix));
      expect(line).toBeTruthy();
      const m = /(\d+\.\d+)/.exec(line!.slice(prefix.length));
      expect(m).toBeTruthy();
      return Number.parseFloat(m![1]!);
    };
    const len1 = parseCardVal('M1 长度 ');
    const area1 = parseCardVal('M2 面积 ');
    const ang1 = parseCardVal('M3 角度 ');
    expect(len1).toBeGreaterThan(0);
    expect(area1).toBeGreaterThan(0);
    expect(ang1).toBeCloseTo(90, 1);

    // 2. Open scale drawer and type '2' via input event ONLY -> NO premature jump!
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'setProportion')[0]!.click();
    const scaleInput = stage.queryAll((el) => el.getAttribute('data-xcad-measure-scale-input') === '1')[0]!;
    scaleInput.value = '2';
    scaleInput.dispatch('input');
    expect(sdk.measures.proportion).toBe(1);
    expect(parseCardVal('M1 长度 ')).toBeCloseTo(len1, 4);
    expect(parseCardVal('M2 面积 ')).toBeCloseTo(area1, 4);
    expect(parseCardVal('M3 角度 ')).toBeCloseTo(ang1, 4);

    // 3. Commit via Enter -> M1 scales by 2, M2 area scales by 4, M3 angle stays invariant!
    scaleInput.dispatch('keydown', { key: 'Enter' });
    expect(sdk.measures.proportion).toBe(2);
    expect(parseCardVal('M1 长度 ')).toBeCloseTo(len1 * 2, 1);
    expect(parseCardVal('M2 面积 ')).toBeCloseTo(area1 * 4, 0);
    expect(parseCardVal('M3 角度 ')).toBeCloseTo(ang1, 4);

    // 4. Reset back to 1 -> exact original values restored with zero drift
    sdk.measures.setProportion(1);
    expect(parseCardVal('M1 长度 ')).toBeCloseTo(len1, 4);
    expect(parseCardVal('M2 面积 ')).toBeCloseTo(area1, 4);

    // 5. Layout & file isolation: Model=5 -> Paper defaults to 1 -> Paper=10 -> back to Model restores 5 -> file-B starts at 1
    sdk.measures.setProportion(5);
    expect(sdk.measures.proportion).toBe(5);

    await sdk.render(paperBuf.slice(0), { fileId: 'file-A' });
    expect(sdk.measures.proportion).toBe(1);
    sdk.measures.setProportion(10);
    expect(sdk.measures.proportion).toBe(10);

    await sdk.render(modelBuf.slice(0), { fileId: 'file-A' });
    expect(sdk.measures.proportion).toBe(5);

    await sdk.render(modelBuf.slice(0), { fileId: 'file-B' });
    expect(sdk.measures.proportion).toBe(1);

    sdk.destroy();
  });

  it('converts $INSUNITS=1 (inches) to mm across committed/live measurements, preserves pre-render setProportion, and isolates omitted-fileId renders', async () => {
    const inchBuf = await buildMultiLayoutCompactXcf(0, 1); // $INSUNITS=1 (Inches -> 25.4 mm/unit)
    const mmBuf = await buildMultiLayoutCompactXcf(0, 4);
    const tracker = createMockGlTracker();
    const doc = new MiniDoc(() => tracker.gl);
    const container = doc.createElement('div');
    doc.body.appendChild(container);

    const sdk = new XCadSDK({
      container: container as unknown as HTMLElement,
      disableWorker: true,
    });

    // 1. setProportion() called BEFORE first render() must survive initial load
    expect(sdk.measures.setProportion(2)).toBe(2);
    await sdk.render(inchBuf.slice(0));
    expect(sdk.measures.proportion).toBe(2);

    // 2. $INSUNITS=1 (inches) converts raw drawing units by 25.4 mm/unit (* proportion)
    const viewer = sdk.getViewer();
    const modelSpace = {
      kind: 'model' as const,
      spaceCode: -1 as const,
      viewportId: null,
      viewportScale: 1 as const,
      linearScale: 1 as const,
      isTilted3dProjection: false as const,
    };
    vi.spyOn(viewer, 'measureLengthBetweenWorld').mockReturnValue({
      kind: 'length',
      space: modelSpace,
      spaceKey: 'model',
      rawLength: 1,
      rawDx: 1,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [1, 0],
      p0True: [0, 0],
      p1True: [1, 0],
    });
    vi.spyOn(viewer, 'measureCoordinateAtWorld').mockReturnValue({
      kind: 'coordinate',
      space: modelSpace,
      spaceKey: 'model',
      rawX: 1,
      rawY: 2,
      wcs3d: [1, 2, 0],
      pointRte: [1, 2],
    });
    vi.spyOn(viewer, 'measurePolygonAreaWorld').mockReturnValue({
      kind: 'area',
      mode: 'polygon',
      space: modelSpace,
      spaceKey: 'model',
      rawArea: 1,
      rawPerimeter: 4,
      isSelfIntersecting: false,
      pointsRte: [[0, 0], [1, 0], [1, 1], [0, 1]],
      ringLoopsRte: [],
      centroidRte: [0.5, 0.5],
      bboxRte: [0, 0, 1, 1],
    });

    sdk.measures.setProportion(1);
    const stage = sdk.getStageElement() as unknown as MiniEl;
    const canvasEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-canvas'))[0]!;
    const overlayEl = stage.queryAll((el) => el.classList.contains('xcad-sdk-overlay'))[0]!;

    stage.queryAll((el) => el.getAttribute('data-xcad-cmd') === 'measures')[0]!.click();
    // Length: 1 inch -> 25.40 mm
    canvasEl.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 100, detail: 1 });
    expect(overlayEl.drawnTexts).toContain('M1 长度 25.40 mm');

    // Area: 1 sq inch -> 645.16 mm², perimeter 4 in -> 101.60 mm
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'area')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 200, detail: 1 });
    canvasEl.dispatch('click', { clientX: 200, clientY: 300, detail: 1 });
    canvasEl.dispatch('dblclick', { defaultPrevented: false });
    expect(overlayEl.drawnTexts).toContain('M2 面积 645.16 mm²');
    expect(overlayEl.drawnTexts).toContain('周长 101.60 mm');

    // Live coordinate preview: (1, 2) in -> X 25.40 mm · Y 50.80 mm
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'coordinate')[0]!.click();
    canvasEl.dispatch('pointermove', { clientX: 150, clientY: 150 });
    expect(overlayEl.drawnTexts).toContain('坐标 X 25.40 mm · Y 50.80 mm');

    // 1-point arc chord draft: 1 in -> 弦长 25.40 mm
    stage.queryAll((el) => el.getAttribute('data-xcad-measure-tool') === 'arc')[0]!.click();
    canvasEl.dispatch('click', { clientX: 100, clientY: 100, detail: 1 });
    canvasEl.dispatch('pointermove', { clientX: 200, clientY: 100 });
    expect(overlayEl.drawnTexts).toContain('弦长 25.40 mm');

    // 3. Omitted fileId isolation: set proportion=7 on drawing 1, then render drawing 2 without fileId -> resets to 1
    sdk.measures.setProportion(7);
    expect(sdk.measures.proportion).toBe(7);
    await sdk.render(mmBuf.slice(0));
    expect(sdk.measures.proportion).toBe(1);

    sdk.destroy();
  });
});
