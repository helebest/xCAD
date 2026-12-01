import { describe, expect, it } from 'vitest';
import type { XcfIndexedPayload } from 'xcad-wasm-worker';
import { Ent0SlotTable } from './ent0-table.js';

function makeEnt0Record(
  handle: bigint,
  bboxRte: [number, number, number, number],
  geomHash32: number,
  layerId: number,
  entityKind: number,
  viewportId: number,
): Uint8Array {
  const buf = new ArrayBuffer(32);
  const dv = new DataView(buf);
  dv.setBigUint64(0, handle, true);
  dv.setFloat32(8, bboxRte[0], true);
  dv.setFloat32(12, bboxRte[1], true);
  dv.setFloat32(16, bboxRte[2], true);
  dv.setFloat32(20, bboxRte[3], true);
  dv.setUint32(24, geomHash32 >>> 0, true);
  dv.setUint16(28, layerId, true);
  dv.setUint8(30, entityKind);
  dv.setUint8(31, viewportId);
  return new Uint8Array(buf);
}

describe('Ent0SlotTable', () => {
  it('concatenates multiple ENT0 chunks into a standalone Uint8Array and preserves >2^53 handles as 16-char lowercase hex', () => {
    // Allocate a large backing buffer with two non-contiguous ENT0 chunks to prove multi-chunk concat + independence.
    const backing = new Uint8Array(512);
    const highHandle = 0xfedcba9876543211n; // > 2^53 - 1, would lose precision as JS Number
    const zeroHandle = 0n;
    const rec0 = makeEnt0Record(highHandle, [10, 20, 30, 40], 0xdeadbeef, 3, 2, 1);
    const rec1 = makeEnt0Record(zeroHandle, [1, 2, 3, 4], 0x12345678, 0, 1, 0);
    backing.set(rec0, 64);
    backing.set(rec1, 256);

    const fakeIndexed = {
      buffer: backing.buffer,
      chunksByTag: {
        ENT0: [
          { tag: 'ENT0', byteOffset: 64, byteLength: 32 },
          { tag: 'ENT0', byteOffset: 256, byteLength: 32 },
        ],
      },
      head: {
        wcsExtents: [0, 0, 100, 100],
        originF64: [1000.5, 2000.25],
        ltscale: 1,
        insUnits: 4,
        measurement: 1,
        layoutKind: 0,
        psltscale: 0,
        bgHint: 0,
      },
    } as unknown as XcfIndexedPayload;

    const table = new Ent0SlotTable();
    expect(table.mountFromIndexed(0, fakeIndexed)).toBe(2);
    expect(table.slotCount()).toBe(1);

    // Mutate the original backing buffer to prove Ent0SlotTable made an independent compact copy.
    backing.fill(0xff);

    const e0 = table.lookup(0, 0);
    expect(e0).not.toBeNull();
    expect(e0!.entityHandleHex).toBe('fedcba9876543211');
    expect(e0!.handleBigInt).toBe(highHandle);
    expect(e0!.geomHash32).toBe(0xdeadbeef);
    expect(e0!.layerId).toBe(3);
    expect(e0!.viewportId).toBe(1);
    expect(e0!.bboxWcs).toEqual([1010.5, 2020.25, 1030.5, 2040.25]);

    const e1 = table.lookup(0, 1);
    expect(e1).not.toBeNull();
    expect(e1!.entityHandleHex).toBe('0000000000000000');

    // Dual-mode anchor resolution: non-zero handle -> 'entity'; zero handle or miss -> 'manual_wcs'.
    const entityAnchor = table.resolveAnchorFromHit(
      { slotId: 0, entityIdx: 0, viewportId: 1 },
      [1015, 2025],
    );
    expect(entityAnchor.mode).toBe('entity');
    expect(entityAnchor.entityHandleHex).toBe('fedcba9876543211');
    expect(entityAnchor.viewportId).toBe(1);

    const zeroAnchor = table.resolveAnchorFromHit(
      { slotId: 0, entityIdx: 1, viewportId: 0 },
      [1002, 2003],
    );
    expect(zeroAnchor.mode).toBe('manual_wcs');
    expect(zeroAnchor.entityHandleHex).toBe('0000000000000000');

    const missAnchor = table.resolveAnchorFromHit(null, [50, 60]);
    expect(missAnchor.mode).toBe('manual_wcs');
    expect(missAnchor.anchorWcs).toEqual([50, 60]);

    table.unmountSlot(0);
    expect(table.slotCount()).toBe(0);
    expect(table.lookup(0, 0)).toBeNull();
  });
});
