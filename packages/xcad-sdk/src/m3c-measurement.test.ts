import { beforeAll, describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  RING_FLAG_HAS_HOLES,
  XCF_ARC0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_MODE_COMPACT,
  XCF_RNG0_RECORD_BYTES,
  XCF_RNL0_RECORD_BYTES,
  XCF_RNV0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  ensureCoreInitialized,
  xcadInsunitsToMm,
} from 'xcad-wasm-worker';
import { XCadViewer } from './index.js';
import {
  MeasurementSessionStore,
  evaluateThreePointArcDraft,
  formatCalibrationScaleBadge,
  formatEvaluatedSpaceScaleBadge,
  formatMeasurementCopyText,
  resolveInsunitsToMm,
  serializeMeasurementsCsv,
  solveThreePointDirectedArc,
  type MeasureSpaceDescriptor,
} from './index.js';

const MODEL_SPACE: MeasureSpaceDescriptor = {
  kind: 'model',
  spaceCode: -1,
  viewportId: null,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};

const PAPER_SPACE: MeasureSpaceDescriptor = {
  kind: 'paper',
  spaceCode: 0,
  viewportId: 0,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};

describe('M3c MeasurementSessionStore & INSUNITS (Cycle 9)', () => {
  beforeAll(async () => {
    await ensureCoreInitialized();
  });

  it('isolates ledgers by docId:layoutId and losslessly re-evaluates raw f64 truth across unit and precision switches', () => {
    // Verify WASM $INSUNITS matrix including unitless & US Survey Feet (21..24)
    expect(resolveInsunitsToMm(0, 0, null)).toBe(25.4);
    expect(resolveInsunitsToMm(0, 1, null)).toBe(1.0);
    expect(resolveInsunitsToMm(21, 1, null)).toBeCloseTo(1_200_000 / 3937, 10);
    expect(resolveInsunitsToMm(24, 1, null)).toBeCloseTo(6_336_000_000 / 3937, 6);
    expect(resolveInsunitsToMm(99, 1, null)).toBe(1.0);

    const store = new MeasurementSessionStore();
    const sA = 'doc-1:layout-model';
    const sB = 'doc-1:layout-paper';

    const lenItem = store.addItem(sA, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 3048.0,
      rawDx: 3048.0,
      rawDy: 0.0,
      angleDeg: 0.0,
      p0Rte: [0, 0],
      p1Rte: [3048, 0],
      p0True: [0, 0],
      p1True: [3048, 0],
    });
    const areaItem = store.addItem(sA, {
      kind: 'area',
      mode: 'polygon',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArea: 2_000_000.0,
      rawPerimeter: 6000.0,
      isSelfIntersecting: false,
      pointsRte: [
        [0, 0],
        [2000, 0],
        [2000, 1000],
        [0, 1000],
      ],
      ringLoopsRte: [],
      centroidRte: [1000, 500],
      bboxRte: [0, 0, 2000, 1000],
    });
    store.addItem(sB, {
      kind: 'coordinate',
      space: PAPER_SPACE,
      spaceKey: 'paper',
      rawX: 420.0,
      rawY: 297.0,
      wcs3d: [420.0, 297.0, 0.0],
      pointRte: [420.0, 297.0],
    });

    expect(store.getItems(sA)).toHaveLength(2);
    expect(store.getItems(sB)).toHaveLength(1);

    const metaMm = { insUnits: 4, measurement: 1 };
    store.setDisplayUnit('ft');
    store.setPrecision(4);
    const evalFt = store.evaluateItem(lenItem, metaMm);
    expect(evalFt.primaryValue).toBeCloseTo(10.0, 10);
    expect(evalFt.primaryFormatted).toBe('10.0000 ft');

    store.setDisplayUnit('m');
    store.setPrecision(3);
    const evalAreaM = store.evaluateItem(areaItem, metaMm);
    expect(evalAreaM.primaryValue).toBeCloseTo(2.0, 10);
    expect(evalAreaM.primaryFormatted).toBe('2.000 m²');

    // Switch back to mm -> zero rounding drift on raw geometric truth!
    store.setDisplayUnit('mm');
    store.setPrecision(9); // clamped to 6
    expect(store.getFormatSettings().precision).toBe(6);
    const evalBack = store.evaluateItem(lenItem, metaMm);
    expect(evalBack.primaryValue).toBeCloseTo(3048.0, 12);
    expect(evalBack.primaryFormatted).toBe('3048.000000 mm');
  });

  it('isolates M-07 k_cal per (docId, layoutId, MeasureSpace), supports presets & 2-point calibration, callout offsets, and RFC 4180 CSV export (Cycle 10)', () => {
    const store = new MeasurementSessionStore();
    const sessionKey = 'doc-2:layout-a1';
    const meta = { insUnits: 4, measurement: 1 };

    const vp1: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 1,
      viewportId: 1,
      viewportScale: 0.01,
      linearScale: 100,
      isTilted3dProjection: false,
    };
    const vp2: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 2,
      viewportId: 2,
      viewportScale: 0.02,
      linearScale: 50,
      isTilted3dProjection: true,
    };

    // PaperViewport(1) defaults to k_cal = 1.0 (VPT0.scale_f64 already unprojects to Model Space!)
    expect(store.getCalibration(sessionKey, 'vp:1').factor).toBe(1.0);
    expect(store.getCalibration(sessionKey, 'paper').factor).toBe(1.0);

    const paperLen = store.addItem(sessionKey, {
      kind: 'length',
      space: PAPER_SPACE,
      spaceKey: 'paper',
      rawLength: 50.0,
      rawDx: 50.0,
      rawDy: 0.0,
      angleDeg: 0.0,
      p0Rte: [0, 0],
      p1Rte: [50, 0],
      p0True: [0, 0],
      p1True: [50, 0],
      label: 'Title, "A1" Border',
    });
    const vp1Len = store.addItem(sessionKey, {
      kind: 'length',
      space: vp1,
      spaceKey: 'vp:1',
      rawLength: 3000.0,
      rawDx: 3000.0,
      rawDy: 0.0,
      angleDeg: 0.0,
      p0Rte: [0, 0],
      p1Rte: [30, 0],
      p0True: [0, 0],
      p1True: [3000, 0],
    });
    const vp2Area = store.addItem(sessionKey, {
      kind: 'area',
      mode: 'ring',
      space: vp2,
      spaceKey: 'vp:2',
      rawArea: 1_000_000.0,
      rawPerimeter: 4000.0,
      isSelfIntersecting: false,
      pointsRte: [],
      ringLoopsRte: [],
      centroidRte: [0, 0],
      bboxRte: [0, 0, 20, 20],
    });
    const vp2Angle = store.addItem(sessionKey, {
      kind: 'angle',
      mode: 'two-line',
      space: vp2,
      spaceKey: 'vp:2',
      angleDeg: 45.0,
      supplementaryDeg: 135.0,
      isParallel: false,
      vertexRte: [0, 0],
      vertexTrue: [0, 0],
      ray1AngleRad: 0,
      ray2AngleRad: Math.PI / 4,
      pointsRte: [],
    });

    // Calibrate PaperSheet via preset 1:100 -> ONLY PaperSheet scales, NEVER vp:1 or vp:2!
    store.setCalibrationPreset(sessionKey, 'paper', '1:100');
    expect(store.evaluateItem(paperLen, meta).primaryValue).toBeCloseTo(5000.0, 9);
    expect(store.evaluateItem(vp1Len, meta).primaryValue).toBeCloseTo(3000.0, 9);
    expect(store.evaluateItem(vp2Area, meta).primaryValue).toBeCloseTo(1_000_000.0, 9);

    // 2-point reference calibration on vp:2: measured 5000 mm raw == real 10 m => k_cal = 2.0
    const cal2 = store.calibrateByTwoPointReference(sessionKey, 'vp:2', 5000.0, 10.0, 'm', 1.0);
    expect(cal2.factor).toBeCloseTo(2.0, 10);
    // vp:2 area scales by k_cal^2 = 4.0, perimeter by 2.0, angle stays 45.0°; vp:1 untouched!
    const evVp2Area = store.evaluateItem(vp2Area, meta);
    expect(evVp2Area.primaryValue).toBeCloseTo(4_000_000.0, 9);
    expect(evVp2Area.values.perimeter).toBeCloseTo(8000.0, 9);
    expect(evVp2Area.isTilted3dProjection).toBe(true);
    expect(store.evaluateItem(vp2Angle, meta).primaryValue).toBeCloseTo(45.0, 9);
    expect(store.evaluateItem(vp1Len, meta).primaryValue).toBeCloseTo(3000.0, 9);

    // Draggable callout offset state
    expect(store.setCalloutOffset(sessionKey, paperLen.id, [24, -18])).toBe(true);
    expect(store.getItem(sessionKey, paperLen.id)?.calloutOffsetPx).toEqual([24, -18]);

    // RFC 4180 CSV export with quote/comma escaping and live evaluated values
    const csv = serializeMeasurementsCsv(store.evaluateSession(sessionKey, meta));
    const lines = csv.split('\r\n');
    expect(lines[0]).toBe(
      'ID,Type,Label,Space,PrimaryValue,Unit,SecondaryDetails,CalibrationFactor,Tilted3DProjection',
    );
    expect(lines.length).toBe(5);
    expect(lines[1]).toContain('"Title, ""A1"" Border"');
    expect(lines[1]).toContain('5000.00');
    expect(lines[3]).toContain('4000000.00');
    expect(lines[3]).toContain('true');

    // Reset calibration restores 1.0 cleanly
    store.resetCalibration(sessionKey, 'vp:2');
    expect(store.evaluateItem(vp2Area, meta).primaryValue).toBeCloseTo(1_000_000.0, 9);
  });
});

function align8(n: number): number {
  return (n + 7) & ~7;
}

async function buildPaperXcfFixture(): Promise<ArrayBuffer> {
  // Paper layout (layout_kind = 1), origin (0,0), insUnits = 4 (mm), measurement = 1 (metric)
  const head = new Uint8Array(64);
  const hdv = new DataView(head.buffer);
  hdv.setFloat64(0, 0, true);
  hdv.setFloat64(8, 0, true);
  hdv.setFloat64(16, 841, true);
  hdv.setFloat64(24, 594, true);
  hdv.setFloat64(32, 0, true);
  hdv.setFloat64(40, 0, true);
  hdv.setFloat32(48, 1, true);
  hdv.setUint16(52, 4, true); // mm
  head[54] = 1; // metric
  head[55] = 1; // paper space layout!

  // LYR0: single visible layer 0
  const lyr0 = new Uint8Array(24);
  const ldv = new DataView(lyr0.buffer);
  ldv.setUint32(0, 0, true);
  ldv.setUint32(4, 0, true);
  ldv.setUint32(8, 0, true);
  lyr0[12] = 255;
  lyr0[13] = 255;
  lyr0[14] = 255;
  lyr0[15] = 255;
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);

  // VPT0: 2 viewports:
  //   vp1: planar +Z, scale 0.01 (1:100), twist PI/2, modelTarget (10000, 20000, 0), rect [50..350, 50..250] (center 200,150 size 300x200)
  //   vp2: tilted 3D (1,1,1), scale 0.02 (1:50), rect [450..650, 50..250] (center 550,150 size 200x200)
  const vpt0 = new Uint8Array(XCF_VPT0_RECORD_BYTES * 2);
  const vdv = new DataView(vpt0.buffer);
  const writeVp = (
    idx: number,
    id: number,
    target: [number, number, number],
    dir: [number, number, number],
    twist: number,
    scale: number,
    pc: [number, number],
    ps: [number, number],
  ) => {
    const o = idx * XCF_VPT0_RECORD_BYTES;
    vdv.setFloat64(o + 0, target[0], true);
    vdv.setFloat64(o + 8, target[1], true);
    vdv.setFloat64(o + 16, target[2], true);
    vdv.setFloat64(o + 24, dir[0], true);
    vdv.setFloat64(o + 32, dir[1], true);
    vdv.setFloat64(o + 40, dir[2], true);
    vdv.setFloat64(o + 48, 0, true);
    vdv.setFloat64(o + 56, 0, true);
    vdv.setFloat64(o + 64, twist, true);
    vdv.setFloat64(o + 72, scale, true);
    vdv.setFloat32(o + 80, pc[0], true);
    vdv.setFloat32(o + 84, pc[1], true);
    vdv.setFloat32(o + 88, ps[0], true);
    vdv.setFloat32(o + 92, ps[1], true);
    vdv.setUint32(o + 96, 0, true);
    vdv.setUint32(o + 100, 0, true);
    vpt0[o + 104] = id;
  };
  writeVp(0, 1, [10000, 20000, 0], [0, 0, 1], Math.PI / 2, 0.01, [200, 150], [300, 200]);
  writeVp(1, 2, [0, 0, 0], [1, 1, 1], 0, 0.02, [550, 150], [200, 200]);

  // ARC0: quarter-circle arc in vp1, center=(200,150), layout R=10 (true R=1000), sweep=PI/2
  const arc0 = new Uint8Array(XCF_ARC0_RECORD_BYTES);
  const adv = new DataView(arc0.buffer);
  adv.setFloat64(0, 200, true);
  adv.setFloat64(8, 150, true);
  adv.setFloat64(16, 10, true);
  adv.setFloat64(24, 0, true);
  adv.setFloat64(32, Math.PI / 2, true);
  adv.setUint32(40, 77, true);
  adv.setUint16(44, 0, true);
  arc0[46] = 1; // vp1
  arc0[47] = 0;

  // RNG0 + RNL0 + RNV0:
  //   ring 0: A1 paper border (vp=0, [0..841, 0..594], area=499554, perim=2870)
  //   ring 1: vp1 room with hole ([100..160, 100..140] minus [120..130, 110..120], layout area=2400-100=2300, perim=200+40=240)
  const rng0 = new Uint8Array(XCF_RNG0_RECORD_BYTES * 2);
  const rdv = new DataView(rng0.buffer);
  const rnl0 = new Uint8Array(XCF_RNL0_RECORD_BYTES * 3);
  const lndv = new DataView(rnl0.buffer);
  const rnv0 = new Uint8Array(XCF_RNV0_RECORD_BYTES * 12);
  const vndv = new DataView(rnv0.buffer);

  const verts: [number, number][] = [
    [0, 0], [841, 0], [841, 594], [0, 594],
    [100, 100], [160, 100], [160, 140], [100, 140],
    [120, 110], [130, 110], [130, 120], [120, 120],
  ];
  verts.forEach(([x, y], i) => {
    vndv.setFloat32(i * 8, x, true);
    vndv.setFloat32(i * 8 + 4, y, true);
  });
  [0, 4, 8].forEach((start, i) => {
    lndv.setUint32(i * 8, start, true);
    lndv.setUint32(i * 8 + 4, 4, true);
  });

  // ring 0 (A1 paper border)
  rdv.setFloat32(0, 0, true);
  rdv.setFloat32(4, 0, true);
  rdv.setFloat32(8, 841, true);
  rdv.setFloat32(12, 594, true);
  rdv.setFloat64(16, 841 * 594, true);
  rdv.setFloat64(24, 2 * (841 + 594), true);
  rdv.setFloat32(32, 420.5, true);
  rdv.setFloat32(36, 297, true);
  rdv.setUint32(40, 0, true);
  rdv.setUint32(44, 1, true);
  rdv.setUint32(48, 10, true);
  rdv.setUint16(52, 0, true);
  rng0[54] = 0; // vp=0
  rng0[55] = 0;

  // ring 1 (vp1 room with hole)
  const o1 = XCF_RNG0_RECORD_BYTES;
  rdv.setFloat32(o1 + 0, 100, true);
  rdv.setFloat32(o1 + 4, 100, true);
  rdv.setFloat32(o1 + 8, 160, true);
  rdv.setFloat32(o1 + 12, 140, true);
  rdv.setFloat64(o1 + 16, 2300, true);
  rdv.setFloat64(o1 + 24, 240, true);
  rdv.setFloat32(o1 + 32, 130, true);
  rdv.setFloat32(o1 + 36, 120, true);
  rdv.setUint32(o1 + 40, 1, true);
  rdv.setUint32(o1 + 44, 2, true);
  rdv.setUint32(o1 + 48, 20, true);
  rdv.setUint16(o1 + 52, 0, true);
  rng0[o1 + 54] = 1; // vp=1
  rng0[o1 + 55] = RING_FLAG_HAS_HOLES;

  const chunks = [
    { tag: 'HEAD', payload: head },
    { tag: 'LYR0', payload: lyr0 },
    { tag: 'VPT0', payload: vpt0 },
    { tag: 'ARC0', payload: arc0 },
    { tag: 'RNG0', payload: rng0 },
    { tag: 'RNL0', payload: rnl0 },
    { tag: 'RNV0', payload: rnv0 },
  ];
  let rawLen = 0;
  for (const c of chunks) rawLen += 8 + align8(c.payload.byteLength);
  const raw = new Uint8Array(rawLen);
  const rawDv = new DataView(raw.buffer);
  let off = 0;
  for (const c of chunks) {
    for (let i = 0; i < 4; i += 1) raw[off + i] = c.tag.charCodeAt(i);
    rawDv.setUint32(off + 4, c.payload.byteLength, true);
    raw.set(c.payload, off + 8);
    off += 8 + align8(c.payload.byteLength);
  }
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  const hdrDv = new DataView(hdr.buffer);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0);
  hdrDv.setUint16(4, 1, true);
  hdrDv.setUint16(6, XCF_MODE_COMPACT, true);
  hdrDv.setUint32(8, chunks.length, true);
  hdrDv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  hdrDv.setUint32(16, lo, true);
  hdrDv.setUint32(20, hi, true);
  const out = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  out.set(hdr, 0);
  out.set(raw, XCF_HEADER_BYTES);
  return out.buffer;
}

function makeMockCanvas(): HTMLCanvasElement {
  const glMock: Record<string, unknown> = {
    VERTEX_SHADER: 0x8b31, FRAGMENT_SHADER: 0x8b30, COMPILE_STATUS: 0x8b81, LINK_STATUS: 0x8b82,
    ARRAY_BUFFER: 0x8892, STATIC_DRAW: 0x88e4, DYNAMIC_DRAW: 0x88e8, UNIFORM_BUFFER: 0x8a11,
    FRAMEBUFFER: 0x8d40, READ_FRAMEBUFFER: 0x8ca8, DRAW_FRAMEBUFFER: 0x8ca9, RENDERBUFFER: 0x8d41,
    COLOR_ATTACHMENT0: 0x8ce0, DEPTH_STENCIL_ATTACHMENT: 0x821a, DEPTH24_STENCIL8: 0x88f0,
    RGBA8: 0x8058, RGBA: 0x1908, UNSIGNED_BYTE: 0x1401, FLOAT: 0x1406, UNSIGNED_INT: 0x1405,
    TEXTURE_2D: 0x0de1, TEXTURE_2D_ARRAY: 0x8c1a, TEXTURE0: 0x84c0,
    TEXTURE_MIN_FILTER: 0x2801, TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802, TEXTURE_WRAP_T: 0x2803, LINEAR: 0x2601, NEAREST: 0x2600,
    CLAMP_TO_EDGE: 0x812f, COLOR_BUFFER_BIT: 0x4000, DEPTH_BUFFER_BIT: 0x0100, STENCIL_BUFFER_BIT: 0x0400,
    DEPTH_TEST: 0x0b71, STENCIL_TEST: 0x0b90, BLEND: 0x0be2, SCISSOR_TEST: 0x0c11,
    LEQUAL: 0x0203, ALWAYS: 0x0207, EQUAL: 0x0202, NOTEQUAL: 0x0205,
    KEEP: 0x1e00, REPLACE: 0x1e01, INVERT: 0x150a, SRC_ALPHA: 0x0302, ONE_MINUS_SRC_ALPHA: 0x0303,
    TRIANGLES: 0x0004, LINES: 0x0001, MAX_SAMPLES: 0x8d57, UNPACK_ALIGNMENT: 0x0cf5,
    getParameter: (p: number) => (p === 0x8d57 ? 0 : 4096),
    getExtension: () => null, createShader: () => ({}), shaderSource: () => {}, compileShader: () => {},
    getShaderParameter: () => true, getShaderInfoLog: () => '', deleteShader: () => {},
    createProgram: () => ({}), attachShader: () => {}, linkProgram: () => {},
    getProgramParameter: () => true, getProgramInfoLog: () => '', deleteProgram: () => {},
    useProgram: () => {}, getUniformLocation: () => ({}), getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {}, uniform1i: () => {}, uniform1f: () => {}, uniform2f: () => {},
    uniform3f: () => {}, uniform4f: () => {}, uniformMatrix3fv: () => {},
    createBuffer: () => ({}), deleteBuffer: () => {}, bindBuffer: () => {}, bindBufferBase: () => {},
    bufferData: () => {}, bufferSubData: () => {}, createVertexArray: () => ({}), deleteVertexArray: () => {},
    bindVertexArray: () => {}, enableVertexAttribArray: () => {}, vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {}, createFramebuffer: () => ({}), deleteFramebuffer: () => {},
    bindFramebuffer: () => {}, framebufferTexture2D: () => {}, framebufferRenderbuffer: () => {},
    createRenderbuffer: () => ({}), deleteRenderbuffer: () => {}, bindRenderbuffer: () => {},
    renderbufferStorage: () => {}, renderbufferStorageMultisample: () => {}, blitFramebuffer: () => {},
    createTexture: () => ({}), deleteTexture: () => {}, activeTexture: () => {}, bindTexture: () => {},
    texParameteri: () => {}, texImage2D: () => {}, texStorage3D: () => {}, texSubImage3D: () => {},
    pixelStorei: () => {}, viewport: () => {}, scissor: () => {}, enable: () => {}, disable: () => {},
    depthFunc: () => {}, depthMask: () => {}, stencilFunc: () => {}, stencilOp: () => {},
    stencilMask: () => {}, colorMask: () => {}, blendFunc: () => {}, clearColor: () => {},
    clearDepth: () => {}, clearStencil: () => {}, clear: () => {}, drawArrays: () => {},
    drawArraysInstanced: () => {}, vertexAttribDivisor: () => {}, finish: () => {},
    checkFramebufferStatus: () => 0x8cd5, FRAMEBUFFER_COMPLETE: 0x8cd5,
    texSubImage2D: () => {}, generateMipmap: () => {},
  };
  const glProxy = new Proxy(glMock, {
    get(target, prop) {
      if (prop in target) return target[prop as string];
      return () => {};
    },
  });
  return {
    width: 800,
    height: 600,
    clientWidth: 800,
    clientHeight: 600,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) }),
    getContext: () => glProxy,
    addEventListener: () => {},
    removeEventListener: () => {},
    setPointerCapture: () => {},
    releasePointerCapture: () => {},
  } as unknown as HTMLCanvasElement;
}

describe('M3c XCadViewer End-to-End WASM Measurement APIs (Cycle 11)', () => {
  beforeAll(async () => {
    await ensureCoreInitialized();
  });

  it('locks spaces, unprojects planar/tilted viewports, picks rings/arcs, and solves all M-01..M-06 tools via WASM', async () => {
    const viewer = new XCadViewer(makeMockCanvas(), { disableWorker: true });
    try {
      const buf = await buildPaperXcfFixture();
      await viewer.loadSceneBuffer('doc-m3c:layout-paper-1', buf, {
        docId: 'doc-m3c',
        layoutId: 'layout-paper-1',
      });

      // 1. First-pick space resolution
      const spVp1 = viewer.resolveMeasureSpaceAtWorld(200, 150);
      expect(spVp1.kind).toBe('viewport');
      expect(spVp1.viewportId).toBe(1);
      expect(spVp1.linearScale).toBeCloseTo(100, 9);
      expect(spVp1.isTilted3dProjection).toBe(false);

      // Primitive at vp==0 over viewport locks to PaperSheet!
      const spPaperOverride = viewer.resolveMeasureSpaceAtWorld(200, 150, 0);
      expect(spPaperOverride.kind).toBe('paper');

      // Free-space inside tilted 3D vp2 flags isTilted3dProjection = true
      const spVp2 = viewer.resolveMeasureSpaceAtWorld(550, 150);
      expect(spVp2.kind).toBe('viewport');
      expect(spVp2.viewportId).toBe(2);
      expect(spVp2.isTilted3dProjection).toBe(true);
      expect(spVp2.linearScale).toBeCloseTo(50, 9);

      // Locked viewport boundary check
      expect(viewer.isPointInLockedViewportAtWorld(200, 150, 1)).toBe(true);
      expect(viewer.isPointInLockedViewportAtWorld(10, 10, 1)).toBe(false);

      // 2. M-01 Length & M-02 Polyline & M-05 Coordinate in rotated 1:100 vp1
      const len = viewer.measureLengthBetweenWorld({ x: 200, y: 150 }, { x: 230, y: 190 }, spVp1);
      expect(len.rawLength).toBeCloseTo(5000.0, 6); // 50 paper mm * 100 = 5000 mm
      const poly = viewer.measurePolylineWorld(
        [{ x: 200, y: 150 }, { x: 230, y: 150 }, { x: 230, y: 190 }],
        spVp1,
      );
      expect(poly.rawTotalLength).toBeCloseTo(7000.0, 6);
      const coord = viewer.measureCoordinateAtWorld(200, 150, spVp1);
      expect(coord.rawX).toBeCloseTo(10000, 6);
      expect(coord.rawY).toBeCloseTo(20000, 6);

      // 3. M-03 Mode A: 1-click closed ring inside vp1 room (beats A1 border, returns 2 loops!)
      const ring = viewer.pickAndMeasureRingAreaAtWorld(110, 110, { radiusWorld: 2.0 });
      expect(ring).not.toBeNull();
      expect(ring!.space.viewportId).toBe(1);
      expect(ring!.rawArea).toBeCloseTo(2300 * 10000, 3); // 23,000,000 mm^2
      expect(ring!.rawPerimeter).toBeCloseTo(240 * 100, 6);
      expect(ring!.ringLoopsRte).toHaveLength(2);

      // M-03 Mode B: Self-intersecting bowtie via WASM
      const bowtie = viewer.measurePolygonAreaWorld(
        [{ x: 200, y: 150 }, { x: 210, y: 160 }, { x: 210, y: 150 }, { x: 200, y: 160 }],
        spVp1,
      );
      expect(bowtie).not.toBeNull();
      expect(bowtie!.isSelfIntersecting).toBe(true);
      expect(bowtie!.rawArea).toBeCloseTo(50 * 10000, 3);

      // 4. M-04 Angle: parallel guard + cursor sector + 3-point
      const parAng = viewer.measureAngleFromLinesWorld(
        [{ x: 200, y: 150 }, { x: 220, y: 150 }],
        [{ x: 200, y: 160 }, { x: 220, y: 160 }],
        null,
        spVp1,
      );
      expect(parAng.isParallel).toBe(true);
      expect(parAng.angleDeg).toBe(0);

      const rightAng = viewer.measureAngleFromPointsWorld(
        { x: 200, y: 150 },
        { x: 210, y: 150 },
        { x: 200, y: 160 },
        spVp1,
      );
      expect(rightAng.angleDeg).toBeCloseTo(90, 6);

      // 5. M-06 Arc: exact ARC0 pick + 3-point fallback & collinear guard
      const arcHit = viewer.pickAndMeasureArcAtWorld(210, 150, { radiusWorld: 2.0 });
      expect(arcHit).not.toBeNull();
      expect(arcHit!.rawRadius).toBeCloseTo(1000, 6);
      expect(arcHit!.rawArcLength).toBeCloseTo(1000 * (Math.PI / 2), 6);
      expect(arcHit!.centralAngleDeg).toBeCloseTo(90, 6);

      const arc3 = viewer.measureArcFrom3PointsWorld(
        { x: 210, y: 150 },
        { x: 200, y: 160 },
        { x: 190, y: 150 },
        spVp1,
      );
      expect(arc3).not.toBeNull();
      expect(arc3!.rawRadius).toBeCloseTo(1000, 6);
      expect(arc3!.centralAngleDeg).toBeCloseTo(180, 6);

      expect(
        viewer.measureArcFrom3PointsWorld(
          { x: 200, y: 150 },
          { x: 205, y: 150 },
          { x: 210, y: 150 },
          spVp1,
        ),
      ).toBeNull();

      // 6. Session ledger records under active sceneKey
      const store = viewer.getMeasurementStore();
      const key = viewer.getActiveSceneKey();
      store.addItem(key, len);
      store.addItem(key, ring!);
      const evaluated = store.evaluateSession(key, viewer.getActiveSceneUnitMeta());
      expect(evaluated).toHaveLength(2);
      expect(evaluated[0]!.primaryValue).toBeCloseTo(5000, 6);
      expect(evaluated[1]!.primaryValue).toBeCloseTo(23_000_000, 3);
    } finally {
      viewer.dispose();
    }
  });

  it('keeps INSUNITS TS table in parity with WASM, scopes sourceUnitOverride per drawing, formats 3-pt 180deg straight angle, and disposes sessions/docs cleanly', () => {
    // 1. 100% parity between pure-TS resolveInsunitsToMm and WASM xcadInsunitsToMm across 0..=24
    for (let code = 0; code <= 24; code += 1) {
      for (const meas of [0, 1]) {
        expect(resolveInsunitsToMm(code, meas, null)).toBeCloseTo(
          xcadInsunitsToMm(code, meas, null),
          12,
        );
      }
    }

    // 2. Per-drawing sourceUnitOverride isolation (including colons inside docIds like urn:a vs urn:b)
    const store = new MeasurementSessionStore();
    const sA = 'urn:a:model';
    const sB = 'urn:b:model';
    const lenA = store.addItem(sA, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 2.0,
      rawDx: 2.0,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [2, 0],
      p0True: [0, 0],
      p1True: [2, 0],
    });
    const lenB = store.addItem(sB, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 50.0,
      rawDx: 50.0,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [50, 0],
      p0True: [0, 0],
      p1True: [50, 0],
    });
    store.setSourceUnitOverrideForDoc('urn:a', 6); // 6 = meters ONLY on urn:a
    const metaMm = { insUnits: 4, measurement: 1 };
    expect(store.evaluateItem(lenA, metaMm).primaryValue).toBeCloseTo(2000, 6);
    expect(store.evaluateItem(lenB, metaMm).primaryValue).toBeCloseTo(50, 6);

    // 3. 3-point straight 180deg angle must format as 180.00° (NOT 0.00° Parallel)
    const straight3pt = store.addItem(sB, {
      kind: 'angle',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      angleDeg: 180,
      supplementaryDeg: 0,
      isParallel: true,
      vertexRte: [0, 0],
      vertexTrue: [0, 0],
      ray1AngleRad: 0,
      ray2AngleRad: Math.PI,
      ray1RteAngleRad: 0,
      ray2RteAngleRad: Math.PI,
      pointsRte: [
        [0, 0],
        [10, 0],
        [-10, 0],
      ],
    });
    expect(store.evaluateItem(straight3pt, metaMm).primaryFormatted).toBe('180.00°');

    // 4. disposeSession & disposeDocument release records, calibrations, and per-doc overrides without touching sibling urn:b
    store.setCalibrationFactor(sA, 'model', 3.0);
    store.disposeDocument('urn:a');
    expect(store.getItems(sA)).toHaveLength(0);
    expect(store.getCalibration(sA, 'model').factor).toBe(1.0);
    expect(store.getSourceUnitOverrideForDoc('urn:a')).toBeNull();
    expect(store.getItems(sB)).toHaveLength(2);
    store.setCalibrationFactor(sB, 'model', 2.5);
    store.disposeSession(sB);
    expect(store.getItems(sB)).toHaveLength(0);
    expect(store.getCalibration(sB, 'model').factor).toBe(1.0);
  });

  it('solves Float64 3-point directed arcs (minor < 180°, major > 180°, CW/CCW, geodetic coords, collinear fallback) and rescales all canvas measurements on calibration change', () => {
    // 1. Minor CCW arc: center (0,0), R=100, P_start=(100,0), P_end=(0,100), P_on=(100*cos45, 100*sin45) -> 90°
    const minorCcw = solveThreePointDirectedArc(
      [100, 0],
      [0, 100],
      [100 * Math.SQRT1_2, 100 * Math.SQRT1_2],
    );
    expect(minorCcw.isCollinear).toBe(false);
    expect(minorCcw.center[0]).toBeCloseTo(0, 9);
    expect(minorCcw.center[1]).toBeCloseTo(0, 9);
    expect(minorCcw.radius).toBeCloseTo(100, 9);
    expect(minorCcw.totalAngleDeg).toBeCloseTo(90, 9);
    expect(minorCcw.sweepAngleRad).toBeCloseTo(Math.PI / 2, 9);
    expect(minorCcw.arcLength).toBeCloseTo(50 * Math.PI, 9);
    expect(minorCcw.chordLength).toBeCloseTo(100 * Math.SQRT2, 9);

    // 2. Major CW arc through same P_start=(100,0) -> P_end=(0,100) with P_on=(-100,0) -> 270° CW
    const majorCw = solveThreePointDirectedArc([100, 0], [0, 100], [-100, 0]);
    expect(majorCw.isCollinear).toBe(false);
    expect(majorCw.radius).toBeCloseTo(100, 9);
    expect(majorCw.totalAngleDeg).toBeCloseTo(270, 9);
    expect(majorCw.sweepAngleRad).toBeCloseTo(-1.5 * Math.PI, 9);
    expect(majorCw.arcLength).toBeCloseTo(150 * Math.PI, 9);
    expect(majorCw.chordLength).toBeCloseTo(100 * Math.SQRT2, 9);

    // 3. Major CCW arc: P_start=(0,100), P_end=(100,0), P_on=(-100,0) -> 270° CCW
    const majorCcw = solveThreePointDirectedArc([0, 100], [100, 0], [-100, 0]);
    expect(majorCcw.totalAngleDeg).toBeCloseTo(270, 9);
    expect(majorCcw.sweepAngleRad).toBeCloseTo(1.5 * Math.PI, 9);

    // 4. Geodetic large coordinates (10^7) retain Float64 sub-micrometer precision
    const gx = 5_000_000;
    const gy = 34_000_000;
    const geoArc = solveThreePointDirectedArc(
      [gx + 50, gy],
      [gx, gy + 50],
      [gx - 50, gy],
    );
    expect(geoArc.isCollinear).toBe(false);
    expect(geoArc.radius).toBeCloseTo(50, 6);
    expect(geoArc.totalAngleDeg).toBeCloseTo(270, 6);

    // 5. Collinear points degrade gracefully to chord segment without throwing
    const col = solveThreePointDirectedArc([0, 0], [100, 0], [50, 0]);
    expect(col.isCollinear).toBe(true);
    expect(col.radius).toBe(0);
    expect(col.totalAngleDeg).toBe(0);
    expect(col.chordLength).toBeCloseTo(100, 9);
    expect(col.arcLength).toBeCloseTo(100, 9);
    expect(col.sweepAngleRad).toBe(0);

    // 6. evaluateThreePointArcDraft scales radius/arcLength/chordLength by calibrationFactor and unit
    const draft = evaluateThreePointArcDraft([100, 0], [0, 100], [-100, 0], MODEL_SPACE, {
      displayUnit: 'm',
      precision: 3,
      calibrationFactor: 10,
      meta: { insUnits: 4, measurement: 1 },
    });
    expect(draft.isCollinear).toBe(false);
    expect(draft.radius).toBeCloseTo(1.0, 9); // 100mm * 10 / 1000 = 1.0 m
    expect(draft.totalAngleDeg).toBeCloseTo(270, 9);
    expect(draft.arcLength).toBeCloseTo(1.5 * Math.PI, 9);
    expect(draft.chordLength).toBeCloseTo(Math.SQRT2, 9);
    expect(draft.centerRte[0]).toBeCloseTo(0, 9);
    expect(draft.centerRte[1]).toBeCloseTo(0, 9);

    // 7. Changing calibration factor immediately re-evaluates length (p), area (p^2), and arc (p)
    const store = new MeasurementSessionStore();
    const sKey = 'doc-scale:model';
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
      mode: 'polygon',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArea: 500,
      rawPerimeter: 90,
      isSelfIntersecting: false,
      pointsRte: [
        [0, 0],
        [25, 0],
        [25, 20],
        [0, 20],
      ],
      ringLoopsRte: [],
      centroidRte: [12.5, 10],
      bboxRte: [0, 0, 25, 20],
    });
    store.addItem(sKey, {
      kind: 'arc',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 150 * Math.PI,
      rawRadius: 100,
      rawChordLength: 100 * Math.SQRT2,
      centralAngleDeg: 270,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: -1.5 * Math.PI,
      pointsRte: [
        [100, 0],
        [0, 100],
        [-100, 0],
      ],
    });

    store.setCalibrationFactor(sKey, 'model', 3, '1:3');
    const scaled = store.evaluateAll(sKey, meta);
    expect(scaled).toHaveLength(3);
    expect(scaled[0]!.values.length).toBeCloseTo(300, 9);
    expect(scaled[1]!.values.area).toBeCloseTo(500 * 9, 9);
    expect(scaled[1]!.values.perimeter).toBeCloseTo(90 * 3, 9);
    expect(scaled[2]!.values.arcLength).toBeCloseTo(450 * Math.PI, 9);
    expect(scaled[2]!.values.radius).toBeCloseTo(300, 9);
    expect(scaled[2]!.values.chordLength).toBeCloseTo(300 * Math.SQRT2, 9);
    expect(scaled[2]!.values.centralAngleDeg).toBeCloseTo(270, 9);

    // 8. P1-g: Local-offset angle calculation is strictly translation-invariant at geodetic ~1e8
    const h = 2 ** -26;
    const baseArc = solveThreePointDirectedArc([0, 0], [1000 * h, 0], [500 * h, 400 * h]);
    const shiftedArc = solveThreePointDirectedArc(
      [1e8, 1e8],
      [1e8 + 1000 * h, 1e8],
      [1e8 + 500 * h, 1e8 + 400 * h],
    );
    expect(baseArc.isCollinear).toBe(false);
    expect(shiftedArc.isCollinear).toBe(false);
    expect(shiftedArc.totalAngleDeg).toBeCloseTo(baseArc.totalAngleDeg, 9);
    expect(shiftedArc.radius).toBeCloseTo(baseArc.radius, 9);
    expect(shiftedArc.arcLength).toBeCloseTo(baseArc.arcLength, 9);
    expect(shiftedArc.startAngleRad).toBeCloseTo(baseArc.startAngleRad, 9);
    expect(shiftedArc.sweepAngleRad).toBeCloseTo(baseArc.sweepAngleRad, 9);
  });

  it('formats calibration scale badges and evaluated space·scale badges cleanly across model, paper, and viewports', () => {
    expect(formatCalibrationScaleBadge(1)).toBe('1:1');
    expect(formatCalibrationScaleBadge(Number.NaN)).toBe('1:1');
    expect(formatCalibrationScaleBadge(100, '1:100')).toBe('1:100');
    expect(formatCalibrationScaleBadge(150)).toBe('1:150');
    expect(formatCalibrationScaleBadge(150, '1:100')).toBe('1:150');
    expect(formatCalibrationScaleBadge(0.5)).toBe('2:1');
    expect(formatCalibrationScaleBadge(0.5, '2:1')).toBe('2:1');
    expect(formatCalibrationScaleBadge(1.25)).toBe('×1.25');
    expect(formatCalibrationScaleBadge(0.003)).toBe('×0.003');
    expect(formatCalibrationScaleBadge(0.00123)).toBe('×0.0012');

    expect(formatEvaluatedSpaceScaleBadge(MODEL_SPACE, 1, '1:1')).toBe('模型空间 · 1:1');
    expect(formatEvaluatedSpaceScaleBadge(MODEL_SPACE, 150, null)).toBe('模型空间 · 1:150');
    expect(formatEvaluatedSpaceScaleBadge(PAPER_SPACE, 1)).toBe('图纸空间 · 1:1');
    expect(formatEvaluatedSpaceScaleBadge(PAPER_SPACE, 50, '1:50')).toBe('图纸空间 · 1:50');

    const vp1: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 1,
      viewportId: 1,
      viewportScale: 0.01,
      linearScale: 100,
      isTilted3dProjection: false,
    };
    const vpEnlarged: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 3,
      viewportId: 3,
      viewportScale: 2,
      linearScale: 0.5,
      isTilted3dProjection: false,
    };
    expect(formatEvaluatedSpaceScaleBadge(vp1, 1)).toBe('视口 #1 · 1:100');
    expect(formatEvaluatedSpaceScaleBadge(vp1, 1.5)).toBe('视口 #1 · 1:150');
    expect(formatEvaluatedSpaceScaleBadge(vp1, 1.2345)).toBe('视口 #1 · ×123.45');
    expect(formatEvaluatedSpaceScaleBadge(vpEnlarged, 1)).toBe('视口 #3 · 2:1');
  });

  it('evaluates all 6 measurement kinds in 图三 plain Chinese + units format with primaryLines, secondaryLines, and spaceScaleBadge', () => {
    const store = new MeasurementSessionStore();
    const sKey = 'doc-fmt:model';
    const meta = { insUnits: 4, measurement: 1 };

    const lenRec = store.addItem(sKey, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 12598.91,
      rawDx: 9650,
      rawDy: 8100,
      angleDeg: 40.01,
      p0Rte: [0, 0],
      p1Rte: [9650, 8100],
      p0True: [0, 0],
      p1True: [9650, 8100],
    });
    const evLen = store.evaluateItem(lenRec, meta);
    expect(evLen.primaryFormatted).toBe('12598.91 mm');
    expect(evLen.primaryLines).toEqual(['12598.91 mm']);
    expect(evLen.secondaryFormatted).toBe('ΔX 9650.00 mm · ΔY 8100.00 mm · 角度 40.01°');
    expect(evLen.secondaryLines).toEqual(['ΔX 9650.00 mm', 'ΔY 8100.00 mm', '角度 40.01°']);
    expect(evLen.spaceScaleBadge).toBe('模型空间 · 1:1');

    const poly0 = store.addItem(sKey, {
      kind: 'polyline',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawTotalLength: 0,
      rawSegmentLengths: [],
      pointsRte: [],
      pointsTrue: [],
    });
    const evPoly0 = store.evaluateItem(poly0, meta);
    expect(evPoly0.primaryFormatted).toBe('0.00 mm');
    expect(evPoly0.primaryLines).toEqual(['0.00 mm']);
    expect(evPoly0.secondaryFormatted).toBe('共 0 段');
    expect(evPoly0.secondaryLines).toEqual(['共 0 段']);

    const poly2 = store.addItem(sKey, {
      kind: 'polyline',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawTotalLength: 180,
      rawSegmentLengths: [60, 120],
      pointsRte: [[0, 0], [60, 0], [60, 120]],
      pointsTrue: [[0, 0], [60, 0], [60, 120]],
    });
    const evPoly2 = store.evaluateItem(poly2, meta);
    expect(evPoly2.primaryFormatted).toBe('180.00 mm');
    expect(evPoly2.primaryLines).toEqual(['180.00 mm']);
    expect(evPoly2.secondaryFormatted).toBe('共 2 段 · 60.00 + 120.00 mm');
    expect(evPoly2.secondaryLines).toEqual(['共 2 段', '60.00 + 120.00 mm']);

    const poly7 = store.addItem(sKey, {
      kind: 'polyline',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawTotalLength: 70,
      rawSegmentLengths: [10, 10, 10, 10, 10, 10, 10],
      pointsRte: [],
      pointsTrue: [],
    });
    const evPoly7 = store.evaluateItem(poly7, meta);
    expect(evPoly7.secondaryFormatted).toBe('共 7 段 · 10.00 + 10.00 + 10.00 + 10.00 + ... mm');
    expect(evPoly7.secondaryLines).toEqual(['共 7 段', '10.00 + 10.00 + 10.00 + 10.00 + ... mm']);

    const areaRec = store.addItem(sKey, {
      kind: 'area',
      mode: 'polygon',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArea: 22445830.22,
      rawPerimeter: 23544.46,
      isSelfIntersecting: false,
      pointsRte: [],
      ringLoopsRte: [],
      centroidRte: [0, 0],
      bboxRte: [0, 0, 10, 10],
    });
    const evArea = store.evaluateItem(areaRec, meta);
    expect(evArea.primaryFormatted).toBe('22445830.22 mm²');
    expect(evArea.primaryLines).toEqual(['22445830.22 mm²']);
    expect(evArea.secondaryFormatted).toBe('周长 23544.46 mm');
    expect(evArea.secondaryLines).toEqual(['周长 23544.46 mm']);

    const coordRec = store.addItem(sKey, {
      kind: 'coordinate',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawX: -58051.09,
      rawY: -1238900.53,
      wcs3d: [-58051.09, -1238900.53, 0],
      pointRte: [-58051.09, -1238900.53],
    });
    const evCoord = store.evaluateItem(coordRec, meta);
    expect(evCoord.primaryFormatted).toBe('X -58051.09 mm · Y -1238900.53 mm');
    expect(evCoord.primaryLines).toEqual(['X -58051.09 mm', 'Y -1238900.53 mm']);
    expect(evCoord.secondaryFormatted).toBe('');
    expect(evCoord.secondaryLines).toEqual([]);

    const arcRec = store.addItem(sKey, {
      kind: 'arc',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 6389.03,
      rawRadius: 3871.3,
      rawChordLength: 5688.25,
      centralAngleDeg: 94.56,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: 1.65,
      pointsRte: [],
    });
    const evArc = store.evaluateItem(arcRec, meta);
    expect(evArc.primaryFormatted).toBe('6389.03 mm');
    expect(evArc.primaryLines).toEqual(['6389.03 mm']);
    expect(evArc.secondaryFormatted).toBe('半径 3871.30 mm · 弦长 5688.25 mm · 角度 94.56°');
    expect(evArc.secondaryLines).toEqual(['半径 3871.30 mm', '弦长 5688.25 mm', '角度 94.56°']);

    const arcCollinear = store.addItem(sKey, {
      kind: 'arc',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 100,
      rawRadius: 0,
      rawChordLength: 100,
      centralAngleDeg: 0,
      centerRte: [50, 0],
      startAngleRad: 0,
      sweepAngleRad: 0,
      pointsRte: [],
    });
    const evArcCol = store.evaluateItem(arcCollinear, meta);
    expect(evArcCol.secondaryFormatted).toBe('弦长 100.00 mm · 角度 0.00°');
    expect(evArcCol.secondaryLines).toEqual(['弦长 100.00 mm', '角度 0.00°']);

    const angRec = store.addItem(sKey, {
      kind: 'angle',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      angleDeg: 20.43,
      supplementaryDeg: 159.57,
      isParallel: false,
      vertexRte: [0, 0],
      vertexTrue: [0, 0],
      ray1AngleRad: 0,
      ray2AngleRad: 0.35,
      pointsRte: [],
    });
    const evAng = store.evaluateItem(angRec, meta);
    expect(evAng.primaryFormatted).toBe('20.43°');
    expect(evAng.primaryLines).toEqual(['20.43°']);
    expect(evAng.secondaryFormatted).toBe('补角 159.57°');
    expect(evAng.secondaryLines).toEqual(['补角 159.57°']);

    const angPar = store.addItem(sKey, {
      kind: 'angle',
      mode: 'two-line',
      space: MODEL_SPACE,
      spaceKey: 'model',
      angleDeg: 0,
      supplementaryDeg: 180,
      isParallel: true,
      vertexRte: [0, 0],
      vertexTrue: [0, 0],
      ray1AngleRad: 0,
      ray2AngleRad: 0,
      pointsRte: [],
    });
    const evAngPar = store.evaluateItem(angPar, meta);
    expect(evAngPar.primaryFormatted).toBe('0.00°（平行）');
    expect(evAngPar.primaryLines).toEqual(['0.00°（平行）']);
    expect(evAngPar.secondaryFormatted).toBe('补角 180.00°');
    expect(evAngPar.secondaryLines).toEqual(['补角 180.00°']);
  });

  it('formats full copy text via formatMeasurementCopyText with optional M# prefix and parenthesized secondary details', () => {
    const store = new MeasurementSessionStore();
    const sKey = 'doc-copy:model';
    const meta = { insUnits: 4, measurement: 1 };

    const arcRec = store.addItem(sKey, {
      kind: 'arc',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 6389.03,
      rawRadius: 3871.3,
      rawChordLength: 5688.25,
      centralAngleDeg: 94.56,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: 1.65,
      pointsRte: [],
    });
    const coordRec = store.addItem(sKey, {
      kind: 'coordinate',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawX: -58051.09,
      rawY: -1238900.53,
      wcs3d: [-58051.09, -1238900.53, 0],
      pointRte: [-58051.09, -1238900.53],
    });
    const polyRec = store.addItem(sKey, {
      kind: 'polyline',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawTotalLength: 180,
      rawSegmentLengths: [60, 120],
      pointsRte: [],
      pointsTrue: [],
    });

    const evArc = store.evaluateItem(arcRec, meta);
    const evCoord = store.evaluateItem(coordRec, meta);
    const evPoly = store.evaluateItem(polyRec, meta);

    expect(formatMeasurementCopyText(evArc, 4)).toBe(
      'M4 弧长 6389.03 mm（半径 3871.30 mm · 弦长 5688.25 mm · 角度 94.56°）',
    );
    expect(formatMeasurementCopyText(evArc)).toBe(
      '弧长 6389.03 mm（半径 3871.30 mm · 弦长 5688.25 mm · 角度 94.56°）',
    );
    expect(formatMeasurementCopyText(evCoord, 3)).toBe('M3 坐标 X -58051.09 mm · Y -1238900.53 mm');
    expect(formatMeasurementCopyText(evCoord, 0)).toBe('坐标 X -58051.09 mm · Y -1238900.53 mm');
    expect(formatMeasurementCopyText(evPoly, 2)).toBe(
      'M2 连续 180.00 mm（共 2 段 · 60.00 + 120.00 mm）',
    );
  });

  it('enforces same-space scale recalculation with zero-drift reset, multi-viewport isolation, and cross-layout/cross-document isolation', () => {
    const store = new MeasurementSessionStore();
    const meta = { insUnits: 4, measurement: 1 };

    // 1. Same-space scale recalculation (k = 150) & zero-drift reset back to 1:1
    const sModelA = 'doc-A:Model';
    const lenA = store.addItem(sModelA, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 100.25,
      rawDx: 60.15,
      rawDy: 80.2,
      angleDeg: 53.13,
      p0Rte: [0, 0],
      p1Rte: [60.15, 80.2],
      p0True: [0, 0],
      p1True: [60.15, 80.2],
    });
    const arcA = store.addItem(sModelA, {
      kind: 'arc',
      mode: 'analytic',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArcLength: 50,
      rawRadius: 20,
      rawChordLength: 35,
      centralAngleDeg: 143.24,
      centerRte: [0, 0],
      startAngleRad: 0,
      sweepAngleRad: 2.5,
      pointsRte: [],
    });
    const coordA = store.addItem(sModelA, {
      kind: 'coordinate',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawX: -12.5,
      rawY: 40.75,
      wcs3d: [-12.5, 40.75, 0],
      pointRte: [-12.5, 40.75],
    });
    const areaA = store.addItem(sModelA, {
      kind: 'area',
      mode: 'polygon',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawArea: 120,
      rawPerimeter: 44,
      isSelfIntersecting: false,
      pointsRte: [],
      ringLoopsRte: [],
      centroidRte: [0, 0],
      bboxRte: [0, 0, 12, 10],
    });
    const angleA = store.addItem(sModelA, {
      kind: 'angle',
      mode: 'three-point',
      space: MODEL_SPACE,
      spaceKey: 'model',
      angleDeg: 37.5,
      supplementaryDeg: 142.5,
      isParallel: false,
      vertexRte: [0, 0],
      vertexTrue: [0, 0],
      ray1AngleRad: 0,
      ray2AngleRad: 0.6545,
      pointsRte: [],
    });

    const beforeScale = store.evaluateSession(sModelA, meta);
    store.setCalibrationFactor(sModelA, 'model', 150);
    const scaled = store.evaluateSession(sModelA, meta);

    expect(scaled[0]!.values.length).toBeCloseTo(100.25 * 150, 9);
    expect(scaled[0]!.spaceScaleBadge).toBe('模型空间 · 1:150');
    expect(scaled[1]!.values.arcLength).toBeCloseTo(50 * 150, 9);
    expect(scaled[1]!.values.radius).toBeCloseTo(20 * 150, 9);
    expect(scaled[1]!.spaceScaleBadge).toBe('模型空间 · 1:150');
    expect(scaled[2]!.values.x).toBeCloseTo(-12.5 * 150, 9);
    expect(scaled[2]!.values.y).toBeCloseTo(40.75 * 150, 9);
    expect(scaled[2]!.spaceScaleBadge).toBe('模型空间 · 1:150');
    expect(scaled[3]!.values.area).toBeCloseTo(120 * 150 * 150, 6);
    expect(scaled[3]!.values.perimeter).toBeCloseTo(44 * 150, 9);
    expect(scaled[3]!.spaceScaleBadge).toBe('模型空间 · 1:150');
    // Angle stays strictly invariant under scale changes
    expect(scaled[4]!.values.angleDeg).toBe(37.5);
    expect(scaled[4]!.values.supplementaryDeg).toBe(142.5);
    expect(scaled[4]!.primaryFormatted).toBe('37.50°');
    expect(scaled[4]!.spaceScaleBadge).toBe('模型空间 · 1:150');

    // Reset back to 1:1 -> zero rounding drift vs initial snapshot
    store.resetCalibration(sModelA, 'model');
    const afterReset = store.evaluateSession(sModelA, meta);
    expect(afterReset.map((e) => e.primaryValue)).toEqual(beforeScale.map((e) => e.primaryValue));
    expect(afterReset.map((e) => e.primaryFormatted)).toEqual(beforeScale.map((e) => e.primaryFormatted));
    expect(afterReset.map((e) => e.spaceScaleBadge)).toEqual(beforeScale.map((e) => e.spaceScaleBadge));
    expect(lenA.rawLength).toBe(100.25);
    expect(arcA.rawArcLength).toBe(50);
    expect(coordA.rawX).toBe(-12.5);
    expect(areaA.rawArea).toBe(120);
    expect(angleA.angleDeg).toBe(37.5);

    // 2. Multi-viewport isolation within one layout: paper + vp:1 + vp:2
    const sLayout1 = 'doc-A:Layout1';
    const vp1: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 1,
      viewportId: 1,
      viewportScale: 0.01,
      linearScale: 100,
      isTilted3dProjection: false,
    };
    const vp2: MeasureSpaceDescriptor = {
      kind: 'viewport',
      spaceCode: 2,
      viewportId: 2,
      viewportScale: 0.02,
      linearScale: 50,
      isTilted3dProjection: false,
    };
    const recPaper = store.addItem(sLayout1, {
      kind: 'length',
      space: PAPER_SPACE,
      spaceKey: 'paper',
      rawLength: 210,
      rawDx: 210,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [210, 0],
      p0True: [0, 0],
      p1True: [210, 0],
    });
    const recVp1 = store.addItem(sLayout1, {
      kind: 'length',
      space: vp1,
      spaceKey: 'vp:1',
      rawLength: 3000,
      rawDx: 3000,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [30, 0],
      p0True: [0, 0],
      p1True: [3000, 0],
    });
    const recVp2 = store.addItem(sLayout1, {
      kind: 'length',
      space: vp2,
      spaceKey: 'vp:2',
      rawLength: 2500,
      rawDx: 2500,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [50, 0],
      p0True: [0, 0],
      p1True: [2500, 0],
    });

    // Change ONLY vp:1 calibration (1.5x -> effective 1:150)
    store.setCalibrationFactor(sLayout1, 'vp:1', 1.5);
    const evPaper = store.evaluateItem(recPaper, meta);
    const evVp1 = store.evaluateItem(recVp1, meta);
    const evVp2 = store.evaluateItem(recVp2, meta);

    expect(evVp1.primaryValue).toBeCloseTo(4500, 9);
    expect(evVp1.spaceScaleBadge).toBe('视口 #1 · 1:150');
    expect(evPaper.primaryValue).toBeCloseTo(210, 9);
    expect(evPaper.spaceScaleBadge).toBe('图纸空间 · 1:1');
    expect(evVp2.primaryValue).toBeCloseTo(2500, 9);
    expect(evVp2.spaceScaleBadge).toBe('视口 #2 · 1:50');

    // 3. Cross-layout (Model vs Layout1) & cross-document (doc-A vs doc-B) isolation
    const sModelB = 'doc-B:Model';
    const recDocB = store.addItem(sModelB, {
      kind: 'length',
      space: MODEL_SPACE,
      spaceKey: 'model',
      rawLength: 888,
      rawDx: 888,
      rawDy: 0,
      angleDeg: 0,
      p0Rte: [0, 0],
      p1Rte: [888, 0],
      p0True: [0, 0],
      p1True: [888, 0],
    });

    store.setCalibrationFactor(sModelA, 'model', 200);
    expect(store.evaluateItem(lenA, meta).spaceScaleBadge).toBe('模型空间 · 1:200');
    expect(store.evaluateItem(recPaper, meta).primaryValue).toBeCloseTo(210, 9);
    expect(store.evaluateItem(recPaper, meta).spaceScaleBadge).toBe('图纸空间 · 1:1');
    expect(store.evaluateItem(recVp1, meta).spaceScaleBadge).toBe('视口 #1 · 1:150');
    expect(store.evaluateItem(recDocB, meta).primaryValue).toBeCloseTo(888, 9);
    expect(store.evaluateItem(recDocB, meta).spaceScaleBadge).toBe('模型空间 · 1:1');
  });
});
