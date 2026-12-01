import { XCF_ENT0_RECORD_BYTES, type XcfIndexedPayload } from 'xcad-wasm-worker';
import type { MarkupAnchor } from './types.js';

export const ZERO_HANDLE_HEX = '0000000000000000';

export interface Ent0EntityRecord {
  entityHandleHex: string;
  handleBigInt: bigint;
  bboxRte: [number, number, number, number];
  bboxWcs: [number, number, number, number];
  geomHash32: number;
  layerId: number;
  entityKind: number;
  viewportId: number;
}

interface Ent0SlotEntry {
  bytes: Uint8Array;
  view: DataView;
  entityCount: number;
  originF64: [number, number];
}

/**
 * Formats an unsigned 64-bit integer handle into a canonical 16-char lowercase hex string
 * without ever passing through IEEE-754 `Number` (zero precision loss above `2^53 - 1`).
 */
export function formatBigUint64Hex(value: bigint): string {
  const masked = value & 0xffff_ffff_ffff_ffffn;
  return masked.toString(16).padStart(16, '0');
}

/**
 * Compact standalone per-slot `ENT0` lookup table mirroring `WasmSnapScene / snapPacks` lifecycle.
 *
 * Concatenates all `chunksByTag.ENT0` slices into a tightly-sized standalone `Uint8Array`
 * (`entities * 32` bytes), immediately releasing references to multi-megabyte raw `XcfIndexedPayload.buffer`
 * frames.
 */
export class Ent0SlotTable {
  private readonly slots = new Map<number, Ent0SlotEntry>();

  /**
   * Concatenates all `ENT0` chunks in `indexed.chunksByTag.ENT0` into a standalone compact buffer
   * for `slotId` (`0` for Compact/LOD0, `tileId + 1` for ProgressiveTile) and returns entity count.
   */
  mountFromIndexed(slotId: number, indexed: XcfIndexedPayload): number {
    const slices = indexed.chunksByTag.ENT0;
    if (!slices || slices.length === 0) {
      this.slots.delete(slotId);
      return 0;
    }
    let totalBytes = 0;
    for (const s of slices) {
      const alignedLen = Math.floor(s.byteLength / XCF_ENT0_RECORD_BYTES) * XCF_ENT0_RECORD_BYTES;
      totalBytes += alignedLen;
    }
    if (totalBytes === 0) {
      this.slots.delete(slotId);
      return 0;
    }
    const compact = new Uint8Array(totalBytes);
    let writeOff = 0;
    for (const s of slices) {
      const alignedLen = Math.floor(s.byteLength / XCF_ENT0_RECORD_BYTES) * XCF_ENT0_RECORD_BYTES;
      if (alignedLen <= 0) continue;
      compact.set(new Uint8Array(indexed.buffer, s.byteOffset, alignedLen), writeOff);
      writeOff += alignedLen;
    }
    return this.mountRawBytes(slotId, compact, indexed.head.originF64);
  }

  /** Mounts pre-concatenated 32-byte-aligned `ENT0` bytes for `slotId`. */
  mountRawBytes(
    slotId: number,
    bytes: Uint8Array,
    originF64: readonly [number, number],
  ): number {
    const entityCount = Math.floor(bytes.byteLength / XCF_ENT0_RECORD_BYTES);
    if (entityCount <= 0) {
      this.slots.delete(slotId);
      return 0;
    }
    const alignedBytes = entityCount * XCF_ENT0_RECORD_BYTES;
    const standalone =
      bytes.byteOffset === 0 && bytes.byteLength === alignedBytes
        ? bytes
        : bytes.slice(0, alignedBytes);
    this.slots.set(slotId, {
      bytes: standalone,
      view: new DataView(standalone.buffer, standalone.byteOffset, standalone.byteLength),
      entityCount,
      originF64: [originF64[0], originF64[1]],
    });
    return entityCount;
  }

  unmountSlot(slotId: number): void {
    this.slots.delete(slotId);
  }

  clear(): void {
    this.slots.clear();
  }

  slotCount(): number {
    return this.slots.size;
  }

  /** Returns total compact bytes retained across all mounted slots. */
  totalByteLength(): number {
    let total = 0;
    for (const entry of this.slots.values()) {
      total += entry.bytes.byteLength;
    }
    return total;
  }

  /**
   * Looks up a 32-byte `XcfEntityRecord` by `(slotId, entityIdx)` using `DataView.getBigUint64`.
   * Returns `null` when out of bounds or slot is not mounted.
   */
  lookup(slotId: number, entityIdx: number): Ent0EntityRecord | null {
    const slot = this.slots.get(slotId);
    if (!slot || entityIdx < 0 || entityIdx >= slot.entityCount) {
      return null;
    }
    const off = entityIdx * XCF_ENT0_RECORD_BYTES;
    const handleBigInt = slot.view.getBigUint64(off, true);
    const minX = slot.view.getFloat32(off + 8, true);
    const minY = slot.view.getFloat32(off + 12, true);
    const maxX = slot.view.getFloat32(off + 16, true);
    const maxY = slot.view.getFloat32(off + 20, true);
    const geomHash32 = slot.view.getUint32(off + 24, true);
    const layerId = slot.view.getUint16(off + 28, true);
    const entityKind = slot.view.getUint8(off + 30);
    const viewportId = slot.view.getUint8(off + 31);
    const [ox, oy] = slot.originF64;

    return {
      entityHandleHex: formatBigUint64Hex(handleBigInt),
      handleBigInt,
      bboxRte: [minX, minY, maxX, maxY],
      bboxWcs: [ox + minX, oy + minY, ox + maxX, oy + maxY],
      geomHash32,
      layerId,
      entityKind,
      viewportId,
    };
  }

  /**
   * Resolves a dual-mode `MarkupAnchor`:
   * - `'entity'` when `hit` resolves to a valid `ENT0` record with `handle != 0n`
   * - `'manual_wcs'` otherwise (blank canvas or synthetic/zero-handle geometry).
   */
  resolveAnchorFromHit(
    hit: { slotId: number; entityIdx: number; viewportId: number } | null,
    pointWcs: readonly [number, number],
  ): MarkupAnchor {
    if (hit) {
      const rec = this.lookup(hit.slotId, hit.entityIdx);
      if (rec && rec.handleBigInt !== 0n) {
        return {
          mode: 'entity',
          entityHandleHex: rec.entityHandleHex,
          viewportId: hit.viewportId || rec.viewportId,
          entityGeomHash32: rec.geomHash32,
          entityBboxWcs: rec.bboxWcs,
          anchorWcs: [pointWcs[0], pointWcs[1]],
        };
      }
    }
    return {
      mode: 'manual_wcs',
      entityHandleHex: ZERO_HANDLE_HEX,
      viewportId: hit?.viewportId ?? 0,
      entityGeomHash32: 0,
      entityBboxWcs: null,
      anchorWcs: [pointWcs[0], pointWcs[1]],
    };
  }
}
