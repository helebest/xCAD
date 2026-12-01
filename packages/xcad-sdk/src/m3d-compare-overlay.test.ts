import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  SharedXcfWorkerBridge,
  TRI_FLAG_TRANSLUCENT,
  TRI_FLAG_WIPEOUT_MASK,
  XCF_HEADER_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  ensureCoreInitialized,
  validateAndIndexXcf,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import {
  composeAlignmentWorld,
  computeAlignedRteToClipMatrix3,
  computeInitialSheetAlignment,
  computeUnionExtentsWcs,
  evaluateCompareVramBudget,
  extractHotspotsFromGrid64,
  invertAlignmentTransform,
  invertAlignmentWorld,
  solveSimilarity2PtAlignment,
  transformPointByAlignment,
} from './compare-overlay.js';
import { SharedGpuContext } from './gpu-context.js';
import { XCadWebGL2Renderer } from './renderer.js';
import { GpuResourcePool } from './resource-pool.js';
import {
  DIFF_COMPOSITE_FRAG_SRC,
  FLAT_VERT_SRC,
  HOTSPOT_REDUCE_FRAG_SRC,
  IMAGE_FRAG_SRC,
  OVERLAY_COMPOSITE_FRAG_SRC,
  TRI_FRAG_SRC,
  TRI_VERT_SRC,
} from './shaders.js';
import {
  MAX_GLOBAL_TILE_CONCURRENCY,
  MultiSceneTileScheduler,
  TileStreamer,
} from './tile-streamer.js';
import { SNAP_MASK_ENDPOINT } from './types.js';
import { XCadViewer } from './viewer.js';

describe('M3d Compare & Multi-Overlay Core', () => {
  it('enforces Model-Space explicit $INSUNITS auto-alignment guard and solves geodetic 2-point similarity', async () => {
    await ensureCoreInitialized();

    // Both Model Space (`layoutKind === 0`) with explicit non-zero $INSUNITS (m=6 vs mm=4):
    // B in meters (1000 mm) mapped to A in mm (1 mm) -> scale = u_B / u_A = 1000.
    const autoMetersToMm = computeInitialSheetAlignment(
      { layoutKind: 0, insUnits: 4, measurement: 1 },
      { layoutKind: 0, insUnits: 6, measurement: 1 },
    );
    expect(autoMetersToMm.autoScaled).toBe(true);
    expect(autoMetersToMm.requiresManualRegistration).toBe(false);
    expect(autoMetersToMm.reason).toBe('matched-model-insunits');
    expect(autoMetersToMm.alignment.scale).toBeCloseTo(1000, 9);
    expect(autoMetersToMm.alignment.rotationRad).toBe(0);
    expect(autoMetersToMm.alignment.translationWcs).toEqual([0, 0]);

    // Paper Space sheet on either side MUST NOT auto-scale and MUST flag requiresManualRegistration.
    const paperGuard = computeInitialSheetAlignment(
      { layoutKind: 0, insUnits: 4, measurement: 1 },
      { layoutKind: 1, insUnits: 6, measurement: 1 },
    );
    expect(paperGuard.autoScaled).toBe(false);
    expect(paperGuard.requiresManualRegistration).toBe(true);
    expect(paperGuard.reason).toBe('paper-space');
    expect(paperGuard.alignment).toEqual({ scale: 1, rotationRad: 0, translationWcs: [0, 0] });

    // Unitless ($INSUNITS === 0) on either side MUST NOT auto-scale and MUST flag requiresManualRegistration.
    const unitlessGuard = computeInitialSheetAlignment(
      { layoutKind: 0, insUnits: 0, measurement: 1 },
      { layoutKind: 0, insUnits: 4, measurement: 1 },
    );
    expect(unitlessGuard.autoScaled).toBe(false);
    expect(unitlessGuard.requiresManualRegistration).toBe(true);
    expect(unitlessGuard.reason).toBe('unitless-or-unknown');
    expect(unitlessGuard.alignment).toEqual({ scale: 1, rotationRad: 0, translationWcs: [0, 0] });

    // Geodetic 2-point similarity solve via WASM + CPU f64 RTE matrix with < 1e-6 precision.
    const originA: [number, number] = [39_500_000, 4_200_000];
    const originB: [number, number] = [-12_400_000, 8_750_000];
    const b1: [number, number] = [originB[0] + 10, originB[1] + 20];
    const b2: [number, number] = [originB[0] + 110, originB[1] + 20];
    // Rotate +90 deg, scale 2.0, local offset (+35, -15) relative to originA.
    const a1: [number, number] = [originA[0] + 35 - 40, originA[1] - 15 + 20];
    const a2: [number, number] = [originA[0] + 35 - 40, originA[1] - 15 + 220];

    const solved = solveSimilarity2PtAlignment(a1, a2, b1, b2);
    expect(solved).not.toBeNull();
    expect(solved!.scale).toBeCloseTo(2.0, 9);
    expect(solved!.rotationRad).toBeCloseTo(Math.PI / 2, 9);

    // Degenerate pair returns null cleanly.
    expect(solveSimilarity2PtAlignment(a1, [a1[0] + 1e-10, a1[1]], b1, b2)).toBeNull();

    // Forward & inverse WCS mapping round-trip + aperture scaling.
    const probeB: [number, number] = [originB[0] + 55, originB[1] - 33];
    const mappedA = transformPointByAlignment(solved!, probeB);
    const inv = invertAlignmentWorld(solved!, mappedA, 12);
    expect(inv).not.toBeNull();
    expect(inv!.worldB[0]).toBeCloseTo(probeB[0], 6);
    expect(inv!.worldB[1]).toBeCloseTo(probeB[1], 6);
    expect(inv!.scaledAperture).toBeCloseTo(6, 9);

    // Aligned RTE-to-clip matrix projects Sheet B local RTE directly to the exact same NDC as Sheet A.
    const cam = new CadCamera();
    cam.setViewport(1000, 800, 1);
    cam.setOrigin(originA);
    cam.centerX = originA[0];
    cam.centerY = originA[1];
    cam.scale = 2.0;
    const matA = cam.getRteToClipMatrix3();
    const matB = computeAlignedRteToClipMatrix3(cam, originA, originB, solved!);

    const bLocalX = probeB[0] - originB[0];
    const bLocalY = probeB[1] - originB[1];
    const clipBx = matB[0]! * bLocalX + matB[3]! * bLocalY + matB[6]!;
    const clipBy = matB[1]! * bLocalX + matB[4]! * bLocalY + matB[7]!;

    const aLocalX = mappedA[0] - originA[0];
    const aLocalY = mappedA[1] - originA[1];
    const clipAx = matA[0]! * aLocalX + matA[3]! * aLocalY + matA[6]!;
    const clipAy = matA[1]! * aLocalX + matA[4]! * aLocalY + matA[7]!;

    expect(Math.abs(clipBx - clipAx)).toBeLessThan(1e-5);
    expect(Math.abs(clipBy - clipAy)).toBeLessThan(1e-5);
  });

  it('computes union extents with zero-span guard, clusters 64x64 hotspots, and enforces 4K VRAM guard', () => {
    // Zero-span guard: degenerate point extents must expand to >= 1.0 span.
    const zeroUnion = computeUnionExtentsWcs([10, 20, 10, 20], [10, 20, 10, 20], {
      scale: 1,
      rotationRad: 0,
      translationWcs: [0, 0],
    });
    expect(zeroUnion[2] - zeroUnion[0]).toBeGreaterThanOrEqual(1.0);
    expect(zeroUnion[3] - zeroUnion[1]).toBeGreaterThanOrEqual(1.0);

    // Rotated + translated Sheet B corners expand union extents accurately.
    const union = computeUnionExtentsWcs([0, 0, 100, 100], [0, 0, 50, 20], {
      scale: 2,
      rotationRad: Math.PI / 2,
      translationWcs: [150, 0],
    });
    // B corners rotated 90 deg & scaled 2x + [150,0]: [150,0], [150,100], [110,100], [110,0]
    expect(union[0]).toBeCloseTo(0, 6);
    expect(union[1]).toBeCloseTo(0, 6);
    expect(union[2]).toBeCloseTo(150, 6);
    expect(union[3]).toBeCloseTo(100, 6);

    // 64x64 connected-component hotspot extraction: 1 Added cluster (top-left), 1 Removed cluster (bottom-right), 1 Mixed cluster.
    const grid = new Uint8Array(64 * 64 * 4);
    const setCell = (x: number, y: number, r: number, g: number) => {
      const o = (y * 64 + x) * 4;
      grid[o] = r;
      grid[o + 1] = g;
      grid[o + 2] = 0;
      grid[o + 3] = Math.max(r, g);
    };
    // Top-left Added cluster (y=60..61, x=2..3)
    setCell(2, 60, 255, 0);
    setCell(3, 61, 255, 0);
    // Middle Mixed cluster (y=30, x=20..21)
    setCell(20, 30, 255, 0);
    setCell(21, 30, 0, 255);
    // Bottom-right Removed cluster (y=4, x=55)
    setCell(55, 4, 0, 255);

    const hotspots = extractHotspotsFromGrid64(grid, [0, 0, 640, 640]);
    expect(hotspots).toHaveLength(3);
    expect(hotspots[0]!.kind).toBe('added');
    expect(hotspots[0]!.cellCount).toBe(2);
    expect(hotspots[0]!.bboxWcs).toEqual([20, 600, 40, 620]);
    expect(hotspots[1]!.kind).toBe('mixed');
    expect(hotspots[1]!.cellCount).toBe(2);
    expect(hotspots[2]!.kind).toBe('removed');
    expect(hotspots[2]!.cellCount).toBe(1);
    expect(hotspots[2]!.bboxWcs).toEqual([550, 40, 560, 50]);

    // 4K VRAM guard: triggers 1.0x DPR fallback near 512 MiB, then blocks extra sheet over 512 MiB.
    const budget = 512 * 1024 * 1024;
    const ok = evaluateCompareVramBudget({
      cssWidth: 1920,
      cssHeight: 1080,
      dpr: 2,
      mainFboBytes: 80 * 1024 * 1024,
      glyphAtlasBytes: 32 * 1024 * 1024,
      pinnedSceneBytes: 100 * 1024 * 1024,
      includeHotspotFbo: true,
      budgetBytes: budget,
    });
    expect(ok.dprFallbackApplied).toBe(false);
    expect(ok.compareDprScale).toBe(2);
    expect(ok.canAddSheet).toBe(true);

    const dprFallback = evaluateCompareVramBudget({
      cssWidth: 1920,
      cssHeight: 1080,
      dpr: 2,
      mainFboBytes: 120 * 1024 * 1024,
      glyphAtlasBytes: 32 * 1024 * 1024,
      pinnedSceneBytes: 280 * 1024 * 1024,
      includeHotspotFbo: true,
      budgetBytes: budget,
    });
    expect(dprFallback.dprFallbackApplied).toBe(true);
    expect(dprFallback.compareDprScale).toBe(1.0);
    expect(dprFallback.canAddSheet).toBe(true);
    expect(dprFallback.warning).toBeTruthy();

    const overCap = evaluateCompareVramBudget({
      cssWidth: 1920,
      cssHeight: 1080,
      dpr: 2,
      mainFboBytes: 120 * 1024 * 1024,
      glyphAtlasBytes: 32 * 1024 * 1024,
      pinnedSceneBytes: 310 * 1024 * 1024,
      candidateAdditionalSceneBytes: 80 * 1024 * 1024,
      includeHotspotFbo: false,
      budgetBytes: budget,
    });
    expect(overCap.canAddSheet).toBe(false);
    expect(overCap.warning).toContain('512 MiB');
  });

  it('enforces dual-channel coverage diff shaders, gl.MAX->FUNC_ADD restore, rotated rect stencil, 4-sheet overlay, hotspot PBO, and zero GPU leaks', async () => {
    // 1. Shader source invariants: WIPEOUT early-return MUST precede u_forceOpaque and discard;
    // DPR neighborhood clamp(int(ceil(u_dpr)), 1, 3) and 8x8 max-reduction present.
    expect(FLAT_VERT_SRC).toContain('flat out int v_isWipeout');
    expect(TRI_VERT_SRC).toContain('flat out int v_isWipeout');
    const wipeoutIdx = TRI_FRAG_SRC.indexOf('v_isWipeout');
    const forceOpaqueIdx = TRI_FRAG_SRC.indexOf('if (u_forceOpaque != 0)');
    const discardIdx = TRI_FRAG_SRC.indexOf('discard;');
    expect(wipeoutIdx).toBeGreaterThan(-1);
    expect(wipeoutIdx).toBeLessThan(forceOpaqueIdx);
    expect(wipeoutIdx).toBeLessThan(discardIdx);
    expect(IMAGE_FRAG_SRC).toContain('u_colorOverride');
    expect(DIFF_COMPOSITE_FRAG_SRC).toContain('clamp(int(ceil(u_dpr)), 1, 3)');
    expect(DIFF_COMPOSITE_FRAG_SRC).toContain('u_curtainX');
    expect(HOTSPOT_REDUCE_FRAG_SRC).toContain('8');
    expect(OVERLAY_COMPOSITE_FRAG_SRC).toContain('u_opacityScale');

    // 2. Full mock WebGL2 context verifying lazy allocation, gl.MAX->FUNC_ADD, stencil 0x01, PBO+fenceSync, and disposal.
    const liveSets = {
      programs: new Set<object>(),
      vaos: new Set<object>(),
      buffers: new Set<object>(),
      fbos: new Set<object>(),
      renderbuffers: new Set<object>(),
      textures: new Set<object>(),
      syncs: new Set<object>(),
    };
    const liveCounts = () => ({
      programs: liveSets.programs.size,
      vaos: liveSets.vaos.size,
      buffers: liveSets.buffers.size,
      fbos: liveSets.fbos.size,
      renderbuffers: liveSets.renderbuffers.size,
      textures: liveSets.textures.size,
      syncs: liveSets.syncs.size,
    });
    const blendEquations: number[] = [];
    const uniformHistory: Array<{ name: string; value: unknown }> = [];
    const stencilOps: string[] = [];
    const sharedBytesLog: Array<{ key: string; bytes: number }> = [];
    let pboReadPixelsCalls = 0;

    const gl = {
      VERTEX_SHADER: 0x8b31,
      FRAGMENT_SHADER: 0x8b30,
      COMPILE_STATUS: 0x8b81,
      LINK_STATUS: 0x8b82,
      INVALID_INDEX: 0xffffffff,
      MAX_SAMPLES: 0x8d57,
      MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
      ARRAY_BUFFER: 0x8892,
      UNIFORM_BUFFER: 0x8a11,
      PIXEL_PACK_BUFFER: 0x88eb,
      STATIC_DRAW: 0x88e4,
      DYNAMIC_DRAW: 0x88e8,
      STREAM_READ: 0x88e1,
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
      TEXTURE1: 0x84c1,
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
      FUNC_ADD: 0x8006,
      MAX: 0x8008,
      SYNC_GPU_COMMANDS_COMPLETE: 0x9117,
      ALREADY_SIGNALED: 0x911a,
      CONDITION_SATISFIED: 0x911c,
      POINTS: 0x0000,
      LINES: 0x0001,
      TRIANGLES: 0x0004,
      TRIANGLE_FAN: 0x0006,
      COLOR_BUFFER_BIT: 0x4000,
      DEPTH_BUFFER_BIT: 0x0100,
      STENCIL_BUFFER_BIT: 0x0400,

      getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 256 : 0),
      createShader: () => ({}),
      shaderSource: () => {},
      compileShader: () => {},
      getShaderParameter: () => true,
      getShaderInfoLog: () => '',
      deleteShader: () => {},
      createProgram: () => {
        const o = {};
        liveSets.programs.add(o);
        return o;
      },
      attachShader: () => {},
      linkProgram: () => {},
      getProgramParameter: () => true,
      getProgramInfoLog: () => '',
      deleteProgram: (o: object | null) => {
        if (o) liveSets.programs.delete(o);
      },
      getUniformBlockIndex: () => 0,
      uniformBlockBinding: () => {},
      getUniformLocation: (_prog: unknown, name: string) => ({ name }),
      createBuffer: () => {
        const o = {};
        liveSets.buffers.add(o);
        return o;
      },
      deleteBuffer: (o: object | null) => {
        if (o) liveSets.buffers.delete(o);
      },
      bindBuffer: () => {},
      bindBufferBase: () => {},
      bufferData: () => {},
      bufferSubData: () => {},
      getBufferSubData: (_target: number, _offset: number, dst: Uint8Array) => {
        // Populate 1 added diff cell at (10, 10) in the 64x64 grid.
        const idx = (10 * 64 + 10) * 4;
        dst[idx] = 255;
        dst[idx + 3] = 255;
      },
      createVertexArray: () => {
        const o = {};
        liveSets.vaos.add(o);
        return o;
      },
      deleteVertexArray: (o: object | null) => {
        if (o) liveSets.vaos.delete(o);
      },
      bindVertexArray: () => {},
      enableVertexAttribArray: () => {},
      vertexAttribPointer: () => {},
      vertexAttribIPointer: () => {},
      vertexAttribDivisor: () => {},
      createFramebuffer: () => {
        const o = {};
        liveSets.fbos.add(o);
        return o;
      },
      deleteFramebuffer: (o: object | null) => {
        if (o) liveSets.fbos.delete(o);
      },
      bindFramebuffer: () => {},
      framebufferRenderbuffer: () => {},
      framebufferTexture2D: () => {},
      createRenderbuffer: () => {
        const o = {};
        liveSets.renderbuffers.add(o);
        return o;
      },
      deleteRenderbuffer: (o: object | null) => {
        if (o) liveSets.renderbuffers.delete(o);
      },
      bindRenderbuffer: () => {},
      renderbufferStorageMultisample: () => {},
      renderbufferStorage: () => {},
      createTexture: () => {
        const o = {};
        liveSets.textures.add(o);
        return o;
      },
      deleteTexture: (o: object | null) => {
        if (o) liveSets.textures.delete(o);
      },
      activeTexture: () => {},
      bindTexture: () => {},
      pixelStorei: () => {},
      texParameteri: () => {},
      texImage2D: () => {},
      texSubImage2D: () => {},
      texImage3D: () => {},
      texSubImage3D: () => {},
      readPixels: (_x: number, _y: number, _w: number, _h: number, _fmt: number, _t: number, out: number | Uint8Array) => {
        if (typeof out === 'number') {
          pboReadPixelsCalls += 1;
        }
      },
      fenceSync: () => {
        const o = {};
        liveSets.syncs.add(o);
        return o;
      },
      clientWaitSync: () => 0x911a,
      deleteSync: (o: object | null) => {
        if (o) liveSets.syncs.delete(o);
      },
      flush: () => {},
      viewport: () => {},
      enable: (cap: number) => {
        if (cap === 0x0b90) stencilOps.push('enable:STENCIL');
      },
      disable: (cap: number) => {
        if (cap === 0x0b90) stencilOps.push('disable:STENCIL');
      },
      colorMask: () => {},
      depthMask: () => {},
      depthFunc: () => {},
      stencilMask: (m: number) => stencilOps.push(`stencilMask:${m}`),
      stencilFunc: () => {},
      stencilOp: () => {},
      clearColor: () => {},
      clearDepth: () => {},
      clearStencil: () => {},
      clear: () => {},
      scissor: () => stencilOps.push('scissor'),
      blendFuncSeparate: () => {},
      blendEquation: (mode: number) => {
        blendEquations.push(mode);
      },
      useProgram: () => {},
      uniformMatrix3fv: () => {},
      uniform1i: (loc: { name?: string } | null, v: number) => {
        if (loc?.name) uniformHistory.push({ name: loc.name, value: v });
      },
      uniform1ui: () => {},
      uniform1f: (loc: { name?: string } | null, v: number) => {
        if (loc?.name) uniformHistory.push({ name: loc.name, value: v });
      },
      uniform2f: () => {},
      uniform4f: (loc: { name?: string } | null, r: number, g: number, b: number, a: number) => {
        if (loc?.name) uniformHistory.push({ name: loc.name, value: [r, g, b, a] });
      },
      drawArrays: (mode: number, _first: number, count: number) => {
        if (mode === 0x0006 && count === 4) stencilOps.push('draw:ROTATED_RECT_CLIP');
      },
      drawArraysInstanced: () => {},
      blitFramebuffer: () => {},
    } as unknown as WebGL2RenderingContext;

    const buildSheetFrame = async (withRectViewport = false) => {
      const align8 = (n: number) => (n + 7) & ~7;
      const chunks: Uint8Array[] = [];
      const pushChunk = (tag: string, payload: Uint8Array) => {
        const padded = align8(payload.byteLength);
        const b = new Uint8Array(8 + padded);
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };
      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 100, true);
      hdv.setFloat64(24, 100, true);
      hdv.setUint16(52, 4, true);
      hdv.setUint8(54, 1);
      hdv.setUint8(55, withRectViewport ? 1 : 0);
      pushChunk('HEAD', head);
      pushChunk('STR0', new TextEncoder().encode('0'));
      const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      const ldv = new DataView(lyr.buffer);
      ldv.setUint32(4, 1, true);
      ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      pushChunk('LYR0', lyr);

      if (withRectViewport) {
        const vpt = new Uint8Array(XCF_VPT0_RECORD_BYTES);
        const vdv = new DataView(vpt.buffer);
        vdv.setFloat64(40, 1, true); // view_dir_z = 1
        vdv.setFloat64(72, 1, true); // scale_f64 = 1
        vdv.setFloat32(80, 50, true);
        vdv.setFloat32(84, 50, true);
        vdv.setFloat32(88, 60, true);
        vdv.setFloat32(92, 40, true);
        vpt[104] = 1; // viewportId = 1, clipVertCount = 0 (rect viewport)
        pushChunk('VPT0', vpt);
      }

      // 1 opaque wipeout triangle + 1 translucent triangle (triggers Pass 2!) + 1 opaque line
      const tri = new Uint8Array(2 * XCF_TRI0_RECORD_BYTES);
      const tdv = new DataView(tri.buffer);
      // Tri 0: opaque WIPEOUT
      tdv.setFloat32(8, 20, true);
      tdv.setFloat32(20, 20, true);
      tri[24] = 255;
      tri[25] = 255;
      tri[26] = 255;
      tri[27] = 255;
      tdv.setUint32(32, (1 & XCF_MAX_DRAW_ORDER) | (TRI_FLAG_WIPEOUT_MASK << XCF_ORDER_FLAGS_SHIFT), true);
      // Tri 1: translucent fill
      const o1 = XCF_TRI0_RECORD_BYTES;
      tdv.setFloat32(o1 + 8, 40, true);
      tdv.setFloat32(o1 + 20, 40, true);
      tri[o1 + 24] = 0;
      tri[o1 + 25] = 200;
      tri[o1 + 26] = 100;
      tri[o1 + 27] = 128;
      tdv.setUint32(o1 + 32, (2 & XCF_MAX_DRAW_ORDER) | (TRI_FLAG_TRANSLUCENT << XCF_ORDER_FLAGS_SHIFT), true);
      pushChunk('TRI0', tri);

      const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
      const lindv = new DataView(lin.buffer);
      lindv.setFloat32(8, 80, true);
      lindv.setFloat32(12, 80, true);
      lin[16] = 255;
      lin[17] = 255;
      lin[18] = 255;
      lin[19] = 255;
      lin[22] = withRectViewport ? 1 : 0;
      lindv.setUint32(24, 3, true);
      pushChunk('LIN0', lin);

      const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
      const raw = new Uint8Array(rawLen);
      let off = 0;
      for (const c of chunks) {
        raw.set(c, off);
        off += c.byteLength;
      }
      const hdr = new Uint8Array(XCF_HEADER_BYTES);
      hdr.set(new TextEncoder().encode('XCF1'), 0);
      const dv = new DataView(hdr.buffer);
      dv.setUint16(4, 1, true);
      dv.setUint16(6, XCF_MODE_COMPACT, true);
      dv.setUint32(8, chunks.length, true);
      dv.setUint32(12, rawLen, true);
      const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
      dv.setUint32(16, lo, true);
      dv.setUint32(20, hi, true);
      const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
      frame.set(hdr, 0);
      frame.set(raw, XCF_HEADER_BYTES);
      return validateAndIndexXcf(frame.buffer);
    };

    const ctx = new SharedGpuContext(gl, {
      onSharedBytesChanged: (key, bytes) => sharedBytesLog.push({ key, bytes }),
    });
    const pool = new GpuResourcePool();
    const renderer = new XCadWebGL2Renderer(ctx, { sharedContext: ctx, resourcePool: pool });
    renderer.uploadScene(await buildSheetFrame(false), 'sheetA');
    renderer.uploadScene(await buildSheetFrame(true), 'sheetB', false);
    renderer.uploadScene(await buildSheetFrame(false), 'sheetC', false);
    renderer.uploadScene(await buildSheetFrame(false), 'sheetD', false);

    const cam = new CadCamera();
    cam.setViewport(400, 300, 1);
    cam.fitExtents([0, 0, 100, 100]);

    // Mode 1: Diff compare with rotated Sheet B (triggers gl.MAX -> gl.FUNC_ADD restore + rotated rect stencil!)
    const frameBeforeDiff = renderer.getFrameCounter();
    renderer.renderDiffCompare(cam, 400, 300, {
      baseSceneKey: 'sheetA',
      targetSceneKey: 'sheetB',
      alignment: { scale: 1.5, rotationRad: Math.PI / 6, translationWcs: [5, -5] },
      visibility: { added: true, removed: true, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.45,
    });
    expect(renderer.getFrameCounter()).toBe(frameBeforeDiff + 1); // Single GlyphAtlas frame tick!
    expect(blendEquations).toContain(0x8008); // gl.MAX used in Pass 2 coverage diff
    expect(blendEquations[blendEquations.length - 1]).toBe(0x8006); // Immediately restored to gl.FUNC_ADD!
    expect(stencilOps).toContain('draw:ROTATED_RECT_CLIP'); // Rotated rect viewport routed via 4-vert stencil 0x01!
    expect(sharedBytesLog.some((e) => e.key === 'compare-fbo' && e.bytes === 2 * 400 * 300 * 4)).toBe(true);

    // Hotspot scan via 512x512 -> 64x64 max-reduction + async PBO + fenceSync
    renderer.beginHotspotScan(
      'sheetA',
      'sheetB',
      { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
      [0, 0, 640, 640],
    );
    expect(pboReadPixelsCalls).toBe(1);
    expect(sharedBytesLog.some((e) => e.key === 'hotspot-fbo' && e.bytes > 0)).toBe(true);
    const hotspots = renderer.pollHotspotScanResult();
    expect(hotspots).not.toBeNull();
    expect(hotspots!.length).toBe(1);
    expect(hotspots![0]!.kind).toBe('added');

    // Mode 2: 4-Sheet Multi-Overlay reuses compare textures, sets u_wipeoutEraseAlpha=1 for k>0, ticks frameCounter once
    const frameBeforeOverlay = renderer.getFrameCounter();
    renderer.renderMultiOverlay(cam, 400, 300, {
      sheets: [
        { sceneKey: 'sheetA', visible: true, opacity: 1.0, tintRgba: [1, 0, 0, 0], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
        { sceneKey: 'sheetB', visible: true, opacity: 0.7, tintRgba: [0, 1, 0, 0.8], alignment: { scale: 1, rotationRad: 0.2, translationWcs: [0, 0] } },
        { sceneKey: 'sheetC', visible: true, opacity: 0.5, tintRgba: [0, 0.5, 1, 0.8], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
        { sceneKey: 'sheetD', visible: true, opacity: 0.4, tintRgba: [1, 0.8, 0, 0.8], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
      ],
    });
    expect(renderer.getFrameCounter()).toBe(frameBeforeOverlay + 1);
    expect(uniformHistory.some((u) => u.name === 'u_wipeoutEraseAlpha' && u.value === 1)).toBe(true);
    expect(uniformHistory.some((u) => u.name === 'u_opacityScale' && u.value === 0.7)).toBe(true);

    // Exiting compare/overlay releases compare-fbo & hotspot-fbo immediately (`0` bytes).
    renderer.releaseCompareResources();
    const lastCompare = [...sharedBytesLog].reverse().find((e) => e.key === 'compare-fbo');
    const lastHotspot = [...sharedBytesLog].reverse().find((e) => e.key === 'hotspot-fbo');
    expect(lastCompare?.bytes).toBe(0);
    expect(lastHotspot?.bytes).toBe(0);

    // Context lost clears browser GPU allocations; restored rebuilds lazily without throwing.
    ctx.handleContextLost();
    for (const s of Object.values(liveSets)) s.clear();
    ctx.handleContextRestored();
    renderer.renderDiffCompare(cam, 400, 300, {
      baseSceneKey: 'sheetA',
      targetSceneKey: 'sheetB',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
      visibility: { added: true, removed: true, unchanged: true },
      curtainEnabled: false,
      curtainX: 0.5,
    });

    // Explicit disposal leaves ZERO leaked WebGL2 handles across all categories!
    renderer.dispose();
    pool.dispose();
    ctx.dispose();
    expect(ctx.getAllocatedResourceCount()).toBe(0);
    expect(liveCounts()).toEqual({ programs: 0, vaos: 0, buffers: 0, fbos: 0, renderbuffers: 0, textures: 0, syncs: 0 });
  });

  it('caps MultiSceneTileScheduler global concurrency at 6 across aligned sheets and tracks tilesSyncing', async () => {
    await ensureCoreInitialized();
    const align8 = (n: number) => (n + 7) & ~7;
    const buildTileFrame = async () => {
      const chunks: Uint8Array[] = [];
      const pushChunk = (tag: string, payload: Uint8Array) => {
        const padded = align8(payload.byteLength);
        const b = new Uint8Array(8 + padded);
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };
      const head = new Uint8Array(64);
      new DataView(head.buffer).setFloat64(16, 100, true);
      new DataView(head.buffer).setFloat64(24, 100, true);
      pushChunk('HEAD', head);
      const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
      const raw = new Uint8Array(rawLen);
      let off = 0;
      for (const c of chunks) {
        raw.set(c, off);
        off += c.byteLength;
      }
      const hdr = new Uint8Array(XCF_HEADER_BYTES);
      hdr.set(new TextEncoder().encode('XCF1'), 0);
      const dv = new DataView(hdr.buffer);
      dv.setUint16(4, 1, true);
      dv.setUint16(6, XCF_MODE_PROGRESSIVE_TILE, true);
      dv.setUint32(8, chunks.length, true);
      dv.setUint32(12, rawLen, true);
      const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
      dv.setUint32(16, lo, true);
      dv.setUint32(20, hi, true);
      const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
      frame.set(hdr, 0);
      frame.set(raw, XCF_HEADER_BYTES);
      const etag = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
      return { buf: frame.buffer, etag };
    };

    const tileAsset = await buildTileFrame();
    const pendingResolvers: Array<() => void> = [];
    let currentInFlight = 0;
    let maxObservedInFlight = 0;
    const fetchedUrls: string[] = [];

    const mockClient = {
      fetchTileXcf: (url: string, signal?: AbortSignal) =>
        new Promise<ArrayBuffer>((resolve, reject) => {
          fetchedUrls.push(url);
          currentInFlight += 1;
          if (currentInFlight > maxObservedInFlight) maxObservedInFlight = currentInFlight;
          const finish = () => {
            currentInFlight -= 1;
            if (signal?.aborted) {
              const e = new Error('aborted');
              e.name = 'AbortError';
              reject(e);
            } else {
              resolve(tileAsset.buf.slice(0));
            }
          };
          pendingResolvers.push(finish);
        }),
    };

    const mockBridge = {
      mountTile: async (_k: string, _id: number, buf: ArrayBuffer, etag?: string) =>
        validateAndIndexXcf(buf, etag ? { expectedEtagXxh3: etag } : {}),
    };

    const makeTiles = (prefix: string, offsetX: number) =>
      Array.from({ length: 5 }, (_, i) => ({
        tileId: i,
        bboxRte: [offsetX + i * 5, 0, offsetX + i * 5 + 10, 10] as [number, number, number, number],
        etagXxh3Hex: tileAsset.etag,
        tileUrl: `/${prefix}/tile/${i}`,
        hilbertCode: i,
      }));

    const syncTransitions: boolean[] = [];
    const scheduler = new MultiSceneTileScheduler({
      maxGlobalConcurrency: MAX_GLOBAL_TILE_CONCURRENCY,
      onSyncStateChange: (syncing) => syncTransitions.push(syncing),
    });

    const streamerA = new TileStreamer({
      sceneKey: 'sheetA',
      tiles: makeTiles('A', 0),
      client: mockClient,
      workerBridge: mockBridge,
      onTileReady: () => {},
      onProgress: () => scheduler.notifyStreamerProgress(),
    });
    // Sheet B tiles sit at x=500..535, aligned to Sheet A x=0..35 via translationWcs=[-500, 0]!
    const streamerB = new TileStreamer({
      sceneKey: 'sheetB',
      tiles: makeTiles('B', 500),
      client: mockClient,
      workerBridge: mockBridge,
      onTileReady: () => {},
      onProgress: () => scheduler.notifyStreamerProgress(),
    });

    scheduler.setActiveSheets([
      { sceneKey: 'sheetA', streamer: streamerA, originF64: [0, 0], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
      { sceneKey: 'sheetB', streamer: streamerB, originF64: [0, 0], alignment: { scale: 1, rotationRad: 0, translationWcs: [-500, 0] } },
    ]);

    const cam = new CadCamera();
    cam.setViewport(400, 300, 1);
    cam.fitExtents([0, 0, 40, 20]);
    scheduler.updateCamera(cam);

    expect(MAX_GLOBAL_TILE_CONCURRENCY).toBe(6);
    expect(maxObservedInFlight).toBeLessThanOrEqual(MAX_GLOBAL_TILE_CONCURRENCY);
    expect(maxObservedInFlight).toBe(6); // 4 from A + 2 from B capped globally at 6!
    expect(scheduler.isTilesSyncing()).toBe(true);
    expect(fetchedUrls.some((u) => u.startsWith('/B/tile/'))).toBe(true);

    // Drain all 10 tiles across both sheets and verify tilesSyncing transitions to false.
    for (let guard = 0; guard < 20 && pendingResolvers.length > 0; guard += 1) {
      const batch = pendingResolvers.splice(0, pendingResolvers.length);
      for (const r of batch) r();
      await new Promise((res) => setTimeout(res, 15));
    }
    expect(maxObservedInFlight).toBeLessThanOrEqual(6);
    expect(scheduler.isTilesSyncing()).toBe(false);
    expect(syncTransitions[syncTransitions.length - 1]).toBe(false);

    // Verify `prefetchOffscreen: true` is preserved by `setActiveSheets` so offscreen diff tiles fetch at lower priority
    const streamerOff = new TileStreamer({
      sceneKey: 'sheetOff',
      tiles: [
        {
          tileId: 0,
          bboxRte: [9000, 9000, 9010, 9010],
          etagXxh3Hex: tileAsset.etag,
          tileUrl: '/OFF/tile/0',
          hilbertCode: 0,
        },
      ],
      client: mockClient,
      workerBridge: mockBridge,
      onTileReady: () => {},
      onProgress: () => scheduler.notifyStreamerProgress(),
    });
    scheduler.setActiveSheets([
      {
        sceneKey: 'sheetOff',
        streamer: streamerOff,
        originF64: [0, 0],
        alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
        prefetchOffscreen: true,
      },
    ]);
    scheduler.updateCamera(cam);
    expect(fetchedUrls).toContain('/OFF/tile/0');
    for (let guard = 0; guard < 10 && pendingResolvers.length > 0; guard += 1) {
      const batch = pendingResolvers.splice(0, pendingResolvers.length);
      for (const r of batch) r();
      await new Promise((res) => setTimeout(res, 15));
    }
    expect(scheduler.isTilesSyncing()).toBe(false);

    scheduler.dispose();
    streamerOff.dispose();
    streamerA.dispose();
    streamerB.dispose();
  });

  it('pins scenes in GpuResourcePool, executes cross-sheet inverse OSnap with layer+VPT0 clip, and manages Diff/Overlay lifecycle in XCadViewer', async () => {
    await ensureCoreInitialized();
    const align8 = (n: number) => (n + 7) & ~7;

    const buildSnapSheetXcf = async (opts: {
      isPaper?: boolean;
      lineEnd: [number, number];
      layerId: number;
      layerVisible: boolean;
      viewportId?: number;
      vpRect?: [number, number, number, number];
    }) => {
      const chunks: Uint8Array[] = [];
      const pushChunk = (tag: string, payload: Uint8Array) => {
        const padded = align8(payload.byteLength);
        const b = new Uint8Array(8 + padded);
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };
      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 200, true);
      hdv.setFloat64(24, 200, true);
      hdv.setUint16(52, 4, true);
      hdv.setUint8(54, 1);
      hdv.setUint8(55, opts.isPaper ? 1 : 0);
      pushChunk('HEAD', head);
      pushChunk('STR0', new TextEncoder().encode('0L1'));
      const lyr = new Uint8Array(2 * XCF_LYR0_RECORD_BYTES);
      const ldv = new DataView(lyr.buffer);
      // Layer 0 visible
      ldv.setUint32(0, 0, true);
      ldv.setUint32(4, 1, true);
      ldv.setUint16(16, 0, true);
      ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      // Layer 1 visibility configurable
      const o1 = XCF_LYR0_RECORD_BYTES;
      ldv.setUint32(o1, 1, true);
      ldv.setUint32(o1 + 4, 2, true);
      ldv.setUint16(o1 + 16, 1, true);
      ldv.setUint16(o1 + 18, opts.layerVisible ? LAYER_FLAG_VISIBLE : 0, true);
      pushChunk('LYR0', lyr);

      if (opts.vpRect) {
        const vpt = new Uint8Array(XCF_VPT0_RECORD_BYTES);
        const vdv = new DataView(vpt.buffer);
        vdv.setFloat64(40, 1, true);
        vdv.setFloat64(72, 1, true);
        vdv.setFloat32(80, opts.vpRect[0], true);
        vdv.setFloat32(84, opts.vpRect[1], true);
        vdv.setFloat32(88, opts.vpRect[2], true);
        vdv.setFloat32(92, opts.vpRect[3], true);
        vpt[104] = opts.viewportId ?? 1;
        pushChunk('VPT0', vpt);
      }

      const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
      const lindv = new DataView(lin.buffer);
      lindv.setFloat32(0, 0, true);
      lindv.setFloat32(4, 0, true);
      lindv.setFloat32(8, opts.lineEnd[0], true);
      lindv.setFloat32(12, opts.lineEnd[1], true);
      lin[16] = 255;
      lin[17] = 255;
      lin[18] = 255;
      lin[19] = 255;
      lindv.setUint16(20, opts.layerId, true);
      lin[22] = opts.viewportId ?? 0;
      lindv.setUint32(24, 1, true);
      pushChunk('LIN0', lin);

      const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
      const raw = new Uint8Array(rawLen);
      let off = 0;
      for (const c of chunks) {
        raw.set(c, off);
        off += c.byteLength;
      }
      const hdr = new Uint8Array(XCF_HEADER_BYTES);
      hdr.set(new TextEncoder().encode('XCF1'), 0);
      const dv = new DataView(hdr.buffer);
      dv.setUint16(4, 1, true);
      dv.setUint16(6, XCF_MODE_COMPACT, true);
      dv.setUint32(8, chunks.length, true);
      dv.setUint32(12, rawLen, true);
      const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
      dv.setUint32(16, lo, true);
      dv.setUint32(20, hi, true);
      const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
      frame.set(hdr, 0);
      frame.set(raw, XCF_HEADER_BYTES);
      return frame.buffer;
    };

    const noop = () => {};
    const mockGl = {
      VERTEX_SHADER: 0x8b31,
      FRAGMENT_SHADER: 0x8b30,
      COMPILE_STATUS: 0x8b81,
      LINK_STATUS: 0x8b82,
      INVALID_INDEX: 0xffffffff,
      MAX_SAMPLES: 0x8d57,
      MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
      ARRAY_BUFFER: 0x8892,
      UNIFORM_BUFFER: 0x8a11,
      PIXEL_PACK_BUFFER: 0x88eb,
      STATIC_DRAW: 0x88e4,
      DYNAMIC_DRAW: 0x88e8,
      STREAM_READ: 0x88e1,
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
      TEXTURE1: 0x84c1,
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
      FUNC_ADD: 0x8006,
      MAX: 0x8008,
      SYNC_GPU_COMMANDS_COMPLETE: 0x9117,
      ALREADY_SIGNALED: 0x911a,
      POINTS: 0x0000,
      LINES: 0x0001,
      TRIANGLES: 0x0004,
      TRIANGLE_FAN: 0x0006,
      COLOR_BUFFER_BIT: 0x4000,
      DEPTH_BUFFER_BIT: 0x0100,
      STENCIL_BUFFER_BIT: 0x0400,
      getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 256 : 0),
      createShader: () => ({}),
      shaderSource: noop,
      compileShader: noop,
      getShaderParameter: () => true,
      getShaderInfoLog: () => '',
      deleteShader: noop,
      createProgram: () => ({}),
      attachShader: noop,
      linkProgram: noop,
      getProgramParameter: () => true,
      getProgramInfoLog: () => '',
      deleteProgram: noop,
      getUniformBlockIndex: () => 0,
      uniformBlockBinding: noop,
      getUniformLocation: () => ({}),
      createBuffer: () => ({}),
      deleteBuffer: noop,
      bindBuffer: noop,
      bindBufferBase: noop,
      bufferData: noop,
      bufferSubData: noop,
      getBufferSubData: noop,
      createVertexArray: () => ({}),
      deleteVertexArray: noop,
      bindVertexArray: noop,
      enableVertexAttribArray: noop,
      vertexAttribPointer: noop,
      vertexAttribIPointer: noop,
      vertexAttribDivisor: noop,
      createFramebuffer: () => ({}),
      deleteFramebuffer: noop,
      bindFramebuffer: noop,
      framebufferRenderbuffer: noop,
      framebufferTexture2D: noop,
      createRenderbuffer: () => ({}),
      deleteRenderbuffer: noop,
      bindRenderbuffer: noop,
      renderbufferStorageMultisample: noop,
      renderbufferStorage: noop,
      createTexture: () => ({}),
      deleteTexture: noop,
      activeTexture: noop,
      bindTexture: noop,
      pixelStorei: noop,
      texParameteri: noop,
      texImage2D: noop,
      texSubImage2D: noop,
      texImage3D: noop,
      texSubImage3D: noop,
      readPixels: noop,
      fenceSync: () => ({}),
      clientWaitSync: () => 0x911a,
      deleteSync: noop,
      flush: noop,
      viewport: noop,
      enable: noop,
      disable: noop,
      colorMask: noop,
      depthMask: noop,
      depthFunc: noop,
      stencilMask: noop,
      stencilFunc: noop,
      stencilOp: noop,
      clearColor: noop,
      clearDepth: noop,
      clearStencil: noop,
      clear: noop,
      scissor: noop,
      blendFuncSeparate: noop,
      blendEquation: noop,
      useProgram: noop,
      uniformMatrix3fv: noop,
      uniform1i: noop,
      uniform1ui: noop,
      uniform1f: noop,
      uniform2f: noop,
      uniform4f: noop,
      drawArrays: noop,
      drawArraysInstanced: noop,
      blitFramebuffer: noop,
    } as unknown as WebGL2RenderingContext;

    const fakeCanvas = {
      width: 640,
      height: 480,
      clientWidth: 640,
      clientHeight: 480,
      getContext: () => mockGl,
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 640, height: 480 }),
      addEventListener: noop,
      removeEventListener: noop,
      setPointerCapture: noop,
      releasePointerCapture: noop,
    } as unknown as HTMLCanvasElement;

    const pool = new GpuResourcePool({ maxHotScenes: 2, budgetBytes: 512 * 1024 * 1024 });
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const viewer = new XCadViewer(fakeCanvas, {
      resourcePool: pool,
      sharedWorkerBridge: bridge,
      disableWorker: true,
    });

    const bufA = await buildSnapSheetXcf({ lineEnd: [100, 0], layerId: 0, layerVisible: true });
    // Sheet B has a Paper-Space viewport clip [0..60, -20..20] (`center=[30,0], size=[60,40]`)
    // and line (0,0)->(50,0) on Layer 1 (initially visible).
    const bufB = await buildSnapSheetXcf({
      isPaper: true,
      lineEnd: [50, 0],
      layerId: 1,
      layerVisible: true,
      viewportId: 1,
      vpRect: [30, 0, 60, 40],
    });
    const bufC = await buildSnapSheetXcf({ lineEnd: [80, 40], layerId: 0, layerVisible: true });

    await viewer.loadSceneBuffer('docA:m', bufA);
    await viewer.loadSceneBuffer('docB:p', bufB, { activate: false });

    // Enter Diff Mode: pins both docA:m and docB:p so loading docC:m with maxHotScenes=2 NEVER evicts either!
    const alignment = { scale: 2.0, rotationRad: Math.PI / 2, translationWcs: [100, 50] as [number, number] };
    const diffState = viewer.enterDiffCompare('docA:m', 'docB:p', { alignment });
    expect(diffState.mode).toBe('diff');
    expect(pool.isScenePinned('docA:m')).toBe(true);
    expect(pool.isScenePinned('docB:p')).toBe(true);

    await viewer.loadSceneBuffer('docC:m', bufC, { activate: false });
    expect(pool.getScene('docA:m')!.isGpuResident()).toBe(true);
    expect(pool.getScene('docB:p')!.isGpuResident()).toBe(true);

    // Cross-sheet inverse OSnap against Sheet B endpoint (50, 0) mapped to Sheet A:
    // scale=2, rot=90deg, trans=(100,50) => (50,0) maps to (100, 50 + 100) = (100, 150)!
    // Query near (103, 152) with Sheet A aperture 10 -> Sheet B scaled aperture 5 -> hits (50, 0)!
    const crossHit = viewer.queryCrossSheetSnapAtWorld(103, 152, 'docB:p', alignment, {
      radiusWorld: 10,
      maskOverride: SNAP_MASK_ENDPOINT,
      ignoreEnabledFlag: true,
    });
    expect(crossHit).not.toBeNull();
    expect(crossHit!.targetHit.x).toBeCloseTo(50, 4);
    expect(crossHit!.targetHit.y).toBeCloseTo(0, 4);
    expect(crossHit!.alignedWorldA[0]).toBeCloseTo(100, 4);
    expect(crossHit!.alignedWorldA[1]).toBeCloseTo(150, 4);

    // Hiding Sheet B's Layer 1 MUST suppress cross-sheet snap on Sheet B!
    viewer.setSceneLayerVisibility('docB:p', 1, false);
    const hiddenHit = viewer.queryCrossSheetSnapAtWorld(100, 150, 'docB:p', alignment, {
      radiusWorld: 10,
      maskOverride: SNAP_MASK_ENDPOINT,
      ignoreEnabledFlag: true,
    });
    expect(hiddenHit).toBeNull();

    // Re-show Layer 1 and verify VPT0 clip rejection on Sheet B: line (0,0)->(80,0) clipped at x<=60
    // rejects snapping at endpoint (80,0) outside VPT0 rect while still allowing (0,0) inside VPT0 rect.
    const bufBClipped = await buildSnapSheetXcf({
      isPaper: true,
      lineEnd: [80, 0],
      layerId: 1,
      layerVisible: true,
      viewportId: 1,
      vpRect: [30, 0, 60, 40], // x in [0..60], y in [-20..20] -> (80,0) is OUTSIDE clip!
    });
    await viewer.loadSceneBuffer('docBClip:p', bufBClipped, { activate: false });
    const outsideClipHit = viewer.queryCrossSheetSnapAtWorld(
      100,
      50 + 160, // maps via T^{-1} to (80, 0) in Sheet B (outside x<=60 clip!)
      'docBClip:p',
      alignment,
      { radiusWorld: 10, maskOverride: SNAP_MASK_ENDPOINT, ignoreEnabledFlag: true },
    );
    expect(outsideClipHit).toBeNull();
    const insideClipHit = viewer.queryCrossSheetSnapAtWorld(
      100,
      50, // maps via T^{-1} to (0, 0) in Sheet B (inside clip!)
      'docBClip:p',
      alignment,
      { radiusWorld: 10, maskOverride: SNAP_MASK_ENDPOINT, ignoreEnabledFlag: true },
    );
    expect(insideClipHit).not.toBeNull();
    expect(insideClipHit!.targetHit.x).toBeCloseTo(0, 4);

    // Live 2-point registration updates active Diff Mode alignment immediately.
    const solved = viewer.registerSheetAlignment2Pt(
      'docA:m',
      'docB:p',
      [20, 30],
      [70, 30],
      [0, 0],
      [25, 0],
    );
    expect(solved).not.toBeNull();
    expect(viewer.getCompareOverlayState().diff?.alignment.scale).toBeCloseTo(2.0, 6);
    expect(viewer.getCompareOverlayState().diff?.alignment.translationWcs[0]).toBeCloseTo(20, 6);

    // Switch to Multi-Overlay Mode with 3 sheets, verify pinning, then exit cleanly.
    const overlayState = viewer.enterMultiOverlay([
      { sceneKey: 'docA:m', visible: true, opacity: 1.0, tintRgba: [0, 0, 0, 0], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
      { sceneKey: 'docB:p', visible: true, opacity: 0.75, tintRgba: [0, 1, 0, 0.8], alignment },
      { sceneKey: 'docC:m', visible: true, opacity: 0.5, tintRgba: [0, 0.6, 1, 0.8], alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] } },
    ]);
    expect(overlayState.mode).toBe('overlay');
    expect(pool.isScenePinned('docC:m')).toBe(true);

    const exited = viewer.exitCompareOverlay();
    expect(exited.mode).toBe('none');
    expect(pool.isScenePinned('docA:m')).toBe(false);
    expect(pool.isScenePinned('docB:p')).toBe(false);
    expect(pool.isScenePinned('docC:m')).toBe(false);

    viewer.dispose();
    pool.dispose();
    bridge.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
  });

  it('supports maxSamples == 0 single-sample fallback cleanly in Diff and Multi-Overlay modes', async () => {
    await ensureCoreInitialized();
    const noop = () => {};
    let singleSampleStorageCalls = 0;
    let multisampleStorageCalls = 0;
    const gl = {
      VERTEX_SHADER: 0x8b31,
      FRAGMENT_SHADER: 0x8b30,
      COMPILE_STATUS: 0x8b81,
      LINK_STATUS: 0x8b82,
      INVALID_INDEX: 0xffffffff,
      MAX_SAMPLES: 0x8d57,
      MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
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
      TEXTURE1: 0x84c1,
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
      FUNC_ADD: 0x8006,
      MAX: 0x8008,
      POINTS: 0x0000,
      LINES: 0x0001,
      TRIANGLES: 0x0004,
      TRIANGLE_FAN: 0x0006,
      COLOR_BUFFER_BIT: 0x4000,
      DEPTH_BUFFER_BIT: 0x0100,
      STENCIL_BUFFER_BIT: 0x0400,
      getParameter: (p: number) => (p === 0x8d57 ? 0 : p === 0x88ff ? 256 : 0), // MAX_SAMPLES == 0!
      createShader: () => ({}),
      shaderSource: noop,
      compileShader: noop,
      getShaderParameter: () => true,
      getShaderInfoLog: () => '',
      deleteShader: noop,
      createProgram: () => ({}),
      attachShader: noop,
      linkProgram: noop,
      getProgramParameter: () => true,
      getProgramInfoLog: () => '',
      deleteProgram: noop,
      getUniformBlockIndex: () => 0,
      uniformBlockBinding: noop,
      getUniformLocation: () => ({}),
      createBuffer: () => ({}),
      deleteBuffer: noop,
      bindBuffer: noop,
      bindBufferBase: noop,
      bufferData: noop,
      bufferSubData: noop,
      createVertexArray: () => ({}),
      deleteVertexArray: noop,
      bindVertexArray: noop,
      enableVertexAttribArray: noop,
      vertexAttribPointer: noop,
      vertexAttribIPointer: noop,
      vertexAttribDivisor: noop,
      createFramebuffer: () => ({}),
      deleteFramebuffer: noop,
      bindFramebuffer: noop,
      framebufferRenderbuffer: noop,
      framebufferTexture2D: noop,
      createRenderbuffer: () => ({}),
      deleteRenderbuffer: noop,
      bindRenderbuffer: noop,
      renderbufferStorageMultisample: () => {
        multisampleStorageCalls += 1;
      },
      renderbufferStorage: () => {
        singleSampleStorageCalls += 1;
      },
      createTexture: () => ({}),
      deleteTexture: noop,
      activeTexture: noop,
      bindTexture: noop,
      pixelStorei: noop,
      texParameteri: noop,
      texImage2D: noop,
      texSubImage2D: noop,
      texImage3D: noop,
      texSubImage3D: noop,
      readPixels: noop,
      viewport: noop,
      enable: noop,
      disable: noop,
      colorMask: noop,
      depthMask: noop,
      depthFunc: noop,
      stencilMask: noop,
      stencilFunc: noop,
      stencilOp: noop,
      clearColor: noop,
      clearDepth: noop,
      clearStencil: noop,
      clear: noop,
      scissor: noop,
      blendFuncSeparate: noop,
      blendEquation: noop,
      useProgram: noop,
      uniformMatrix3fv: noop,
      uniform1i: noop,
      uniform1ui: noop,
      uniform1f: noop,
      uniform2f: noop,
      uniform4f: noop,
      drawArrays: noop,
      drawArraysInstanced: noop,
      blitFramebuffer: noop,
    } as unknown as WebGL2RenderingContext;

    const ctx = new SharedGpuContext(gl);
    const renderer = new XCadWebGL2Renderer(ctx, { sharedContext: ctx });
    const cam = new CadCamera();
    cam.setViewport(320, 240, 1);
    const defKey = renderer.getDefaultSceneKey();
    renderer.renderDiffCompare(cam, 320, 240, {
      baseSceneKey: defKey,
      targetSceneKey: defKey,
      alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
      visibility: { added: true, removed: true, unchanged: true },
      curtainEnabled: false,
      curtainX: 0.5,
    });
    expect(multisampleStorageCalls).toBe(0);
    expect(singleSampleStorageCalls).toBeGreaterThanOrEqual(3);
    renderer.dispose();
    ctx.dispose();
    expect(ctx.getAllocatedResourceCount()).toBe(0);
  });

  it('covers Codex review regressions: alignment rebase, nm/m inverse, ref-counted pins, coverage cache, non-square hotspot bounds, viewport scissor clip, and camera restore', async () => {
    await ensureCoreInitialized();

    // 1. composeAlignmentWorld + invertAlignmentTransform rebase T_{C->B} = T_{B->A}^{-1} o T_{C->A}
    const tBtoA = { scale: 2, rotationRad: Math.PI / 4, translationWcs: [30, -15] as [number, number] };
    const tCtoA = { scale: 0.5, rotationRad: -Math.PI / 6, translationWcs: [100, 45] as [number, number] };
    const invB = invertAlignmentTransform(tBtoA);
    expect(invB).not.toBeNull();
    const tCtoB = composeAlignmentWorld(invB!, tCtoA);
    const pC: [number, number] = [17, -23];
    const viaChain = transformPointByAlignment(tBtoA, transformPointByAlignment(tCtoB, pC));
    const direct = transformPointByAlignment(tCtoA, pC);
    expect(viaChain[0]).toBeCloseTo(direct[0], 6);
    expect(viaChain[1]).toBeCloseTo(direct[1], 6);

    // 2. nm/m ($INSUNITS = 1e-9) alignment remains invertible
    const nmAlign = { scale: 1e-9, rotationRad: 0, translationWcs: [5, -3] as [number, number] };
    const invNm = invertAlignmentWorld(nmAlign, [5.000001, -2.999998], 0.001);
    expect(invNm).not.toBeNull();
    expect(invNm!.worldB[0]).toBeCloseTo(1000, 3);
    expect(invNm!.worldB[1]).toBeCloseTo(2000, 3);

    // 3. Ref-counted pinScene/unpinScene protects active Compare pin when thumbnail unpins
    const pool = new GpuResourcePool({ maxHotScenes: 2, budgetBytes: 64 * 1024 * 1024 });
    let evictedA = false;
    pool.registerScene({
      sceneKey: 'pin-a',
      isGpuResident: () => !evictedA,
      getTrackedGpuBytes: () => 40 * 1024 * 1024,
      evictGpuResources: () => {
        evictedA = true;
      },
      restoreGpuResources: () => {
        evictedA = false;
        return true;
      },
      dispose: () => {},
    });
    pool.pinScene('pin-a'); // Compare pin (count = 1)
    pool.pinScene('pin-a'); // Thumbnail temporary pin (count = 2)
    pool.unpinScene('pin-a'); // Thumbnail finished (count = 1 -> STILL pinned!)
    expect(pool.isScenePinned('pin-a')).toBe(true);
    let evictedB = false;
    pool.registerScene({
      sceneKey: 'pin-b',
      isGpuResident: () => !evictedB,
      getTrackedGpuBytes: () => (evictedB ? 0 : 40 * 1024 * 1024),
      evictGpuResources: () => {
        evictedB = true;
      },
      restoreGpuResources: () => {
        evictedB = false;
        return true;
      },
      dispose: () => {},
    });
    let evictedC = false;
    pool.registerScene({
      sceneKey: 'pin-c',
      isGpuResident: () => !evictedC,
      getTrackedGpuBytes: () => (evictedC ? 0 : 40 * 1024 * 1024),
      evictGpuResources: () => {
        evictedC = true;
      },
      restoreGpuResources: () => {
        evictedC = false;
        return true;
      },
      dispose: () => {},
    });
    expect(evictedA).toBe(false);
    pool.unpinScene('pin-a');
    expect(pool.isScenePinned('pin-a')).toBe(false);
    pool.dispose();

    // 4. Hotspot VRAM accounts for 3x 512x512 RGBA8 + DEPTH24_STENCIL8 + 64x64 + PBO (> 4 MiB)
    const vramWithHs = evaluateCompareVramBudget({
      cssWidth: 1000,
      cssHeight: 500,
      dpr: 1,
      mainFboBytes: 0,
      glyphAtlasBytes: 0,
      pinnedSceneBytes: 0,
      includeHotspotFbo: true,
      msaaSamples: 4,
      budgetBytes: 512 * 1024 * 1024,
    });
    const vramNoHs = evaluateCompareVramBudget({
      cssWidth: 1000,
      cssHeight: 500,
      dpr: 1,
      mainFboBytes: 0,
      glyphAtlasBytes: 0,
      pinnedSceneBytes: 0,
      includeHotspotFbo: false,
      msaaSamples: 4,
      budgetBytes: 512 * 1024 * 1024,
    });
    expect(vramWithHs.estimatedTotalBytes - vramNoHs.estimatedTotalBytes).toBe(512 * 512 * 16 + 32768);

    // 5. Non-square hotspot scan [0,0,200,100] decodes cell (32,48) via exact square hsCam bounds -> y ~= 100 (NOT 75!)
    // + Coverage cache hits on curtain/visibility update & invalidates on layer toggle
    // + Paper-Space axis-aligned viewport clip projects via translated rteToClip
    const noop = () => {};
    const scissorCalls: Array<[number, number, number, number]> = [];
    const gl = {
      VERTEX_SHADER: 0x8b31,
      FRAGMENT_SHADER: 0x8b30,
      COMPILE_STATUS: 0x8b81,
      LINK_STATUS: 0x8b82,
      INVALID_INDEX: 0xffffffff,
      MAX_SAMPLES: 0x8d57,
      MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
      ARRAY_BUFFER: 0x8892,
      UNIFORM_BUFFER: 0x8a11,
      PIXEL_PACK_BUFFER: 0x88eb,
      STATIC_DRAW: 0x88e4,
      DYNAMIC_DRAW: 0x88e8,
      STREAM_READ: 0x88e1,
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
      TEXTURE1: 0x84c1,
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
      FUNC_ADD: 0x8006,
      MAX: 0x8008,
      SYNC_GPU_COMMANDS_COMPLETE: 0x9117,
      ALREADY_SIGNALED: 0x911a,
      CONDITION_SATISFIED: 0x911c,
      POINTS: 0x0000,
      LINES: 0x0001,
      TRIANGLES: 0x0004,
      TRIANGLE_FAN: 0x0006,
      COLOR_BUFFER_BIT: 0x4000,
      DEPTH_BUFFER_BIT: 0x0100,
      STENCIL_BUFFER_BIT: 0x0400,
      getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 256 : 0),
      createShader: () => ({}),
      shaderSource: noop,
      compileShader: noop,
      getShaderParameter: () => true,
      getShaderInfoLog: () => '',
      deleteShader: noop,
      createProgram: () => ({}),
      attachShader: noop,
      linkProgram: noop,
      getProgramParameter: () => true,
      getProgramInfoLog: () => '',
      deleteProgram: noop,
      getUniformBlockIndex: () => 0,
      uniformBlockBinding: noop,
      getUniformLocation: () => ({}),
      createBuffer: () => ({}),
      deleteBuffer: noop,
      bindBuffer: noop,
      bindBufferBase: noop,
      bufferData: noop,
      bufferSubData: noop,
      getBufferSubData: (_t: number, _o: number, dst: Uint8Array) => {
        // Put single hotspot cell at gx = 32, gy = 48 in 64x64 grid
        const idx = (48 * 64 + 32) * 4;
        dst[idx] = 255;
        dst[idx + 3] = 255;
      },
      createVertexArray: () => ({}),
      deleteVertexArray: noop,
      bindVertexArray: noop,
      enableVertexAttribArray: noop,
      vertexAttribPointer: noop,
      vertexAttribIPointer: noop,
      vertexAttribDivisor: noop,
      createFramebuffer: () => ({}),
      deleteFramebuffer: noop,
      bindFramebuffer: noop,
      framebufferRenderbuffer: noop,
      framebufferTexture2D: noop,
      createRenderbuffer: () => ({}),
      deleteRenderbuffer: noop,
      bindRenderbuffer: noop,
      renderbufferStorageMultisample: noop,
      renderbufferStorage: noop,
      createTexture: () => ({}),
      deleteTexture: noop,
      activeTexture: noop,
      bindTexture: noop,
      pixelStorei: noop,
      texParameteri: noop,
      texImage2D: noop,
      texSubImage2D: noop,
      texImage3D: noop,
      texSubImage3D: noop,
      readPixels: noop,
      fenceSync: () => ({}),
      clientWaitSync: () => 0x911a,
      deleteSync: noop,
      flush: noop,
      viewport: noop,
      enable: noop,
      disable: noop,
      colorMask: noop,
      depthMask: noop,
      depthFunc: noop,
      stencilMask: noop,
      stencilFunc: noop,
      stencilOp: noop,
      clearColor: noop,
      clearDepth: noop,
      clearStencil: noop,
      clear: noop,
      scissor: (x: number, y: number, w: number, h: number) => {
        scissorCalls.push([x, y, w, h]);
      },
      blendFuncSeparate: noop,
      blendEquation: noop,
      useProgram: noop,
      uniformMatrix3fv: noop,
      uniform1i: noop,
      uniform1ui: noop,
      uniform1f: noop,
      uniform2f: noop,
      uniform4f: noop,
      drawArrays: noop,
      drawArraysInstanced: noop,
      blitFramebuffer: noop,
    } as unknown as WebGL2RenderingContext;

    const buildMiniXcf = async (withViewport: boolean): Promise<ArrayBuffer> => {
      const chunks: Uint8Array[] = [];
      const align8 = (n: number) => (n + 7) & ~7;
      const pushChunk = (tag: string, payload: Uint8Array) => {
        const b = new Uint8Array(8 + align8(payload.byteLength));
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };
      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 200, true);
      hdv.setFloat64(24, 100, true);
      hdv.setUint16(52, 4, true);
      hdv.setUint8(54, 1);
      hdv.setUint8(55, withViewport ? 1 : 0);
      pushChunk('HEAD', head);
      pushChunk('STR0', new TextEncoder().encode('0'));
      const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      new DataView(lyr.buffer).setUint32(4, 1, true);
      new DataView(lyr.buffer).setUint16(18, LAYER_FLAG_VISIBLE, true);
      pushChunk('LYR0', lyr);
      if (withViewport) {
        const vpt = new Uint8Array(XCF_VPT0_RECORD_BYTES);
        const vdv = new DataView(vpt.buffer);
        vdv.setFloat64(40, 1, true);
        vdv.setFloat64(72, 1, true);
        vdv.setFloat32(80, 50, true);
        vdv.setFloat32(84, 25, true);
        vdv.setFloat32(88, 100, true);
        vdv.setFloat32(92, 50, true);
        vpt[104] = 1;
        pushChunk('VPT0', vpt);
      }
      const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
      const lindv = new DataView(lin.buffer);
      lindv.setFloat32(8, 100, true);
      lindv.setFloat32(12, 50, true);
      lin[16] = 255;
      lin[17] = 255;
      lin[18] = 255;
      lin[19] = 255;
      lin[22] = withViewport ? 1 : 0;
      lindv.setUint32(24, 1, true);
      pushChunk('LIN0', lin);

      const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
      const raw = new Uint8Array(rawLen);
      let off = 0;
      for (const c of chunks) {
        raw.set(c, off);
        off += c.byteLength;
      }
      const hdr = new Uint8Array(XCF_HEADER_BYTES);
      hdr.set(new TextEncoder().encode('XCF1'), 0);
      const dv = new DataView(hdr.buffer);
      dv.setUint16(4, 1, true);
      dv.setUint16(6, XCF_MODE_COMPACT, true);
      dv.setUint32(8, chunks.length, true);
      dv.setUint32(12, rawLen, true);
      const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
      dv.setUint32(16, lo, true);
      dv.setUint32(20, hi, true);
      const out = new Uint8Array(XCF_HEADER_BYTES + rawLen);
      out.set(hdr, 0);
      out.set(raw, XCF_HEADER_BYTES);
      return out.buffer;
    };

    const ctx = new SharedGpuContext(gl);
    const renderer = new XCadWebGL2Renderer(ctx, { sharedContext: ctx });
    const xcfA = await buildMiniXcf(false);
    const xcfB = await buildMiniXcf(true);
    renderer.uploadScene(await validateAndIndexXcf(xcfA), 'hs-a');
    renderer.uploadScene(await validateAndIndexXcf(xcfB), 'hs-b', false);

    const cam = new CadCamera();
    cam.setViewport(400, 400, 1);
    cam.fitExtents([0, 0, 200, 200]);

    // Coverage cache hits when only curtainX / visibility change, and invalidates on layer toggle
    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: true, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.4,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(0);
    // Scissor rect for translated viewport [0,0,100,50] + (50,20) -> world [50..150] x [20..70]
    // At paddingRatio=0.08 (scale=1.68), projects to fb [116, 65, 168, 85] (vs untranslated x=32, y=32).
    expect(
      scissorCalls.some(
        ([x, y, w, h]) => x >= 114 && x <= 118 && y >= 64 && y <= 67 && w >= 166 && w <= 170 && h >= 83 && h <= 86,
      ),
    ).toBe(true);

    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.7,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(1);

    // GlyphAtlas reset invalidates shared coverage cache so lazy fonts re-rasterize
    renderer.resetGlyphAtlas();
    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.7,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(1);

    // Another renderer sharing the same SharedGpuContext overwrites the shared coverage cache;
    // re-rendering renderer 1 BEFORE renderer2.dispose() must detect the overwrite (hits stays 1),
    // then a second render hits (hits -> 2), and setLayerVisibility invalidates (hits stays 2).
    const renderer2 = new XCadWebGL2Renderer(ctx, { sharedContext: ctx });
    renderer2.uploadScene(await validateAndIndexXcf(xcfA), 'hs-a');
    renderer2.uploadScene(await validateAndIndexXcf(xcfB), 'hs-b', false);
    renderer2.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.7,
    });
    expect(renderer2.getCompareCoverageCacheHits()).toBe(0);

    // Renderer 1 misses because renderer 2 owns the shared cache
    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.7,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(1);

    // Now renderer 1's cache is warm -> next curtain update hits (hits -> 2)
    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.8,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(2);

    // Layer visibility toggle invalidates renderer 1's warm cache (hits stays 2)
    renderer.setLayerVisibility(0, false, 'hs-b');
    renderer.renderDiffCompare(cam, 400, 400, {
      baseSceneKey: 'hs-a',
      targetSceneKey: 'hs-b',
      alignment: { scale: 1, rotationRad: 0, translationWcs: [50, 20] },
      visibility: { added: true, removed: false, unchanged: true },
      curtainEnabled: true,
      curtainX: 0.8,
    });
    expect(renderer.getCompareCoverageCacheHits()).toBe(2);
    renderer2.dispose();

    // Non-square hotspot scan [0,0,200,100] -> square hsCam spans [-10..210] x [-60..160] (span = 220)
    // Cell (32, 48) center is at gx=32.5/64 -> x ~= 101.7, gy=48.5/64 -> y ~= -60 + (48.5/64)*220 ~= 106.7 (NOT compressed <= 78!)
    const started = renderer.beginHotspotScan(
      'hs-a',
      'hs-b',
      { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
      [0, 0, 200, 100],
      true,
    );
    expect(started).toBe(true);
    const hotspots = renderer.pollHotspotScanResult();
    expect(hotspots).not.toBeNull();
    expect(hotspots!.length).toBe(1);
    expect(hotspots![0]!.centerWcs[1]).toBeGreaterThan(95);

    // 6. XCadViewer camera snapshot restore & overlay base close rebasing
    const mockCanvas = {
      width: 400,
      height: 400,
      clientWidth: 400,
      clientHeight: 400,
      getContext: () => gl,
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 400, height: 400 }),
      addEventListener: noop,
      removeEventListener: noop,
      setPointerCapture: noop,
      releasePointerCapture: noop,
    } as unknown as HTMLCanvasElement;
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const viewer = new XCadViewer(mockCanvas, { sharedContext: ctx, workerBridge: bridge });
    await viewer.loadSceneBuffer('v-a', xcfA, { activate: false });
    await viewer.loadSceneBuffer('v-b', xcfB);
    await viewer.loadSceneBuffer('v-c', xcfB, { activate: false });
    viewer.getCamera().centerX = 12.5;
    viewer.getCamera().centerY = 34.5;
    viewer.getCamera().scale = 3.25;

    viewer.enterMultiOverlay([
      {
        sceneKey: 'v-a',
        visible: true,
        opacity: 1,
        tintRgba: [1, 1, 1, 0],
        alignment: { scale: 1, rotationRad: 0, translationWcs: [0, 0] },
      },
      {
        sceneKey: 'v-b',
        visible: true,
        opacity: 0.75,
        tintRgba: [0.2, 0.6, 1, 1],
        alignment: { scale: 2, rotationRad: 0, translationWcs: [10, 20] },
      },
      {
        sceneKey: 'v-c',
        visible: true,
        opacity: 0.75,
        tintRgba: [1, 0.4, 0.2, 1],
        alignment: { scale: 4, rotationRad: 0, translationWcs: [30, 60] },
      },
    ]);
    // Pan camera during overlay, then close base sheet 'v-a' -> 'v-b' becomes identity, 'v-c' rebases to scale=2, t=[10, 20]
    viewer.getCamera().centerX = 999;
    viewer.closeScene('v-a');
    const ovState = viewer.getCompareOverlayState();
    expect(ovState.mode).toBe('overlay');
    expect(ovState.overlay?.sheets.length).toBe(2);
    expect(ovState.overlay?.sheets[0]?.sceneKey).toBe('v-b');
    expect(ovState.overlay?.sheets[0]?.alignment.scale).toBeCloseTo(1, 6);
    expect(ovState.overlay?.sheets[1]?.sceneKey).toBe('v-c');
    expect(ovState.overlay?.sheets[1]?.alignment.scale).toBeCloseTo(2, 6);
    expect(ovState.overlay?.sheets[1]?.alignment.translationWcs[0]).toBeCloseTo(10, 6);
    expect(ovState.overlay?.sheets[1]?.alignment.translationWcs[1]).toBeCloseTo(20, 6);

    // Exiting compare restores pre-compare camera snapshot
    viewer.exitCompareOverlay();
    expect(viewer.getCamera().centerX).toBeCloseTo(12.5, 6);
    expect(viewer.getCamera().centerY).toBeCloseTo(34.5, 6);
    expect(viewer.getCamera().scale).toBeCloseTo(3.25, 6);

    viewer.dispose();
    bridge.dispose();
    renderer.dispose();
    ctx.dispose();
    expect(ctx.getAllocatedResourceCount()).toBe(0);
  });
});
