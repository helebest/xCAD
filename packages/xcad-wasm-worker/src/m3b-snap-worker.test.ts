import { describe, expect, it } from 'vitest';
import {
  ARC_FLAG_FULL_CIRCLE,
  LINE_FLAG_ARC_TESSELLATION,
  LINE_FLAG_LINETYPE_DASH,
  SharedXcfWorkerBridge,
  WasmSnapScene,
  XCF_HEADER_BYTES,
  XCF_MODE_COMPACT,
  computeXcfRawChecksumParts,
  ensureCoreInitialized,
  getWasmMemoryBuffer,
  validateAndIndexXcf,
} from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

async function buildFrame(
  mode: number,
  chunks: Array<{ tag: string; payload: Uint8Array }>,
): Promise<ArrayBuffer> {
  let rawLen = 0;
  for (const c of chunks) {
    rawLen += 8 + align8(c.payload.byteLength);
  }
  const raw = new Uint8Array(rawLen);
  const rawDv = new DataView(raw.buffer);
  let off = 0;
  for (const c of chunks) {
    for (let i = 0; i < 4; i += 1) {
      raw[off + i] = c.tag.charCodeAt(i);
    }
    rawDv.setUint32(off + 4, c.payload.byteLength, true);
    raw.set(c.payload, off + 8);
    off += 8 + align8(c.payload.byteLength);
  }

  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  const hdv = new DataView(hdr.buffer);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0); // XCF1
  hdv.setUint16(4, 1, true);
  hdv.setUint16(6, mode & 0x0f, true);
  hdv.setUint32(8, chunks.length, true);
  hdv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  hdv.setUint32(16, lo, true);
  hdv.setUint32(20, hi, true);

  const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  frame.set(hdr, 0);
  frame.set(raw, XCF_HEADER_BYTES);
  return frame.buffer;
}

function makeHead(): Uint8Array {
  const buf = new Uint8Array(64);
  const dv = new DataView(buf.buffer);
  dv.setFloat64(0, 0, true);
  dv.setFloat64(8, 0, true);
  dv.setFloat64(16, 200, true);
  dv.setFloat64(24, 200, true);
  dv.setFloat64(32, 0, true);
  dv.setFloat64(40, 0, true);
  dv.setFloat32(48, 1.0, true);
  dv.setUint16(52, 4, true);
  buf[54] = 1;
  return buf;
}

describe('M3b streaming SnapPack builder & WasmSnapScene integration', () => {
  it('streams LIN0/SEG0/ARC0/RNG0 into a standalone JS ArrayBuffer snapPackBuffer and queries snaps', async () => {
    await ensureCoreInitialized();

    // LIN0: 1 dashed segment (skipped by snap builder) + 1 normal segment (0,0)->(40,0)
    const lin0 = new Uint8Array(64);
    const ldv = new DataView(lin0.buffer);
    // record 0: LINE_FLAG_LINETYPE_DASH at (500,500)->(510,500) -> MUST be skipped
    ldv.setFloat32(0, 500, true);
    ldv.setFloat32(4, 500, true);
    ldv.setFloat32(8, 510, true);
    ldv.setFloat32(12, 500, true);
    ldv.setUint32(24, (1 | (LINE_FLAG_LINETYPE_DASH << 24)) >>> 0, true);
    ldv.setUint32(28, 10, true);
    // record 1: normal line (0,0)->(40,0)
    ldv.setFloat32(32, 0, true);
    ldv.setFloat32(36, 0, true);
    ldv.setFloat32(40, 40, true);
    ldv.setFloat32(44, 0, true);
    ldv.setUint32(56, 2, true);
    ldv.setUint32(60, 1, true);

    // SEG0: logical centerline (20,-10)->(20,10) crossing (0,0)->(40,0) at (20,0)
    const seg0 = new Uint8Array(24);
    const sdv = new DataView(seg0.buffer);
    sdv.setFloat32(0, 20, true);
    sdv.setFloat32(4, -10, true);
    sdv.setFloat32(8, 20, true);
    sdv.setFloat32(12, 10, true);
    sdv.setUint32(16, 2, true);

    // ARC0: full circle at (100, 50), R = 12
    const arc0 = new Uint8Array(48);
    const adv = new DataView(arc0.buffer);
    adv.setFloat64(0, 100, true);
    adv.setFloat64(8, 50, true);
    adv.setFloat64(16, 12, true);
    adv.setFloat64(24, 0, true);
    adv.setFloat64(32, Math.PI * 2, true);
    adv.setUint32(40, 3, true);
    arc0[47] = ARC_FLAG_FULL_CIRCLE;

    const frameBuf = await buildFrame(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'LIN0', payload: lin0 },
      { tag: 'SEG0', payload: seg0 },
      { tag: 'ARC0', payload: arc0 },
    ]);

    const payload = await validateAndIndexXcf(frameBuf, { chunkSize: 32 });
    expect(payload.analyticCounts?.arcs).toBe(1);
    expect(payload.analyticCounts?.segs).toBe(1);
    expect(payload.snapPackBuffer).toBeInstanceOf(ArrayBuffer);
    expect(payload.snapPackBuffer!.byteLength).toBeGreaterThan(40);
    // Standalone JS buffer guarantee (never WebAssembly.Memory.buffer!)
    expect(payload.snapPackBuffer).not.toBe(getWasmMemoryBuffer());
    expect(payload.buffer).not.toBe(getWasmMemoryBuffer());

    const snapScene = new WasmSnapScene();
    try {
      snapScene.mount_slot(0, new Uint8Array(payload.snapPackBuffer!));
      expect(snapScene.slot_count()).toBe(1);

      // Dashed LIN0 at (500,500) was filtered out.
      const miss = snapScene.query_snap(500, 500, 2.0, 0x7f, false, 0, 0, new Uint32Array(0), -1);
      expect(miss.length).toBe(0);

      // Intersection between LIN0 (0,0)->(40,0) and SEG0 (20,-10)->(20,10) at (20, 0).
      const ix = snapScene.query_snap(20.1, 0.1, 1.0, 1 << 4, false, 0, 0, new Uint32Array(0), -1);
      expect(ix.length).toBe(8);
      expect(ix[0]).toBeCloseTo(20, 6);
      expect(ix[1]).toBeCloseTo(0, 6);
      expect(ix[2]).toBe(5); // Intersection

      // Center snap on ARC0 when hovering circumference (112, 50).
      const ctr = snapScene.query_snap(112.1, 50, 1.0, 1 << 2, false, 0, 0, new Uint32Array(0), -1);
      expect(ctr.length).toBe(8);
      expect(ctr[0]).toBeCloseTo(100, 6);
      expect(ctr[1]).toBeCloseTo(50, 6);
      expect(ctr[2]).toBe(3); // Center
    } finally {
      snapScene.free();
    }

    // Same-process SharedXcfWorkerBridge mountScene also returns standalone snapPackBuffer.
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    try {
      const mounted = await bridge.mountScene('doc:lay', frameBuf);
      expect(mounted.snapPackBuffer).toBeInstanceOf(ArrayBuffer);
      expect(mounted.snapPackBuffer).not.toBe(getWasmMemoryBuffer());
      expect(LINE_FLAG_ARC_TESSELLATION).toBe(1 << 4);
    } finally {
      bridge.dispose();
    }
  });
});
