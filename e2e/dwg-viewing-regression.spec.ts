import fs from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';

const repoRoot = path.resolve(import.meta.dirname, '..');
const classRegistryPath = path.join(
  repoRoot,
  'crates',
  'xcad-dwg-sandbox',
  'src',
  'aec',
  'class_registry.rs',
);

/**
 * Loads canonical external DXF class names at runtime from the single allowlisted
 * `class_registry.rs` source file so zero external class literals appear in `e2e/`.
 */
function loadCanonicalClassNames(): Record<string, string> {
  const src = fs.readFileSync(classRegistryPath, 'utf8');
  const map: Record<string, string> = {};
  const fnMatch = src.match(/pub const fn canonical_dxf_name[\s\S]*?\{([\s\S]*?)\n\s*\}/);
  if (!fnMatch?.[1]) {
    throw new Error('Failed to locate canonical_dxf_name in class_registry.rs');
  }
  const re = /Self::([A-Za-z0-9_]+)\s*=>\s*"([^"]+)"/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(fnMatch[1])) !== null) {
    if (m[1] && m[2]) {
      map[m[1]] = m[2];
    }
  }
  return map;
}

const AEC_CLASS_NAMES = loadCanonicalClassNames();

function className(variant: string): string {
  const name = AEC_CLASS_NAMES[variant];
  if (!name) {
    throw new Error(`Missing canonical DXF class name for AecClassKind::${variant}`);
  }
  return name;
}

let cachedStdClassNames: Record<string, string> | null = null;

function loadCanonicalStdClassNames(): Record<string, string> {
  if (cachedStdClassNames) return cachedStdClassNames;
  const src = fs.readFileSync(classRegistryPath, 'utf8');
  const map: Record<string, string> = {};
  const fnMatch = src.match(
    /pub const fn canonical_std_dxf_name[\s\S]*?match\s+self\s*\{([\s\S]*?)\n\s*\}/,
  );
  if (!fnMatch?.[1]) {
    throw new Error('Failed to locate canonical_std_dxf_name in class_registry.rs');
  }
  const re = /Self::([A-Za-z0-9_]+)\s*=>\s*"([^"]+)"/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(fnMatch[1])) !== null) {
    if (m[1] && m[2]) {
      map[m[1]] = m[2];
    }
  }
  cachedStdClassNames = map;
  return map;
}

function stdClassName(variant: string): string {
  const name = loadCanonicalStdClassNames()[variant];
  if (!name) {
    throw new Error(`Missing canonical DXF class name for StandardAecClassKind::${variant}`);
  }
  return name;
}

class DwgBitWriter {
  private readonly dataBuf: number[] = [];
  private dataBits = 0;
  private readonly strBuf: number[] = [];
  private strBits = 0;
  private readonly handles: number[] = [];

  private static pushBit(buf: number[], bitLen: number, bit: number): number {
    if (bitLen % 8 === 0) {
      buf.push(0);
    }
    if ((bit & 1) !== 0) {
      const idx = bitLen >> 3;
      const shift = 7 - (bitLen & 7);
      buf[idx] = (buf[idx] ?? 0) | (1 << shift);
    }
    return bitLen + 1;
  }

  private static pushBits(buf: number[], bitLen: number, val: number, n: number): number {
    let len = bitLen;
    for (let i = n - 1; i >= 0; i -= 1) {
      len = DwgBitWriter.pushBit(buf, len, (val >>> i) & 1);
    }
    return len;
  }

  private static pushRc(buf: number[], bitLen: number, v: number): number {
    return DwgBitWriter.pushBits(buf, bitLen, v & 0xff, 8);
  }

  private static pushRs(buf: number[], bitLen: number, v: number): number {
    let len = DwgBitWriter.pushRc(buf, bitLen, v & 0xff);
    len = DwgBitWriter.pushRc(buf, len, (v >>> 8) & 0xff);
    return len;
  }

  private static pushBs(buf: number[], bitLen: number, v: number): number {
    if (v === 0) {
      return DwgBitWriter.pushBits(buf, bitLen, 2, 2);
    }
    if (v === 256) {
      return DwgBitWriter.pushBits(buf, bitLen, 3, 2);
    }
    if (v > 0 && v < 256) {
      const len = DwgBitWriter.pushBits(buf, bitLen, 1, 2);
      return DwgBitWriter.pushRc(buf, len, v);
    }
    const len = DwgBitWriter.pushBits(buf, bitLen, 0, 2);
    return DwgBitWriter.pushRs(buf, len, v & 0xffff);
  }

  writeBit(b: number): void {
    this.dataBits = DwgBitWriter.pushBit(this.dataBuf, this.dataBits, b);
  }

  writeRc(v: number): void {
    this.dataBits = DwgBitWriter.pushRc(this.dataBuf, this.dataBits, v);
  }

  writeRs(v: number): void {
    this.dataBits = DwgBitWriter.pushRs(this.dataBuf, this.dataBits, v);
  }

  writeRl(v: number): void {
    this.writeRs(v & 0xffff);
    this.writeRs((v >>> 16) & 0xffff);
  }

  writeRd(v: number): void {
    const ab = new ArrayBuffer(8);
    new DataView(ab).setFloat64(0, v, true);
    const bytes = new Uint8Array(ab);
    for (let i = 0; i < 8; i += 1) {
      this.writeRc(bytes[i] ?? 0);
    }
  }

  writeBs(v: number): void {
    this.dataBits = DwgBitWriter.pushBs(this.dataBuf, this.dataBits, v);
  }

  writeBl(v: number): void {
    if (v === 0) {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 2, 2);
    } else if (v > 0 && v < 256) {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 1, 2);
      this.writeRc(v);
    } else {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 0, 2);
      this.writeRl(v >>> 0);
    }
  }

  writeBd(v: number): void {
    if (Object.is(v, 0)) {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 2, 2);
    } else if (v === 1.0) {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 1, 2);
    } else {
      this.dataBits = DwgBitWriter.pushBits(this.dataBuf, this.dataBits, 0, 2);
      this.writeRd(v);
    }
  }

  write2Rd(x: number, y: number): void {
    this.writeRd(x);
    this.writeRd(y);
  }

  write3Bd(x: number, y: number, z: number): void {
    this.writeBd(x);
    this.writeBd(y);
    this.writeBd(z);
  }

  writeString(s: string): void {
    const units: number[] = [];
    for (let i = 0; i < s.length; i += 1) {
      units.push(s.charCodeAt(i));
    }
    units.push(0);
    this.strBits = DwgBitWriter.pushBs(this.strBuf, this.strBits, units.length);
    for (const u of units) {
      this.strBits = DwgBitWriter.pushRs(this.strBuf, this.strBits, u);
    }
  }

  pushHandle(h: number): void {
    this.handles.push(h);
  }

  writeBasicHeader(unitScale: number): void {
    this.writeRc(2); // kernel_ver = 2
    this.writeBd(unitScale);
  }

  writeCurveLoop2d(isClosed: boolean, verts: Array<[number, number, number]>): void {
    this.writeRc(isClosed ? 1 : 0);
    this.writeBs(verts.length);
    for (const [x, y, bulge] of verts) {
      this.write2Rd(x, y);
      this.writeBd(bulge);
    }
  }

  toDxfProxy(handleHex: string, layer: string, classId: number): string {
    const combined = this.dataBuf.slice();
    let totalBits = this.dataBits;

    if (this.strBits > 0) {
      const strStart = totalBits;
      for (let bitIdx = 0; bitIdx < this.strBits; bitIdx += 1) {
        const b = ((this.strBuf[bitIdx >> 3] ?? 0) >>> (7 - (bitIdx & 7))) & 1;
        totalBits = DwgBitWriter.pushBit(combined, totalBits, b);
      }
      const lenBits = totalBits - strStart;
      if (lenBits < 0x8000) {
        totalBits = DwgBitWriter.pushRs(combined, totalBits, lenBits);
      } else {
        const hi = (lenBits >>> 15) & 0x7fff;
        const lo = (lenBits & 0x7fff) | 0x8000;
        totalBits = DwgBitWriter.pushRs(combined, totalBits, hi);
        totalBits = DwgBitWriter.pushRs(combined, totalBits, lo);
      }
      totalBits = DwgBitWriter.pushBit(combined, totalBits, 1);
    }

    const lines = [
      '0',
      'ACAD_PROXY_ENTITY',
      '5',
      handleHex,
      '100',
      'AcDbEntity',
      '8',
      layer,
      '100',
      'AcDbProxyEntity',
      '90',
      '498',
      '91',
      String(classId),
      '95',
      '27',
      '70',
      '0',
      '93',
      String(totalBits),
    ];
    for (let i = 0; i < combined.length; i += 120) {
      let hex = '';
      const end = Math.min(combined.length, i + 120);
      for (let j = i; j < end; j += 1) {
        hex += (combined[j] ?? 0).toString(16).toUpperCase().padStart(2, '0');
      }
      lines.push('310', hex);
    }
    for (const h of this.handles) {
      lines.push('340', h.toString(16).toUpperCase());
    }
    lines.push('94', '0');
    return lines.join('\r\n');
  }
}

function writePropMapHeader(
  w: DwgBitWriter,
  props: Array<
    | { key: string; kind: 'i32'; val: number }
    | { key: string; kind: 'f64'; val: number }
    | { key: string; kind: 'pt3'; val: [number, number, number] }
  >,
): void {
  w.writeRc(6);
  w.writeBd(100.0);
  w.writeBd(0.0);
  w.writeRc(0);
  w.writeBl(0);
  w.writeString('TDBXDATAMAP_BLOCK_BEGIN_');
  for (const p of props) {
    w.writeString(p.key);
    if (p.kind === 'i32') {
      w.writeBl(3);
      w.writeBl(p.val);
    } else if (p.kind === 'f64') {
      w.writeBl(5);
      w.writeBd(p.val);
    } else {
      w.writeBl(0x4005);
      w.write3Bd(p.val[0], p.val[1], p.val[2]);
    }
  }
  w.writeString('TDBXDATAMAP_BLOCK_END_');
}

function writeEmptyPipeBase(w: DwgBitWriter): void {
  w.writeBs(1);
  w.pushHandle(0);
  w.pushHandle(0);
  w.writeBs(2);
  w.writeBl(0);
  w.writeBl(0);
}

function dxfSolid(
  layer: string,
  aci: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  paperSpace = false,
): string {
  return [
    '0',
    'SOLID',
    '8',
    layer,
    ...(paperSpace ? ['67', '1'] : []),
    '62',
    String(aci),
    '10',
    String(x0),
    '20',
    String(y0),
    '11',
    String(x1),
    '21',
    String(y0),
    '12',
    String(x0),
    '22',
    String(y1),
    '13',
    String(x1),
    '23',
    String(y1),
  ].join('\r\n');
}

function classesSection(variants: string[]): string {
  const lines = ['0', 'SECTION', '2', 'CLASSES'];
  for (const v of variants) {
    lines.push('0', 'CLASS', '1', className(v), '91', '1');
  }
  lines.push('0', 'ENDSEC');
  return lines.join('\r\n');
}

function stdClassesSection(variants: string[], extraRawClasses: readonly string[] = []): string {
  const lines = ['0', 'SECTION', '2', 'CLASSES'];
  for (const v of variants) {
    lines.push('0', 'CLASS', '1', stdClassName(v), '91', '1');
  }
  for (const rawName of extraRawClasses) {
    lines.push('0', 'CLASS', '1', rawName, '91', '1');
  }
  lines.push('0', 'ENDSEC');
  return lines.join('\r\n');
}

/**
 * Non-obfuscated standard ODA R2007+ bitstream writer for `StandardAecClassKind` E2E fixtures.
 * Always writes the exact trailing `has_strings` sentinel bit (`1` + string stream or `0`) so
 * 3-stream zero-remainder invariants (`data_bits_left == 0 && str_bits_left == 0`) hold cleanly.
 */
class StandardOdaBitWriter {
  private readonly dataBuf: number[] = [];
  private dataBits = 0;
  private readonly strBuf: number[] = [];
  private strBits = 0;
  private readonly handles: number[] = [];

  private static pushBit(buf: number[], bitLen: number, bit: number): number {
    if (bitLen % 8 === 0) buf.push(0);
    if ((bit & 1) !== 0) {
      const idx = bitLen >> 3;
      const shift = 7 - (bitLen & 7);
      buf[idx] = (buf[idx] ?? 0) | (1 << shift);
    }
    return bitLen + 1;
  }

  private static pushBits(buf: number[], bitLen: number, val: number, n: number): number {
    let len = bitLen;
    for (let i = n - 1; i >= 0; i -= 1) {
      len = StandardOdaBitWriter.pushBit(buf, len, (val >>> i) & 1);
    }
    return len;
  }

  private static pushRc(buf: number[], bitLen: number, v: number): number {
    return StandardOdaBitWriter.pushBits(buf, bitLen, v & 0xff, 8);
  }

  private static pushRs(buf: number[], bitLen: number, v: number): number {
    let len = StandardOdaBitWriter.pushRc(buf, bitLen, v & 0xff);
    len = StandardOdaBitWriter.pushRc(buf, len, (v >>> 8) & 0xff);
    return len;
  }

  private static pushBs(buf: number[], bitLen: number, v: number): number {
    const u = v & 0xffff;
    if (u === 0) return StandardOdaBitWriter.pushBits(buf, bitLen, 2, 2);
    if (u === 256) return StandardOdaBitWriter.pushBits(buf, bitLen, 3, 2);
    if (u > 0 && u < 256) {
      const len = StandardOdaBitWriter.pushBits(buf, bitLen, 1, 2);
      return StandardOdaBitWriter.pushRc(buf, len, u);
    }
    const len = StandardOdaBitWriter.pushBits(buf, bitLen, 0, 2);
    return StandardOdaBitWriter.pushRs(buf, len, u);
  }

  writeBit(b: number): void {
    this.dataBits = StandardOdaBitWriter.pushBit(this.dataBuf, this.dataBits, b);
  }

  writeRc(v: number): void {
    this.dataBits = StandardOdaBitWriter.pushRc(this.dataBuf, this.dataBits, v);
  }

  writeSrc(v: number): void {
    this.writeRc(v & 0xff);
  }

  writeRs(v: number): void {
    this.dataBits = StandardOdaBitWriter.pushRs(this.dataBuf, this.dataBits, v);
  }

  writeRl(v: number): void {
    this.writeRs(v & 0xffff);
    this.writeRs((v >>> 16) & 0xffff);
  }

  writeRd(v: number): void {
    const ab = new ArrayBuffer(8);
    new DataView(ab).setFloat64(0, v, true);
    const bytes = new Uint8Array(ab);
    for (let i = 0; i < 8; i += 1) {
      this.writeRc(bytes[i] ?? 0);
    }
  }

  writeBs(v: number): void {
    this.dataBits = StandardOdaBitWriter.pushBs(this.dataBuf, this.dataBits, v);
  }

  writeSbs(v: number): void {
    this.writeBs(v & 0xffff);
  }

  writeBl(v: number): void {
    const u = v >>> 0;
    if (u === 0) {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 2, 2);
    } else if (u > 0 && u < 256) {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 1, 2);
      this.writeRc(u);
    } else {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 0, 2);
      this.writeRl(u);
    }
  }

  writeSbl(v: number): void {
    this.writeBl(v >>> 0);
  }

  writeBd(v: number): void {
    if (Object.is(v, 0)) {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 2, 2);
    } else if (v === 1.0) {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 1, 2);
    } else {
      this.dataBits = StandardOdaBitWriter.pushBits(this.dataBuf, this.dataBits, 0, 2);
      this.writeRd(v);
    }
  }

  write2Rd(x: number, y: number): void {
    this.writeRd(x);
    this.writeRd(y);
  }

  write3Bd(x: number, y: number, z: number): void {
    this.writeBd(x);
    this.writeBd(y);
    this.writeBd(z);
  }

  writeString(s: string): void {
    const units: number[] = [];
    for (let i = 0; i < s.length; i += 1) {
      units.push(s.charCodeAt(i));
    }
    units.push(0);
    this.strBits = StandardOdaBitWriter.pushBs(this.strBuf, this.strBits, units.length);
    for (const u of units) {
      this.strBits = StandardOdaBitWriter.pushRs(this.strBuf, this.strBits, u);
    }
  }

  pushHandle(h: number): void {
    this.handles.push(h);
  }

  writeIdArray(ids: readonly number[] = []): void {
    this.writeSbl(ids.length);
    for (const h of ids) {
      this.pushHandle(h);
    }
  }

  writeEmptyPropMap(): void {
    this.writeSbl(0);
  }

  writeEntityBase(
    ver: number,
    opts?: {
      polymorphic?: boolean;
      impTypeId?: number;
      impVer?: number;
      scale?: number;
      elev?: number;
    },
  ): void {
    this.writeRc(ver);
    if (opts?.polymorphic && ver > 1) {
      this.writeSbl(opts.impTypeId ?? 0);
      this.writeRc(opts.impVer ?? 0);
    }
    this.writeEmptyPropMap();
    this.writeBd(opts?.scale ?? 100.0);
    this.writeBd(opts?.elev ?? 0.0);
    this.writeRc(0); // flag_byte
    this.writeIdArray();
    this.writeIdArray();
    if (ver > 0) {
      this.writeBl(0); // extra_flags
    }
  }

  writeCurve2d(pts: ReadonlyArray<readonly [number, number, number]>, isClosed: boolean): void {
    this.writeSbl(pts.length);
    this.writeSrc(isClosed ? 1 : 0);
    for (const [x, y, bulge] of pts) {
      this.write3Bd(x, y, 0.0);
      this.writeBd(bulge);
    }
  }

  writeSymbBase(scale = 100.0): void {
    this.writeEntityBase(0, { scale });
    this.writeRc(0); // sym_ver = 0
    this.writeBs(0); // sym_flags
    this.writeBd(1.0); // sym_scale
    this.pushHandle(0); // style_id1
  }

  writeColumnBase(scale = 100.0, height = 3000.0): void {
    this.writeEntityBase(0, { scale });
    this.writeRc(0); // ver = 0
    this.writeBd(height);
    this.pushHandle(0); // mat_id1
    this.writeRc(0); // mat_flag
    this.writeBd(0.0); // elev
    this.pushHandle(0); // mat_id2
    this.writeIdArray();
    this.writeIdArray();
    this.writeIdArray();
  }

  writeWallBase(leftW: number, rightW: number, scale = 100.0): void {
    this.writeColumnBase(scale, 3000.0);
    this.writeRc(0); // wb_ver = 0
    this.writeBl(0); // wall_type
    this.writeRc(0); // wall_mat
    this.writeBd(leftW);
    this.writeBd(rightW);
    this.writeBd(0.0);
    this.writeBd(0.0);
    this.writeSbl(0); // n_skins
    this.writeIdArray(); // wall_assoc
  }

  writePipeSysBase(
    impTypeId: number,
    normal: readonly [number, number, number] = [0, 0, 1],
    scale = 100.0,
  ): void {
    this.writeEntityBase(2, { polymorphic: true, impTypeId, impVer: 0, scale });
    this.writeRc(0); // ver = 0
    this.writeIdArray();
    this.writeIdArray();
    this.write3Bd(normal[0], normal[1], normal[2]);
    this.writeSbs(1); // sys_code
  }

  writePipeEntityBase(
    impTypeId: number,
    normal: readonly [number, number, number] = [0, 0, 1],
    scale = 100.0,
  ): void {
    this.writePipeSysBase(impTypeId, normal, scale);
    this.writeRc(0); // ver = 0
    this.writeSbl(0); // PipeConnectorArray n = 0
    this.writeSbl(0); // pipe_entity_flag
  }

  writePipeBase(
    impTypeId: number,
    normal: readonly [number, number, number] = [0, 0, 1],
    scale = 100.0,
  ): void {
    this.writePipeEntityBase(impTypeId, normal, scale);
    this.writeRc(0); // ver = 0
    this.writeSbl(0);
    this.writeSbs(0);
  }

  writePipeEquipmentBase(
    impTypeId: number,
    center: readonly [number, number, number],
    scale = 100.0,
  ): void {
    this.writePipeEntityBase(impTypeId, [0, 0, 1], scale);
    this.writeRc(0); // eq_ver = 0
    this.write3Bd(center[0], center[1], center[2]);
    this.writeSbl(0); // eq_flags
  }

  writePipeNodeBase(
    impTypeId: number,
    center: readonly [number, number, number],
    scale = 100.0,
  ): void {
    this.writePipeEquipmentBase(impTypeId, center, scale);
    this.writeRc(0); // node_ver = 0
    this.writeSbl(0); // node_flags
  }

  toDxfProxy(
    handleHex: string,
    layer: string,
    classId: number,
    proxyGraphics?: Uint8Array,
  ): string {
    const combined = this.dataBuf.slice();
    let totalBits = this.dataBits;

    if (this.strBits > 0) {
      const strStart = totalBits;
      for (let bitIdx = 0; bitIdx < this.strBits; bitIdx += 1) {
        const b = ((this.strBuf[bitIdx >> 3] ?? 0) >>> (7 - (bitIdx & 7))) & 1;
        totalBits = StandardOdaBitWriter.pushBit(combined, totalBits, b);
      }
      const lenBits = totalBits - strStart;
      if (lenBits < 0x8000) {
        totalBits = StandardOdaBitWriter.pushRs(combined, totalBits, lenBits);
      } else {
        const hi = (lenBits >>> 15) & 0x7fff;
        const lo = (lenBits & 0x7fff) | 0x8000;
        totalBits = StandardOdaBitWriter.pushRs(combined, totalBits, hi);
        totalBits = StandardOdaBitWriter.pushRs(combined, totalBits, lo);
      }
      totalBits = StandardOdaBitWriter.pushBit(combined, totalBits, 1);
    } else {
      // Explicit R2007+ has_strings = 0 sentinel at bit `num_entity_bits - 1`.
      totalBits = StandardOdaBitWriter.pushBit(combined, totalBits, 0);
    }

    const pushHexChunks = (lines: string[], bytes: Uint8Array | number[]) => {
      for (let i = 0; i < bytes.length; i += 120) {
        let hex = '';
        const end = Math.min(bytes.length, i + 120);
        for (let j = i; j < end; j += 1) {
          hex += (bytes[j] ?? 0).toString(16).toUpperCase().padStart(2, '0');
        }
        lines.push('310', hex);
      }
    };

    const lines = [
      '0',
      'ACAD_PROXY_ENTITY',
      '5',
      handleHex,
      '100',
      'AcDbEntity',
      '8',
      layer,
      '100',
      'AcDbProxyEntity',
      '90',
      '498',
      '91',
      String(classId),
      '95',
      '27',
      '70',
      '0',
    ];
    if (proxyGraphics && proxyGraphics.length > 0) {
      lines.push('92', String(proxyGraphics.length));
      pushHexChunks(lines, proxyGraphics);
    }
    lines.push('93', String(totalBits));
    pushHexChunks(lines, combined);
    for (const h of this.handles) {
      lines.push('340', h.toString(16).toUpperCase());
    }
    lines.push('94', '0');
    return lines.join('\r\n');
  }
}

/** Proxy graphics stream containing ONLY opcode `0x13` (`SelectionMarker`), rejected by the O(k) drawable gate. */
function buildSelectionMarkerOnlyProxy(markerId = 1): Uint8Array {
  const out = new Uint8Array(20);
  const dv = new DataView(out.buffer);
  dv.setUint32(0, 20, true);
  dv.setUint32(4, 0, true);
  dv.setUint32(8, 12, true); // rec_size
  dv.setUint32(12, 0x13, true); // SelectionMarker
  dv.setUint32(16, markerId, true);
  return out;
}

/** Drawable proxy graphics stream with `0x0E` ACI color, `0x14` FillAlways, and `0x07` filled Polygon. */
function buildDrawablePolygonProxy(
  aci: number,
  pts: ReadonlyArray<readonly [number, number, number]>,
): Uint8Array {
  const polyRecSize = 8 + 4 + pts.length * 24;
  const totalLen = 8 + 12 + 12 + polyRecSize;
  const out = new Uint8Array(totalLen);
  const dv = new DataView(out.buffer);
  let off = 0;
  dv.setUint32(off, totalLen, true);
  off += 4;
  dv.setUint32(off, 0, true);
  off += 4;
  // 0x0E Color (ACI)
  dv.setUint32(off, 12, true);
  dv.setUint32(off + 4, 0x0e, true);
  dv.setUint32(off + 8, aci, true);
  off += 12;
  // 0x14 FillType (1 = FillAlways)
  dv.setUint32(off, 12, true);
  dv.setUint32(off + 4, 0x14, true);
  dv.setUint32(off + 8, 1, true);
  off += 12;
  // 0x07 Polygon
  dv.setUint32(off, polyRecSize, true);
  dv.setUint32(off + 4, 0x07, true);
  dv.setUint32(off + 8, pts.length, true);
  off += 12;
  for (const [x, y, z] of pts) {
    dv.setFloat64(off, x, true);
    dv.setFloat64(off + 8, y, true);
    dv.setFloat64(off + 16, z, true);
    off += 24;
  }
  return out;
}

const IDENT_40 = [
  '40',
  '1.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '1.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '0.0',
  '40',
  '1.0',
  '40',
  '0.0',
].join('\r\n');

interface RegionColorStats {
  total: number;
  redCount: number;
  greenCount: number;
  blueCount: number;
  darkCount: number;
  nonBgCount: number;
}

async function waitForDrawingSettled(
  page: Page,
  expectedTitle?: string,
  expectedLayoutName?: string,
): Promise<void> {
  await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
  await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
  if (expectedTitle) {
    await expect(page.getByTestId('active-drawing-title')).toContainText(expectedTitle);
  }
  if (expectedLayoutName) {
    await expect(page.getByTestId('layout-readout')).toHaveText(expectedLayoutName);
  }
}

async function sampleCanvasRegion(
  page: Page,
  normRect: { x: number; y: number; w: number; h: number },
  bgRef: { r: number; g: number; b: number } = { r: 17, g: 19, b: 24 },
): Promise<RegionColorStats> {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );

  return page.evaluate(
    ({ rect, bg }) => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas is missing or zero-sized');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D scratch context unavailable');
      ctx.drawImage(canvas, 0, 0);

      const x0 = Math.max(0, Math.floor(rect.x * canvas.width));
      const y0 = Math.max(0, Math.floor(rect.y * canvas.height));
      const rw = Math.max(1, Math.min(canvas.width - x0, Math.floor(rect.w * canvas.width)));
      const rh = Math.max(1, Math.min(canvas.height - y0, Math.floor(rect.h * canvas.height)));
      const data = ctx.getImageData(x0, y0, rw, rh).data;

      let total = 0;
      let redCount = 0;
      let greenCount = 0;
      let blueCount = 0;
      let darkCount = 0;
      let nonBgCount = 0;

      for (let i = 0; i < data.length; i += 4) {
        const r = data[i] ?? 0;
        const g = data[i + 1] ?? 0;
        const b = data[i + 2] ?? 0;
        total += 1;
        if (r > 180 && g < 80 && b < 80) redCount += 1;
        if (g > 180 && r < 80 && b < 80) greenCount += 1;
        if (b > 180 && r < 80 && g < 80) blueCount += 1;
        const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if (luma < 45) darkCount += 1;
        const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
        if (dist > 30) nonBgCount += 1;
      }

      return { total, redCount, greenCount, blueCount, darkCount, nonBgCount };
    },
    { rect: normRect, bg: bgRef },
  );
}

async function uploadBuffer(page: Page, name: string, buffer: Buffer): Promise<void> {
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/octet-stream',
    buffer,
  });
}

async function assertSearchHit(page: Page, query: string): Promise<void> {
  await page.getByTestId('search-input').fill(query);
  await expect(page.getByTestId('search-results-list').locator('li')).toHaveCount(1);
  await expect(page.getByTestId('search-result-0')).toContainText(query);
}

async function assertSearchMiss(page: Page, query: string): Promise<void> {
  await page.getByTestId('search-input').fill(query);
  await expect(page.getByTestId('search-empty')).toBeVisible();
  await expect(page.getByTestId('search-result-0')).toHaveCount(0);
}

// ============================================================================
// Synthetic DXF Builders Covering R01-R12
// ============================================================================

/**
 * R01 + R02 + R08 fixture:
 * - Main plan occupies [0..300000, 0..40000] (lower plan) & [0..300000, 160000..200000] (upper plan)
 *   with >= 70 entities across all 4 outer quadrants, leaving an empty central band Y in [45000..155000].
 * - Stray OUTLIER_BLK INSERT at (2.62e9, -2.62e9) must be excluded from Model wcsExtents (R01).
 * - Nested XCLIP (SPATIAL_FILTER, $XCLIPFRAME=0) clips out gap solid & "XCLIP_GAP_LEAK" text (R02).
 * - MultiLeader (ml_ver=3, unit_scale=100, shelf_pt=(15000, 15000)) with trailing (3.0, -1000.0, 3u8)
 *   sentinel stays anchored on shelf_pt instead of flinging +100000 mm into the central empty band (R08).
 */
function buildR01R02R08Dxf(): Buffer {
  const mainEnts: string[] = [];
  // Four bright corner plan solids so all 4 canvas quadrants render strong non-bg pixels.
  mainEnts.push(dxfSolid('0', 1, 5_000, 165_000, 115_000, 195_000)); // Upper-left (Red)
  mainEnts.push(dxfSolid('0', 3, 185_000, 165_000, 295_000, 195_000)); // Upper-right (Green)
  mainEnts.push(dxfSolid('0', 5, 5_000, 5_000, 115_000, 35_000)); // Lower-left (Blue)
  mainEnts.push(dxfSolid('0', 2, 185_000, 5_000, 295_000, 35_000)); // Lower-right (Yellow)

  // Dense lower/upper plan lines (>= 70 entities) so robust entity extents discards the 2.62e9 outlier.
  for (let i = 0; i < 36; i += 1) {
    const yLo = 2_000 + i * 1_000;
    const yHi = 162_000 + i * 1_000;
    mainEnts.push(
      ['0', 'LINE', '8', '0', '10', '0', '20', String(yLo), '11', '300000', '21', String(yLo)].join(
        '\r\n',
      ),
    );
    mainEnts.push(
      ['0', 'LINE', '8', '0', '10', '0', '20', String(yHi), '11', '300000', '21', String(yHi)].join(
        '\r\n',
      ),
    );
  }

  // R08 MultiLeader with trailing (3.0, -1000.0, 3u8) sentinel.
  const wMl = new DwgBitWriter();
  wMl.writeBasicHeader(100.0);
  wMl.writeRc(1);
  wMl.pushHandle(0);
  wMl.writeBd(15.0);
  wMl.writeRc(3); // ml_ver = 3
  wMl.writeRc(0);
  wMl.write2Rd(15_000.0, 15_000.0);
  wMl.writeBd(250.0); // 25000 mm shelf inside lower plan
  wMl.writeRc(1); // arrow_type before top_str
  wMl.writeString('ANCHORED_LEADER');
  wMl.writeString('SHELF_OK');
  wMl.writeRc(1);
  wMl.write2Rd(10_000.0, 8_000.0);
  wMl.writeBd(3.0);
  wMl.writeBd(-1000.0); // sentinel tail!
  wMl.writeRc(3);
  mainEnts.push(wMl.toDxfProxy('801', '0', 500));

  // R02 Nested XCLIP wrapper INSERT
  mainEnts.push(
    ['0', 'INSERT', '5', '200', '8', '0', '2', 'OUTER_CLIP_WRAP', '10', '0', '20', '0', '30', '0'].join(
      '\r\n',
    ),
  );

  // R01 Astronomical 2.62e9 outlier INSERT
  mainEnts.push(
    [
      '0',
      'INSERT',
      '5',
      '300',
      '8',
      '0',
      '2',
      'OUTLIER_BLK',
      '10',
      '2620000000',
      '20',
      '-2620000000',
      '30',
      '0',
    ].join('\r\n'),
  );

  const dxf = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$ACADVER',
    '1',
    'AC1021',
    '9',
    '$XCLIPFRAME',
    '280',
    '0',
    '0',
    'ENDSEC',
    classesSection(['MultiLeader']),
    '0',
    'SECTION',
    '2',
    'BLOCKS',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'OUTLIER_BLK',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    dxfSolid('0', 1, 0, 0, 1000, 1000),
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'INNER_CLIP_SRC',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    // Geometry strictly inside the clipped-out central band [55000..145000]: MUST NOT leak!
    dxfSolid('0', 1, 40_000, 55_000, 260_000, 145_000),
    '0',
    'LINE',
    '8',
    '0',
    '10',
    '150000',
    '20',
    '0',
    '11',
    '150000',
    '21',
    '200000',
    '0',
    'TEXT',
    '8',
    '0',
    '10',
    '100000',
    '20',
    '95000',
    '40',
    '5000',
    '1',
    'XCLIP_GAP_LEAK',
    // Retained texts inside lower & upper clipped regions: MUST remain searchable!
    '0',
    'TEXT',
    '8',
    '0',
    '10',
    '125000',
    '20',
    '15000',
    '40',
    '2500',
    '1',
    'LOWER_KEEP',
    '0',
    'TEXT',
    '8',
    '0',
    '10',
    '125000',
    '20',
    '175000',
    '40',
    '2500',
    '1',
    'UPPER_KEEP',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'OUTER_CLIP_WRAP',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'INSERT',
    '5',
    '210',
    '102',
    '{ACAD_XDICTIONARY',
    '360',
    '211',
    '102',
    '}',
    '8',
    '0',
    '2',
    'INNER_CLIP_SRC',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'INSERT',
    '5',
    '220',
    '102',
    '{ACAD_XDICTIONARY',
    '360',
    '221',
    '102',
    '}',
    '8',
    '0',
    '2',
    'INNER_CLIP_SRC',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'ENDBLK',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    ...mainEnts,
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'OBJECTS',
    '0',
    'DICTIONARY',
    '5',
    '211',
    '100',
    'AcDbDictionary',
    '3',
    'ACAD_FILTER',
    '350',
    '212',
    '0',
    'DICTIONARY',
    '5',
    '212',
    '100',
    'AcDbDictionary',
    '3',
    'SPATIAL',
    '350',
    '213',
    '0',
    'SPATIAL_FILTER',
    '5',
    '213',
    '100',
    'AcDbFilter',
    '100',
    'AcDbSpatialFilter',
    '70',
    '2',
    '10',
    '0.0',
    '20',
    '0.0',
    '10',
    '300000.0',
    '20',
    '40000.0',
    '71',
    '1',
    '72',
    '0',
    '73',
    '0',
    IDENT_40,
    IDENT_40,
    '290',
    '0',
    '0',
    'DICTIONARY',
    '5',
    '221',
    '100',
    'AcDbDictionary',
    '3',
    'ACAD_FILTER',
    '350',
    '222',
    '0',
    'DICTIONARY',
    '5',
    '222',
    '100',
    'AcDbDictionary',
    '3',
    'SPATIAL',
    '350',
    '223',
    '0',
    'SPATIAL_FILTER',
    '5',
    '223',
    '100',
    'AcDbFilter',
    '100',
    'AcDbSpatialFilter',
    '70',
    '2',
    '10',
    '0.0',
    '20',
    '160000.0',
    '10',
    '300000.0',
    '20',
    '200000.0',
    '71',
    '1',
    '72',
    '0',
    '73',
    '0',
    IDENT_40,
    IDENT_40,
    '290',
    '0',
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');

  return Buffer.from(dxf, 'utf8');
}

/**
 * R03 + R05 + R06 fixture:
 * - Layout span [0..100000, 0..100000].
 * - R05: Thin yellow wide LWPOLYLINE (const_width=80) isolated along Y=50000 (middle band)
 *   so full-extents zoom proves 1px LIN0 hairline backup remains visible (`nonBgCount > 0`),
 *   plus complex LTYPE upright embedded text "BC".
 * - R03: Scaled block OCS HATCH + Sheet schedule table with mode==2 grid & ^B{BLOCK=...} ("ALE").
 * - R06: Dimension2 + Style=0 trough CableTray + EFitting + 0.001x meter Equipment.
 */
function buildR03R05R06Dxf(): Buffer {
  // Sheet (R03)
  const wSh = new DwgBitWriter();
  wSh.writeBasicHeader(150.0);
  wSh.writeRc(4);
  wSh.writeRc(1);
  wSh.writeRc(0);
  for (let i = 0; i < 3; i += 1) {
    wSh.writeRc(1);
    wSh.writeRc(1);
    wSh.writeBs(0);
    wSh.pushHandle(0);
    wSh.writeBd(0.0);
  }
  wSh.writeRc(1);
  wSh.writeRc(1);
  wSh.writeRc(2);
  wSh.writeRc(0);
  wSh.writeBd(7.0);
  wSh.writeRc(0);
  wSh.writeRc(1);
  wSh.writeBs(0);
  wSh.writeRc(1);
  wSh.writeRc(0);
  wSh.writeString('');
  wSh.writeRc(1);
  wSh.writeRc(0);
  wSh.writeBs(2);
  for (let i = 0; i < 2; i += 1) {
    wSh.writeRc(1);
    wSh.writeRc(1);
    wSh.writeRc(0);
    wSh.writeRc(1);
    wSh.writeRc(2);
    wSh.writeRc(0);
    wSh.writeBd(12.0);
  }
  wSh.writeBs(2);
  for (let i = 0; i < 2; i += 1) {
    wSh.writeRc(1);
    wSh.writeRc(1);
    wSh.writeRc(2);
    wSh.writeRc(0);
    wSh.writeBd(7.0);
    wSh.writeRc(0);
  }
  wSh.writeBs(0);
  for (const txt of [
    '^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXT$=ALE;$TEXTSTYLE$=_TEL_ATTDEF;}',
    'SCHED-OK',
    'R1',
    'R2',
  ]) {
    wSh.writeRc(1);
    wSh.writeBs(0);
    wSh.writeRc(1);
    wSh.writeRc(0);
    wSh.writeString(txt);
  }
  wSh.writeBd(7.0);
  wSh.writeRc(7);
  wSh.write3Bd(60_000.0, 5_000.0, 0.0);
  wSh.writeBd(0.0);
  wSh.writeRc(0);

  // Dimension2 (R06)
  const wDim = new DwgBitWriter();
  wDim.writeBasicHeader(150.0);
  wDim.writeRc(1);
  wDim.write3Bd(5_000.0, 12_000.0, 0.0);
  wDim.writeBd(0.0);
  wDim.writeBd(-15.0);
  wDim.pushHandle(0);
  wDim.writeBs(2);
  wDim.writeBd(8400.0);
  wDim.writeBd(8400.0);
  wDim.writeBs(0);

  // Trough CableTray (R06)
  const wTray = new DwgBitWriter();
  writePropMapHeader(wTray, [
    { key: 'Start$point3d', kind: 'pt3', val: [5_000.0, 80_000.0, 0.0] },
    { key: 'End$point3d', kind: 'pt3', val: [20_000.0, 80_000.0, 0.0] },
    { key: 'B$double', kind: 'f64', val: 600.0 },
    { key: 'Style$int', kind: 'i32', val: 0 },
    { key: 'SegShow$int', kind: 'i32', val: 1 },
  ]);
  writeEmptyPipeBase(wTray);
  wTray.writeBs(1);

  // EFitting (R06)
  const wEf = new DwgBitWriter();
  writePropMapHeader(wEf, [
    { key: 'Mid$point3d', kind: 'pt3', val: [22_000.0, 80_000.0, 0.0] },
    { key: 'connectPoint1$point3d', kind: 'pt3', val: [24_000.0, 80_000.0, 0.0] },
    { key: 'connectPoint2$point3d', kind: 'pt3', val: [20_000.0, 80_000.0, 0.0] },
    { key: 'connectPoint3$point3d', kind: 'pt3', val: [22_000.0, 82_000.0, 0.0] },
    { key: 'MajBrB$double', kind: 'f64', val: 600.0 },
    { key: 'db3$double', kind: 'f64', val: 300.0 },
  ]);

  // Meter-unit Equipment (R06: unit_scale=0.5 < 5.0 -> 0.001x inside 1000x METER_HOST_BLK -> 1:1 mm)
  const wEq = new DwgBitWriter();
  wEq.writeBasicHeader(0.5);
  wEq.writeRc(1);
  wEq.writeRc(1);
  wEq.writeRc(1);
  for (const b of [1, 0, 1, 0, 0]) {
    wEq.writeRc(b);
  }
  wEq.writeBd(0.0);
  wEq.write3Bd(15.0, 30.0, 0.0); // 15m, 30m -> WCS (15000, 30000) inside 1000x parent block
  wEq.write3Bd(1.0, 0.0, 0.0);
  wEq.pushHandle(0);
  wEq.pushHandle(0x3001);

  const dxf = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$ACADVER',
    '1',
    'AC1021',
    '0',
    'ENDSEC',
    classesSection(['Sheet', 'Dimension2', 'CableTray', 'EFitting', 'Equipment']),
    '0',
    'SECTION',
    '2',
    'TABLES',
    '0',
    'TABLE',
    '2',
    'LTYPE',
    '0',
    'LTYPE',
    '2',
    'WIRE_BC',
    '70',
    '0',
    '3',
    'Wire BC',
    '72',
    '65',
    '73',
    '2',
    '40',
    '8000.0',
    '49',
    '4000.0',
    '74',
    '0',
    '49',
    '-4000.0',
    '74',
    '10',
    '75',
    '0',
    '340',
    '55',
    '46',
    '1.0',
    '50',
    '0.0',
    '44',
    '-1000.0',
    '45',
    '-400.0',
    '9',
    'BC',
    '0',
    'ENDTAB',
    '0',
    'TABLE',
    '2',
    'STYLE',
    '0',
    'STYLE',
    '5',
    '55',
    '2',
    'LtTTF',
    '70',
    '0',
    '40',
    '800.0',
    '41',
    '0.8',
    '50',
    '0.0',
    '3',
    'simhei.ttf',
    '4',
    '',
    '1001',
    'ACAD',
    '1000',
    'SimHei',
    '1071',
    '0',
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'BLOCKS',
    '0',
    'BLOCK',
    '5',
    '301',
    '330',
    '302',
    '8',
    '0',
    '2',
    'UnitEquipBox',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'LINE',
    '8',
    '0',
    '10',
    '-0.65',
    '20',
    '0',
    '11',
    '0.65',
    '21',
    '0',
    '0',
    'LINE',
    '8',
    '0',
    '10',
    '-0.65',
    '20',
    '0.65',
    '11',
    '0.65',
    '21',
    '0.65',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'HATCH_BLK',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'HATCH',
    '8',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '210',
    '0',
    '220',
    '0',
    '230',
    '1',
    '2',
    'ANSI31',
    '70',
    '0',
    '71',
    '0',
    '91',
    '1',
    '92',
    '2',
    '72',
    '0',
    '73',
    '1',
    '93',
    '4',
    '10',
    '0',
    '20',
    '0',
    '10',
    '100',
    '20',
    '0',
    '10',
    '100',
    '20',
    '100',
    '10',
    '0',
    '20',
    '100',
    '75',
    '0',
    '76',
    '1',
    '52',
    '0',
    '41',
    '1.0',
    '77',
    '0',
    '78',
    '1',
    '53',
    '45.0',
    '43',
    '0.0',
    '44',
    '0.0',
    '45',
    '-15.0',
    '46',
    '15.0',
    '79',
    '0',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '5',
    '3000',
    '330',
    '3001',
    '8',
    '0',
    '2',
    'EQUIP_SYM_MM',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    dxfSolid('0', 6, -4000, -4000, 4000, 4000),
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '5',
    '3010',
    '330',
    '3011',
    '8',
    '0',
    '2',
    'METER_HOST_BLK',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    wEq.toDxfProxy('614', '0', 504),
    '0',
    'ENDBLK',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    // Layout outer corners [0..100000, 0..100000]
    '0',
    'LINE',
    '8',
    '0',
    '10',
    '0',
    '20',
    '0',
    '11',
    '100000',
    '21',
    '0',
    '0',
    'LINE',
    '8',
    '0',
    '10',
    '0',
    '20',
    '100000',
    '11',
    '100000',
    '21',
    '100000',
    // R05 Thin yellow wide LWPOLYLINE isolated at Y=50000 (width=80 under 100k span!)
    '0',
    'LWPOLYLINE',
    '8',
    '0',
    '62',
    '2',
    '70',
    '0',
    '90',
    '2',
    '43',
    '80.0',
    '10',
    '5000',
    '20',
    '50000',
    '10',
    '95000',
    '20',
    '50000',
    // R05 Complex LTYPE upright embedded text "BC" on reversed line
    '0',
    'LINE',
    '8',
    '0',
    '6',
    'WIRE_BC',
    '10',
    '85000',
    '20',
    '85000',
    '11',
    '45000',
    '21',
    '85000',
    // R03 Scaled block OCS HATCH (placed at x=[35000..50000], y=[16000..31000], isolated from R06)
    '0',
    'INSERT',
    '8',
    '0',
    '2',
    'HATCH_BLK',
    '10',
    '35000',
    '20',
    '16000',
    '30',
    '0',
    '41',
    '150.0',
    '42',
    '150.0',
    '43',
    '1.0',
    // R06 Meter-unit Equipment parent block scaled 1000x (meter -> mm)
    '0',
    'INSERT',
    '8',
    '0',
    '2',
    'METER_HOST_BLK',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '41',
    '1000.0',
    '42',
    '1000.0',
    '43',
    '1.0',
    wSh.toDxfProxy('610', '0', 500),
    wDim.toDxfProxy('611', '0', 501),
    wTray.toDxfProxy('612', '0', 502),
    wEf.toDxfProxy('613', '0', 503),
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');

  return Buffer.from(dxf, 'utf8');
}

/**
 * R04 + R09 + R10 + R11 + R12 fixture:
 * - R04: $ATTMODE=1 (hidden ATTRIB excluded, visible ATTRIB indexed) & $MIRRTEXT=0 ("2400*5300").
 * - R09: MultiLeader on DASH layer with multiline \r\n + \U+00B3 ("L:250m³/h").
 * - R10: Elevation with dual-elevation "-5.800&218.500" -> "-5.800 218.500" and world-unit height 350.
 * - R11: Vertical Arrow (90 deg) with world-unit height 700, "0.5%%%", bottom "下".
 * - R12: Vertical Wall + Opening with block2d_id (DOOR_2D_DOUBLE), explicit dp (+393.5, +8.0), "FM-1522".
 */
function buildR04R09ToR12Dxf(): Buffer {
  // R09 MultiLeader
  const wMl = new DwgBitWriter();
  wMl.writeBasicHeader(100.0);
  wMl.writeRc(1);
  wMl.pushHandle(0);
  wMl.writeBd(3.0);
  wMl.writeRc(3);
  wMl.writeRc(0);
  wMl.write2Rd(2_000.0, 8_000.0);
  wMl.writeBd(40.0);
  wMl.writeRc(1);
  wMl.writeString('FAN-10');
  wMl.writeString('WALL FAN\r\nL:250m\\U+00B3/h\r\nP:180Pa');
  wMl.writeRc(1);
  wMl.write2Rd(1_000.0, 6_500.0);
  wMl.writeBd(1.5);
  wMl.writeBd(-1000.0);
  wMl.writeRc(3);

  // R10 Elevation
  const wEl = new DwgBitWriter();
  wEl.writeBasicHeader(100.0);
  wEl.writeRc(1);
  wEl.pushHandle(0);
  wEl.writeBd(350.0);
  wEl.writeRc(2);
  wEl.writeRc(0);
  wEl.write2Rd(8_000.0, 8_000.0);
  wEl.writeString('-5.800&218.500');
  wEl.writeBd(-5.8);
  wEl.writeBd(1000.0);

  // R11 Vertical Arrow
  const wAr = new DwgBitWriter();
  wAr.writeBasicHeader(100.0);
  wAr.writeRc(1);
  wAr.pushHandle(0);
  wAr.writeBd(700.0);
  wAr.writeRc(4);
  wAr.writeRc(1);
  wAr.writeString('0.5%%%');
  wAr.write3Bd(14_000.0, 4_000.0, 0.0);
  wAr.writeCurveLoop2d(false, [
    [14_000.0, 2_000.0, 0.0],
    [14_000.0, 6_000.0, 0.0],
  ]);
  wAr.writeBd(3.0);
  wAr.writeRc(0);
  wAr.writeBd(0.005);
  wAr.writeBit(1);
  wAr.writeString('下');
  wAr.write3Bd(14_000.0, 4_000.0, 0.0);

  // R12 Vertical Wall + Opening
  const wWall = new DwgBitWriter();
  wWall.writeBasicHeader(100.0);
  wWall.writeRc(2);
  wWall.write3Bd(18_000.0, 1_000.0, 0.0);
  wWall.write3Bd(18_000.0, 6_000.0, 0.0);
  wWall.writeBd(0.0);
  wWall.writeBl(0);
  wWall.writeBd(100.0);
  wWall.writeBd(100.0);
  wWall.writeBd(3000.0);
  for (let i = 0; i < 6; i += 1) {
    wWall.pushHandle(0);
  }
  wWall.writeRc(0);
  wWall.writeBs(1);
  wWall.pushHandle(0xc02);
  wWall.writeRc(0);
  wWall.writeRc(0);

  const wOp = new DwgBitWriter();
  wOp.writeBasicHeader(100.0);
  wOp.writeRc(4);
  wOp.write3Bd(18_000.0, 3_500.0, 0.0);
  wOp.writeBd(1500.0);
  wOp.writeBd(2200.0);
  wOp.writeBd(0.0);
  wOp.writeBd(0.0);
  wOp.writeRc(0);
  wOp.writeRc(0);
  wOp.writeBd(0.5);
  wOp.writeString('FM-1522');
  wOp.pushHandle(0x410e);
  wOp.pushHandle(0);
  wOp.write3Bd(18_393.5, 3_508.0, 0.0);
  wOp.pushHandle(0xc01);
  wOp.writeBs(0);
  wOp.writeBd(1.2);
  for (let i = 0; i < 5; i += 1) {
    wOp.pushHandle(0);
  }
  wOp.writeBd(0.0);
  wOp.writeBd(0.0);
  wOp.writeBd(0.0);
  wOp.writeBd(0.0);
  wOp.writeBs(0);
  wOp.writeBl(0);
  wOp.writeBs(0);
  wOp.writeBit(0); // hide_label = false (show label)

  const dxf = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$ACADVER',
    '1',
    'AC1021',
    '9',
    '$MIRRTEXT',
    '70',
    '0',
    '9',
    '$ATTMODE',
    '70',
    '1',
    '0',
    'ENDSEC',
    classesSection(['MultiLeader', 'Elevation', 'Arrow', 'Wall', 'Opening']),
    '0',
    'SECTION',
    '2',
    'TABLES',
    '0',
    'TABLE',
    '2',
    'LTYPE',
    '0',
    'LTYPE',
    '2',
    'DASH',
    '70',
    '0',
    '3',
    'Dash',
    '72',
    '65',
    '73',
    '2',
    '40',
    '175.0',
    '49',
    '125.0',
    '74',
    '0',
    '49',
    '-50.0',
    '74',
    '0',
    '0',
    'ENDTAB',
    '0',
    'TABLE',
    '2',
    'LAYER',
    '0',
    'LAYER',
    '5',
    '10',
    '2',
    '0',
    '70',
    '0',
    '62',
    '7',
    '6',
    'CONTINUOUS',
    '0',
    'LAYER',
    '5',
    '11',
    '2',
    'P-DRAIN',
    '70',
    '0',
    '62',
    '3',
    '6',
    'DASH',
    '0',
    'ENDTAB',
    '0',
    'TABLE',
    '2',
    'STYLE',
    '0',
    'STYLE',
    '5',
    '41',
    '2',
    'CJK_TTF',
    '70',
    '0',
    '40',
    '0.0',
    '41',
    '0.7',
    '50',
    '0.0',
    '3',
    'simhei.ttf',
    '4',
    '',
    '1001',
    'ACAD',
    '1000',
    'SimHei',
    '1071',
    '0',
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'BLOCKS',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'BAY_BLK',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'TEXT',
    '8',
    '0',
    '10',
    '0',
    '20',
    '0',
    '40',
    '500',
    '41',
    '0.7',
    '7',
    'CJK_TTF',
    '1',
    '2400*5300',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '8',
    '0',
    '2',
    'TAG_BLK',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'CIRCLE',
    '8',
    '0',
    '10',
    '0',
    '20',
    '0',
    '40',
    '200',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '5',
    '410D',
    '330',
    '410E',
    '8',
    '0',
    '2',
    'DOOR_2D_DOUBLE',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '0',
    'LINE',
    '8',
    '0',
    '62',
    '4',
    '10',
    '-0.5',
    '20',
    '0',
    '11',
    '-0.5',
    '21',
    '0.5',
    '0',
    'LINE',
    '8',
    '0',
    '62',
    '4',
    '10',
    '0.5',
    '20',
    '0',
    '11',
    '0.5',
    '21',
    '0.5',
    '0',
    'ENDBLK',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    // R04 mirrored INSERT
    '0',
    'INSERT',
    '8',
    '0',
    '2',
    'BAY_BLK',
    '10',
    '4000',
    '20',
    '2000',
    '30',
    '0',
    '41',
    '-1.0',
    '42',
    '1.0',
    '43',
    '1.0',
    // R04 INSERT with visible + hidden ATTRIB
    '0',
    'INSERT',
    '8',
    '0',
    '66',
    '1',
    '2',
    'TAG_BLK',
    '10',
    '8000',
    '20',
    '2000',
    '30',
    '0',
    '0',
    'ATTRIB',
    '8',
    '0',
    '10',
    '8000',
    '20',
    '2400',
    '40',
    '350',
    '1',
    'VIS_ATTR_OK',
    '2',
    'VIS',
    '70',
    '0',
    '0',
    'ATTRIB',
    '8',
    '0',
    '10',
    '8000',
    '20',
    '1600',
    '40',
    '350',
    '1',
    'HID_ATTR_SECRET',
    '2',
    'HID',
    '70',
    '1',
    '0',
    'SEQEND',
    '8',
    '0',
    wMl.toDxfProxy('901', 'P-DRAIN', 500),
    wEl.toDxfProxy('A01', 'P-DRAIN', 501),
    wAr.toDxfProxy('B01', 'P-DRAIN', 502),
    wWall.toDxfProxy('C01', '0', 503),
    wOp.toDxfProxy('C02', '0', 504),
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');

  return Buffer.from(dxf, 'utf8');
}

/**
 * R07 Paper-space multi-viewport fixture with $PEXTMIN/$PEXTMAX and rectangular + polygonal VPC0 clips.
 */
function buildR07PaperMultiViewportDxf(): Buffer {
  const dxf = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$ACADVER',
    '1',
    'AC1021',
    '9',
    '$PEXTMIN',
    '10',
    '0.0',
    '20',
    '0.0',
    '30',
    '0.0',
    '9',
    '$PEXTMAX',
    '10',
    '250.0',
    '20',
    '100.0',
    '30',
    '0.0',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'TABLES',
    '0',
    'TABLE',
    '2',
    'LAYER',
    '0',
    'LAYER',
    '2',
    '0',
    '70',
    '0',
    '62',
    '7',
    '6',
    'CONTINUOUS',
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    dxfSolid('0', 1, -400, -400, 400, 400, false),
    '0',
    'LWPOLYLINE',
    '5',
    'C1',
    '8',
    '0',
    '67',
    '1',
    '62',
    '8',
    '90',
    '3',
    '70',
    '1',
    '10',
    '150',
    '20',
    '0',
    '10',
    '250',
    '20',
    '0',
    '10',
    '200',
    '20',
    '100',
    '0',
    'VIEWPORT',
    '5',
    'A1',
    '8',
    '0',
    '67',
    '1',
    '68',
    '2',
    '69',
    '2',
    '10',
    '50',
    '20',
    '50',
    '40',
    '100',
    '41',
    '100',
    '12',
    '0',
    '22',
    '0',
    '45',
    '100',
    '0',
    'VIEWPORT',
    '5',
    'A2',
    '8',
    '0',
    '67',
    '1',
    '68',
    '2',
    '69',
    '3',
    '10',
    '200',
    '20',
    '50',
    '40',
    '100',
    '41',
    '100',
    '12',
    '0',
    '22',
    '0',
    '45',
    '100',
    '340',
    'C1',
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');
  return Buffer.from(dxf, 'utf8');
}

// ============================================================================
// Playwright Chromium WebGL2 Regression Suite (R01-R12)
// ============================================================================

test.describe('xCAD DWG/DXF Viewing Parity Regression Suite (R01-R12)', () => {
  test('R01 + R02 + R08: outlier-resistant Model extents fills quadrants while XCLIP gap and MultiLeader sentinel band remain pixel-clean', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/');
    await uploadBuffer(page, 'r01_r02_r08_extents_xclip_ml.dxf', buildR01R02R08Dxf());
    await waitForDrawingSettled(page, 'r01_r02_r08_extents_xclip_ml.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // R01: Model extents excludes 2.62e9 outlier so all 4 primary quadrants render non-bg plan geometry.
    const topLeft = await sampleCanvasRegion(page, { x: 0.2, y: 0.08, w: 0.25, h: 0.18 });
    const topRight = await sampleCanvasRegion(page, { x: 0.55, y: 0.08, w: 0.25, h: 0.18 });
    const botLeft = await sampleCanvasRegion(page, { x: 0.2, y: 0.74, w: 0.25, h: 0.18 });
    const botRight = await sampleCanvasRegion(page, { x: 0.55, y: 0.74, w: 0.25, h: 0.18 });
    expect(topLeft.nonBgCount).toBeGreaterThan(200);
    expect(topRight.nonBgCount).toBeGreaterThan(200);
    expect(botLeft.nonBgCount).toBeGreaterThan(200);
    expect(botRight.nonBgCount).toBeGreaterThan(200);

    // R02 + R08: Central gap band between upper & lower plans must have STRICTLY 0 non-background pixels
    // (proving 0 XCLIP leaks AND 0 MultiLeader -1000.0 stray texts flung into the gap!).
    const centerGap = await sampleCanvasRegion(page, { x: 0.15, y: 0.4, w: 0.7, h: 0.2 });
    expect(centerGap.nonBgCount).toBe(0);

    // Search panel verifies anchored MultiLeader and both clipped child regions are indexed
    // while clipped-out gap text is absent.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();

    await assertSearchHit(page, 'ANCHORED_LEADER');
    await assertSearchHit(page, 'LOWER_KEEP');
    await assertSearchHit(page, 'UPPER_KEEP');
    await assertSearchMiss(page, 'XCLIP_GAP_LEAK');

    await page.keyboard.press('Escape');
    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R03 + R05 + R06: scaled OCS hatch, schedule table, complex LTYPE upright text, thin wide-polyline hairline, and AEC MEP/Dimension2 render visibly', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/');
    await uploadBuffer(page, 'r03_r05_r06_hatch_sheet_wide.dxf', buildR03R05R06Dxf());
    await waitForDrawingSettled(page, 'r03_r05_r06_hatch_sheet_wide.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // R05: Thin wide polyline (width=80 under 100,000 layout span) isolated along Y=50,000
    // MUST remain visible (`nonBgCount > 20`) at full-extents zoom via its 1px LIN0 hairline backup!
    const thinRibbonStrip = await sampleCanvasRegion(page, { x: 0.3, y: 0.44, w: 0.4, h: 0.12 });
    expect(thinRibbonStrip.nonBgCount).toBeGreaterThan(20);

    // R03: Scaled block OCS HATCH (x=[35000..50000], y=[16000..31000]) renders crisp patterned
    // strokes (`nonBgCount > 15`) with open dark gaps (`darkCount > nonBgCount`), never a solid washout!
    const r03HatchRegion = await sampleCanvasRegion(page, { x: 0.43, y: 0.68, w: 0.07, h: 0.12 });
    expect(r03HatchRegion.nonBgCount).toBeGreaterThan(15);
    expect(r03HatchRegion.darkCount).toBeGreaterThan(r03HatchRegion.nonBgCount);

    // R06: Isolated regions for Dimension2 (bottom-left), 0.001x meter Equipment (mid-left),
    // and trough CableTray + EFitting (top-left) all render visibly on the WebGL2 canvas.
    // Drawing is 100k x 100k centered in the 16:9 canvas (approx x in [0.24..0.76], y in [0.05..0.95]).
    const r06DimRegion = await sampleCanvasRegion(page, { x: 0.25, y: 0.8, w: 0.14, h: 0.1 });
    expect(r06DimRegion.nonBgCount).toBeGreaterThan(10);

    const r06EquipRegion = await sampleCanvasRegion(page, { x: 0.29, y: 0.63, w: 0.08, h: 0.1 });
    expect(r06EquipRegion.nonBgCount).toBeGreaterThan(50);

    const r06TrayEfRegion = await sampleCanvasRegion(page, { x: 0.25, y: 0.18, w: 0.15, h: 0.1 });
    expect(r06TrayEfRegion.nonBgCount).toBeGreaterThan(20);

    // R03: Sheet ^B{BLOCK=...} template text "ALE" is searchable while raw $TEXTSTYLE$ token is filtered.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();

    await assertSearchHit(page, 'ALE');
    await assertSearchMiss(page, '_TEL_ATTDEF');

    await page.keyboard.press('Escape');
    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R04 + R09 + R10 + R11 + R12: ATTMODE hidden attrib excluded while MIRRTEXT upright, MultiLeader multiline Unicode, dual-Elevation, vertical Arrow, and horizontal Opening labels are searchable and visible', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/');
    await uploadBuffer(page, 'r04_r09_r10_r11_r12_text_aec.dxf', buildR04R09ToR12Dxf());
    await waitForDrawingSettled(page, 'r04_r09_r10_r11_r12_text_aec.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    const overall = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(overall.nonBgCount).toBeGreaterThan(100);

    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();

    // R04: Positive query first (proving search.xcf loaded), then negative query immediately after
    // a confirmed 1/1 hit so stale UI state can never false-pass.
    await assertSearchHit(page, 'VIS_ATTR_OK');
    await assertSearchMiss(page, 'HID_ATTR_SECRET');
    await assertSearchHit(page, '2400*5300');

    // R09: MultiLeader multi-line Unicode \U+00B3 decoded to ³.
    await assertSearchHit(page, 'L:250m\u00B3/h');

    // R10: Dual-elevation formatted with space ("-5.800 218.500"), raw '&' absent.
    await assertSearchHit(page, '-5.800 218.500');
    await assertSearchMiss(page, '-5.800&218.500');

    // R11: Vertical Arrow normalized "0.5%" and bottom label "下".
    await assertSearchHit(page, '0.5%');
    await assertSearchHit(page, '下');

    // R12: Opening label "FM-1522".
    await assertSearchHit(page, 'FM-1522');

    await page.keyboard.press('Escape');
    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R07: Paper-space layout switch renders multi-viewport clipped drawing cleanly with zero console or page errors', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/');
    await uploadBuffer(page, 'r07_paper_viewports.dxf', buildR07PaperMultiViewportDxf());
    await waitForDrawingSettled(page, 'r07_paper_viewports.dxf');

    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'Layout1';
    await paperBtn.click();
    await page.keyboard.press('Escape');
    await waitForDrawingSettled(page, 'r07_paper_viewports.dxf', paperName);

    const insideRectVp = await sampleCanvasRegion(page, { x: 0.22, y: 0.45, w: 0.06, h: 0.1 });
    expect(insideRectVp.redCount).toBeGreaterThan(insideRectVp.total * 0.7);

    const betweenVps = await sampleCanvasRegion(page, { x: 0.47, y: 0.45, w: 0.06, h: 0.1 });
    expect(betweenVps.redCount).toBe(0);

    const insideTriVp = await sampleCanvasRegion(page, { x: 0.73, y: 0.58, w: 0.05, h: 0.06 });
    expect(insideTriVp.redCount).toBeGreaterThan(insideTriVp.total * 0.7);

    const outsideTriLeft = await sampleCanvasRegion(page, { x: 0.6, y: 0.28, w: 0.03, h: 0.04 });
    const outsideTriRight = await sampleCanvasRegion(page, { x: 0.87, y: 0.28, w: 0.03, h: 0.04 });
    expect(outsideTriLeft.redCount).toBe(0);
    expect(outsideTriRight.redCount).toBe(0);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R14: synthetic incremental AC1024 DWG recovers Model and Paper tabs and renders overwritten geometry cleanly', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // Pure in-memory synthetic AC1024 incremental DWG builder (negative Page Map gaps,
    // lastSectionId < sectionMapId, pageNumber > sectionArraySize, 31,744 B AcDb:Preview,
    // stale hdr[4] startOffset overridden by authoritative Section Info 64-bit startOffset,
    // AcDb:Handles 0x00 tail-padded microblocks + cross-block handle overwrite + CRC-16).
    const buildR14IncrementalAc1024Dwg = (): Buffer => {
      const odaCrc16 = (bytes: Uint8Array): number => {
        let crc = 0xc0c1;
        for (const b of bytes) {
          crc ^= b;
          for (let i = 0; i < 8; i += 1) {
            crc = (crc & 1) !== 0 ? ((crc >>> 1) ^ 0xa001) & 0xffff : (crc >>> 1) & 0xffff;
          }
        }
        return crc & 0xffff;
      };
      const unmaskR2004Header = (plain: Uint8Array): Uint8Array => {
        const out = new Uint8Array(plain.length);
        let seed = 1 >>> 0;
        for (let i = 0; i < plain.length; i += 1) {
          seed = (Math.imul(seed, 0x000343fd) + 0x00269ec3) >>> 0;
          out[i] = (plain[i] ?? 0) ^ ((seed >>> 16) & 0xff);
        }
        return out;
      };
      const encodeLz77Literals = (raw: Uint8Array): Uint8Array => {
        const out: number[] = [];
        if (raw.length <= 18) {
          out.push(raw.length - 3);
        } else {
          out.push(0x00);
          let rem = raw.length - 18;
          while (rem > 0xff) {
            out.push(0x00);
            rem -= 0xff;
          }
          out.push(rem);
        }
        for (const b of raw) out.push(b);
        out.push(0x11);
        return Uint8Array.from(out);
      };
      const encodeMc = (v: number): number[] => {
        const neg = v < 0;
        let mag = Math.abs(v);
        const out: number[] = [];
        for (;;) {
          if (mag < 0x40) {
            out.push((mag & 0x3f) | (neg ? 0x40 : 0));
            break;
          }
          out.push((mag & 0x7f) | 0x80);
          mag = Math.floor(mag / 128);
        }
        return out;
      };
      const pushU16Le = (arr: number[], v: number) => {
        arr.push(v & 0xff, (v >>> 8) & 0xff);
      };
      const pushU32Le = (arr: number[], v: number) => {
        arr.push(v & 0xff, (v >>> 8) & 0xff, (v >>> 16) & 0xff, (v >>> 24) & 0xff);
      };
      const pushU64Le = (arr: number[], v: number) => {
        pushU32Le(arr, v >>> 0);
        pushU32Le(arr, Math.floor(v / 0x100000000) >>> 0);
      };

      class Bw {
        buf: number[] = [];
        bits = 0;
        bit(b: boolean) {
          if (this.bits % 8 === 0) this.buf.push(0);
          if (b) {
            const idx = this.bits >> 3;
            this.buf[idx] = (this.buf[idx] ?? 0) | (1 << (7 - (this.bits & 7)));
          }
          this.bits += 1;
        }
        u(v: number, n: number) {
          for (let i = n - 1; i >= 0; i -= 1) this.bit(((v >>> i) & 1) !== 0);
        }
        rc(v: number) {
          this.u(v & 0xff, 8);
        }
        rs(v: number) {
          this.rc(v & 0xff);
          this.rc((v >>> 8) & 0xff);
        }
        bs(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v === 256) this.u(3, 2);
          else if (v < 256) {
            this.u(1, 2);
            this.rc(v);
          } else {
            this.u(0, 2);
            this.rs(v);
          }
        }
        bl(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v < 256) {
            this.u(1, 2);
            this.rc(v);
          } else {
            this.u(0, 2);
            this.rc(v & 0xff);
            this.rc((v >>> 8) & 0xff);
            this.rc((v >>> 16) & 0xff);
            this.rc((v >>> 24) & 0xff);
          }
        }
        bd(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v === 1) this.u(1, 2);
          else {
            this.u(0, 2);
            this.rd(v);
          }
        }
        rd(v: number) {
          const ab = new ArrayBuffer(8);
          new DataView(ab).setFloat64(0, v, true);
          for (const b of new Uint8Array(ab)) this.rc(b);
        }
        bot(v: number) {
          this.u(0, 2);
          this.rc(v);
        }
        tu(s: string) {
          this.bs(s.length);
          for (let i = 0; i < s.length; i += 1) this.rs(s.charCodeAt(i));
        }
        appendBits(other: Bw) {
          for (let i = 0; i < other.bits; i += 1) {
            const b = ((other.buf[i >> 3] ?? 0) >>> (7 - (i & 7))) & 1;
            this.bit(b !== 0);
          }
        }
      }

      const encodeUmc = (val: number): number[] => {
        const out: number[] = [];
        let v = val >>> 0;
        do {
          let b = v & 0x7f;
          v >>>= 7;
          if (v !== 0) b |= 0x80;
          out.push(b);
        } while (v !== 0);
        return out;
      };

      const packObj = (dat: Bw, strOpt: Bw | null, hdl: Bw): number[] => {
        const body = new Bw();
        body.appendBits(dat);
        if (strOpt) {
          body.appendBits(strOpt);
          body.rs(strOpt.bits);
          body.bit(true);
        } else {
          body.bit(false);
        }
        const bitsize = body.bits;
        body.appendBits(hdl);
        const totalBytes = Math.ceil(body.bits / 8);
        const hdlBits = totalBytes * 8 - bitsize;
        while (body.buf.length < totalBytes) body.buf.push(0);
        const out: number[] = [];
        pushU16Le(out, totalBytes);
        out.push(...encodeUmc(hdlBits));
        out.push(...body.buf);
        return out;
      };

      const makeBh = (handle: number, name: string, owned: number[]): number[] => {
        const d = new Bw();
        d.bot(49);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for (let i = 0; i < 5; i += 1) d.bit(false);
        d.bl(owned.length);
        d.bd(0);
        d.bd(0);
        d.bd(0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        const s = new Bw();
        s.tu(name);
        s.tu('');
        s.tu('');
        const h = new Bw();
        h.rc(0x41);
        h.rc(0x01);
        h.rc(0x00);
        h.rc(0x00);
        for (const oh of owned) {
          h.rc(0x41);
          h.rc(oh);
        }
        h.rc(0x00);
        h.rc(0x00);
        return packObj(d, s, h);
      };

      const makeLine = (
        handle: number,
        x1: number,
        y1: number,
        x2: number,
        y2: number,
        aci: number,
      ): number[] => {
        const d = new Bw();
        d.bot(19);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bit(false);
        d.u(2, 2);
        d.bl(0);
        d.bit(true);
        d.bs(aci);
        d.bd(1.0);
        d.u(0, 2);
        d.u(0, 2);
        d.u(0, 2);
        d.rc(0);
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0);
        d.rc(29);
        d.bit(true);
        d.rd(x1);
        d.u(3, 2);
        d.rd(x2);
        d.rd(y1);
        d.u(3, 2);
        d.rd(y2);
        d.bit(true);
        d.bit(true);
        const h = new Bw();
        h.rc(0x41);
        h.rc(0x10);
        return packObj(d, null, h);
      };

      const pushHandleBlock = (dst: number[], body: number[]) => {
        const bsz = 2 + body.length;
        const blk = [(bsz >>> 8) & 0xff, bsz & 0xff, ...body];
        const crc = odaCrc16(Uint8Array.from(blk));
        dst.push(...blk, (crc >>> 8) & 0xff, crc & 0xff);
      };

      // Build Model_Space owning 4 unchanged blue perimeter lines (ACI=5) plus handle 0x30:
      // - Stale microblock 1 record (`l0Old`): green diagonal (ACI=3) top-left -> bottom-right
      // - Overwritten microblock 2 record (`l0New`): bright red diagonal (ACI=1) bottom-left -> top-right
      // Only `l0New` uses red and only `l0Old` uses green (and crosses the top-left interior box).
      const ms = makeBh(0x20, '*Model_Space', [0x30, 0x31, 0x32, 0x33, 0x34]);
      const ps = makeBh(0x21, '*Paper_Space', []);
      const l0Old = makeLine(0x30, 150, 450, 850, 150, 3); // stale green diagonal (overwritten!)
      const l0New = makeLine(0x30, 150, 150, 850, 450, 1); // replacement red diagonal
      const l1 = makeLine(0x31, 0, 0, 1000, 0, 5);
      const l2 = makeLine(0x32, 1000, 0, 1000, 600, 5);
      const l3 = makeLine(0x33, 1000, 600, 0, 600, 5);
      const l4 = makeLine(0x34, 0, 600, 0, 0, 5);

      const objsArr: number[] = [];
      objsArr.push(...ms);
      const psOff = objsArr.length;
      objsArr.push(...ps);
      const l0OldOff = objsArr.length;
      objsArr.push(...l0Old);
      const l1Off = objsArr.length;
      objsArr.push(...l1);
      const l2Off = objsArr.length;
      objsArr.push(...l2);
      const l3Off = objsArr.length;
      objsArr.push(...l3);
      const l4Off = objsArr.length;
      objsArr.push(...l4);
      const l0NewOff = objsArr.length;
      objsArr.push(...l0New);

      // Split AcDb:Handles into microblock 1 (with 0x00 tail padding) + microblock 2 (overwriting 0x30).
      const hdlsArr: number[] = [];
      const b1: number[] = [
        0x20,
        ...encodeMc(0),
        0x01,
        ...encodeMc(psOff),
        0x0f,
        ...encodeMc(l0OldOff - psOff),
        0x01,
        ...encodeMc(l1Off - l0OldOff),
        0x01,
        ...encodeMc(l2Off - l1Off),
        0x01,
        ...encodeMc(l3Off - l2Off),
        0x01,
        ...encodeMc(l4Off - l3Off),
        0x00,
        0x00,
      ];
      pushHandleBlock(hdlsArr, b1);
      pushHandleBlock(hdlsArr, [0x30, ...encodeMc(l0NewOff)]);
      pushHandleBlock(hdlsArr, []);

      const hdrBytes = Buffer.from('NO_HEADER_SENTINEL', 'ascii');
      const hdlBytes = Uint8Array.from(hdlsArr);
      const objBytes = Uint8Array.from(objsArr);
      const prevBytes = new Uint8Array(31744).fill(0x5a);
      const sections: Array<[string, Uint8Array, number]> = [
        ['AcDb:Header', hdrBytes, hdrBytes.length],
        ['AcDb:Handles', hdlBytes, hdlBytes.length],
        ['AcDb:AcDbObjects', objBytes, objBytes.length],
        ['AcDb:Preview', prevBytes, 31744],
      ];

      const file: number[] = new Array(0x100).fill(0);
      const magic = Buffer.from('AC1024', 'ascii');
      for (let i = 0; i < 6; i += 1) file[i] = magic[i] ?? 0;
      file[0x13] = 30;

      const pageMapRaw: number[] = [];
      const infoRaw: number[] = [];
      pushU32Le(infoRaw, sections.length);
      for (let i = 0; i < 16; i += 1) infoRaw.push(0);

      // 10 negative free-space gap records (24 bytes each)
      for (let g = 1; g <= 10; g += 1) {
        const gsz = 0x20;
        for (let k = 0; k < gsz; k += 1) file.push(0xcc);
        pushU32Le(pageMapRaw, (-g) >>> 0);
        pushU32Le(pageMapRaw, gsz);
        for (let k = 0; k < 16; k += 1) pageMapRaw.push(0);
      }

      let nextPid = 80;
      for (let idx = 0; idx < sections.length; idx += 1) {
        const [name, payload, maxDecomp] = sections[idx]!;
        const comp = encodeLz77Literals(payload);
        const addr = file.length >>> 0;
        const pid = nextPid;
        nextPid += 1;
        const secMask = (0x4164536b ^ addr) >>> 0;
        const hdrWords = [
          0x4163043b,
          idx + 1,
          comp.length,
          payload.length,
          9999, // stale hdr[4] startOffset overridden by Section Info 64-bit startOffset=0!
          0,
          0,
          0,
        ];
        for (const w of hdrWords) pushU32Le(file, (w ^ secMask) >>> 0);
        for (const b of comp) file.push(b);
        pushU32Le(pageMapRaw, pid);
        pushU32Le(pageMapRaw, 32 + comp.length);

        pushU64Le(infoRaw, payload.length);
        pushU32Le(infoRaw, 1);
        pushU32Le(infoRaw, maxDecomp);
        pushU32Le(infoRaw, 0);
        pushU32Le(infoRaw, 2);
        pushU32Le(infoRaw, idx + 1);
        pushU32Le(infoRaw, 0);
        const nb = new Uint8Array(64);
        Buffer.from(name, 'ascii').copy(nb);
        for (const b of nb) infoRaw.push(b);
        pushU32Le(infoRaw, pid);
        pushU32Le(infoRaw, comp.length);
        pushU64Le(infoRaw, 0);
      }

      const infoPid = nextPid;
      const mapPid = nextPid + 1;
      const infoComp = encodeLz77Literals(Uint8Array.from(infoRaw));
      pushU32Le(file, 0x4163003b);
      pushU32Le(file, infoRaw.length);
      pushU32Le(file, infoComp.length);
      pushU32Le(file, 2);
      pushU32Le(file, 0);
      for (const b of infoComp) file.push(b);
      pushU32Le(pageMapRaw, infoPid);
      pushU32Le(pageMapRaw, 20 + infoComp.length);

      const mapAddr = file.length;
      const mapComp = encodeLz77Literals(Uint8Array.from(pageMapRaw));
      pushU32Le(file, 0x41630e3b);
      pushU32Le(file, pageMapRaw.length);
      pushU32Le(file, mapComp.length);
      pushU32Le(file, 2);
      pushU32Le(file, 0);
      for (const b of mapComp) file.push(b);

      const plainHdr = new Uint8Array(0x80);
      Buffer.from('AcFssFcAJMB', 'ascii').copy(plainHdr, 0);
      const dv = new DataView(plainHdr.buffer);
      dv.setUint32(0x28, 5, true); // lastSectionId < sectionMapId
      dv.setInt32(0x50, mapPid, true);
      dv.setUint32(0x54, (mapAddr - 0x100) >>> 0, true);
      dv.setUint32(0x58, 0, true);
      dv.setInt32(0x5c, infoPid, true);
      dv.setUint32(0x60, 4, true); // sectionArraySize < page numbers
      const masked = unmaskR2004Header(plainHdr);
      for (let i = 0; i < 0x80; i += 1) file[0x80 + i] = masked[i] ?? 0;

      return Buffer.from(file);
    };

    await page.goto('/');
    await uploadBuffer(page, 'r14_incremental_ac1024.dwg', buildR14IncrementalAc1024Dwg());
    await waitForDrawingSettled(page, 'r14_incremental_ac1024.dwg');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // Verify both Model and Paper Space layouts are present in LayoutPanel.
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const layoutBtns = page.locator('[data-testid="layout-panel"] [role="option"]');
    await expect(layoutBtns).toHaveCount(2);
    await page.keyboard.press('Escape');

    // Verify unchanged blue outer frame renders, interior region crossed ONLY by handle 0x30
    // shows replacement red diagonal (`l0New`) with zero stale green pixels, AND top-left interior
    // corner crossed ONLY by stale `l0Old` remains completely blank (`nonBgCount === 0`).
    const modelFrame = await sampleCanvasRegion(page, { x: 0.05, y: 0.05, w: 0.9, h: 0.9 });
    expect(modelFrame.blueCount).toBeGreaterThan(80);
    expect(modelFrame.greenCount).toBe(0);
    const modelInterior = await sampleCanvasRegion(page, { x: 0.25, y: 0.25, w: 0.5, h: 0.5 });
    expect(modelInterior.redCount).toBeGreaterThan(50);
    expect(modelInterior.greenCount).toBe(0);
    expect(modelInterior.blueCount).toBe(0);
    const staleOnlyRegion = await sampleCanvasRegion(page, { x: 0.2, y: 0.2, w: 0.16, h: 0.16 });
    expect(staleOnlyRegion.nonBgCount).toBe(0);
    expect(staleOnlyRegion.greenCount).toBe(0);

    // Switch to synthesized Paper Space layout via LayoutPanel and confirm projected overwritten red diagonal renders
    // with zero stale green pixels.
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    const paperName = (await paperBtn.textContent())?.trim() ?? '*Paper_Space';
    await paperBtn.click();
    await page.keyboard.press('Escape');
    await waitForDrawingSettled(page, 'r14_incremental_ac1024.dwg', paperName);
    const paperCanvas = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(paperCanvas.redCount).toBeGreaterThan(30);
    expect(paperCanvas.greenCount).toBe(0);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R15 + R16: nested-block DIMENSION renders inside plan bounds and uninitialized Imperial 12x9 paper layout synthesizes centered viewport cleanly', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // Synthetic DXF combining R15 (nested-block DIMENSION with clone_ins_pt so red bar sits
    // inside the plan box [0..10000, 0..6000] rather than flying off to negative Y) and R16
    // (uninitialized 0-viewport Paper Space layout with Imperial 12x9 in limits and zero-span $PEXT).
    const r15r16Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$TILEMODE', '70', '1',
      '9', '$PEXTMIN', '10', '0.0', '20', '0.0', '30', '0.0',
      '9', '$PEXTMAX', '10', '0.0', '20', '0.0', '30', '0.0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'BLOCKS',
      '0', 'BLOCK', '5', '70', '330', '71', '8', '0', '2', '*Paper_Space', '70', '0',
      '10', '0', '20', '0', '30', '0',
      '0', 'ENDBLK', '8', '0',
      '0', 'BLOCK', '8', '0', '2', '*D99', '70', '1',
      '10', '0', '20', '0', '30', '0',
      dxfSolid('0', 1, 10000, -10000, 14000, -8000),
      '0', 'TEXT', '8', '0', '10', '11000', '20', '-9500', '40', '400', '1', 'R15_DIM_OK',
      '0', 'ENDBLK', '8', '0',
      '0', 'BLOCK', '8', '0', '2', 'UNIT_PLAN', '70', '0',
      '10', '0', '20', '0', '30', '0',
      '0', 'LINE', '8', '0', '10', '0', '20', '0', '11', '10000', '21', '0',
      '0', 'LINE', '8', '0', '10', '10000', '20', '0', '11', '10000', '21', '6000',
      '0', 'LINE', '8', '0', '10', '10000', '20', '6000', '11', '0', '21', '6000',
      '0', 'LINE', '8', '0', '10', '0', '20', '6000', '11', '0', '21', '0',
      // clone_ins_pt = (-7000, +12000) moves *D99 solid from [10k..14k, -10k..-8k] into [3k..7k, 2k..4k] (center of plan!)
      '0', 'DIMENSION', '5', '901', '8', '0', '2', '*D99',
      '12', '-7000.0', '22', '12000.0', '32', '0.0',
      '42', '4000.0', '54', '0.0',
      '0', 'ENDBLK', '8', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      '0', 'INSERT', '8', '0', '2', 'UNIT_PLAN', '10', '0', '20', '0', '30', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'OBJECTS',
      '0', 'LAYOUT', '5', '80',
      '100', 'AcDbPlotSettings', '72', '0',
      '100', 'AcDbLayout', '1', 'AutoSheet', '71', '1',
      '10', '0.0', '20', '0.0', '11', '12.0', '21', '9.0',
      '330', '71',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r15_r16_dim_and_paper_vp.dxf', Buffer.from(r15r16Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r15_r16_dim_and_paper_vp.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // R15: Red DIMENSION solid must sit centered inside the Model plan box (not flown outside).
    const modelCenter = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(modelCenter.redCount).toBeGreaterThan(modelCenter.total * 0.5);

    // R15: Searchable dimension text must be indexed inside Model Space.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'R15_DIM_OK');
    await page.keyboard.press('Escape');

    // R16: Switch to uninitialized Paper Space layout "AutoSheet" via LayoutPanel and verify centered Model geometry renders!
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'AutoSheet';
    await paperBtn.click();
    await page.keyboard.press('Escape');
    await waitForDrawingSettled(page, 'r15_r16_dim_and_paper_vp.dxf', paperName);

    const paperCenter = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(paperCenter.redCount).toBeGreaterThan(paperCenter.total * 0.4);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R17: GB narrow SHX avoids overlap with adjacent ℃ and glyph strokes stay 1px hairline at 3.0x lineweight scale', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const r17Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '4',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'HEAVY_LINE', '70', '0', '62', '1', '6', 'Continuous', '370', '50',
      '0', 'LAYER', '2', 'SHX_TEXT', '70', '0', '62', '3', '6', 'Continuous', '370', '50',
      '0', 'LAYER', '2', 'ADJ_SYM', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'TABLE', '2', 'STYLE', '70', '1',
      '0', 'STYLE', '2', 'GB_NARROW', '70', '0', '40', '0.0', '41', '1.0', '50', '0.0',
      '71', '0', '42', '600.0', '3', 'gbenor.shx', '4', 'gbcbig.shx',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Corner ticks anchoring deterministic [0..10000, 0..6000] extents.
      '0', 'LINE', '8', '0', '10', '0', '20', '0', '11', '100', '21', '0',
      '0', 'LINE', '8', '0', '10', '9900', '20', '6000', '11', '10000', '21', '6000',
      // Heavy 0.50 mm structural red line at Y=4800.
      '0', 'LINE', '8', 'HEAVY_LINE', '10', '1000', '20', '4800', '11', '9000', '21', '4800',
      // Pure SHX horizontal dashes on heavy 0.50 mm layer at Y=3200 (must stay 1px hairline).
      '0', 'TEXT', '8', 'SHX_TEXT', '7', 'GB_NARROW',
      '10', '1000', '20', '3200', '40', '600', '41', '1.0', '1', '------',
      // Narrow gbenor.shx label "27/19" (green) next to adjacent "℃" (blue) with clean gap.
      '0', 'TEXT', '8', 'SHX_TEXT', '7', 'GB_NARROW',
      '10', '1000', '20', '1200', '40', '600', '41', '1.0', '1', '27/19',
      '0', 'TEXT', '8', 'ADJ_SYM', '7', 'GB_NARROW',
      '10', '3050', '20', '1200', '40', '600', '41', '1.0', '1', '℃',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r17_gb_narrow_and_hairline.dxf', Buffer.from(r17Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r17_gb_narrow_and_hairline.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // Enable 3.0x lineweight scale via Display Settings panel.
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    const slider = page.getByTestId('lineweight-scale-slider');
    await slider.evaluate((el: HTMLInputElement) => {
      el.value = '3.0';
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await expect(page.getByTestId('lineweight-scale-readout')).toHaveText('3.0x');
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toBeHidden();

    await page.evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );

    const metrics = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;

      // 1. Measure red heavy line vertical span (top half y in 0.05..0.40, center x).
      let redMinY = h;
      let redMaxY = -1;
      let redCount = 0;
      const midX0 = Math.floor(w * 0.45);
      const midX1 = Math.floor(w * 0.55);
      for (let y = Math.floor(h * 0.05); y < Math.floor(h * 0.4); y += 1) {
        for (let x = midX0; x < midX1; x += 1) {
          const i = (y * w + x) * 4;
          if (data[i]! > 170 && data[i + 1]! < 90 && data[i + 2]! < 90) {
            redCount += 1;
            if (y < redMinY) redMinY = y;
            if (y > redMaxY) redMaxY = y;
          }
        }
      }

      // 2. Measure green SHX "------" horizontal stroke thickness (y in 0.34..0.58).
      let dashMinY = h;
      let dashMaxY = -1;
      let dashCount = 0;
      for (let y = Math.floor(h * 0.34); y < Math.floor(h * 0.58); y += 1) {
        for (let x = Math.floor(w * 0.15); x < Math.floor(w * 0.85); x += 1) {
          const i = (y * w + x) * 4;
          if (data[i + 1]! > 160 && data[i]! < 90 && data[i + 2]! < 90) {
            dashCount += 1;
            if (y < dashMinY) dashMinY = y;
            if (y > dashMaxY) dashMaxY = y;
          }
        }
      }

      // 3. Measure green "27/19" maxX vs blue "℃" minX in bottom band (y in 0.62..0.95).
      let greenMaxX = -1;
      let greenCount = 0;
      let blueMinX = w;
      let blueCount = 0;
      for (let y = Math.floor(h * 0.62); y < Math.floor(h * 0.95); y += 1) {
        for (let x = Math.floor(w * 0.05); x < Math.floor(w * 0.95); x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i]!;
          const g = data[i + 1]!;
          const b = data[i + 2]!;
          if (g > 150 && r < 90 && b < 90) {
            greenCount += 1;
            if (x > greenMaxX) greenMaxX = x;
          } else if (b > 150 && r < 110 && g < 110) {
            blueCount += 1;
            if (x < blueMinX) blueMinX = x;
          }
        }
      }

      return {
        redCount,
        redSpanY: redMaxY >= redMinY ? redMaxY - redMinY + 1 : 0,
        dashCount,
        dashSpanY: dashMaxY >= dashMinY ? dashMaxY - dashMinY + 1 : 0,
        greenCount,
        blueCount,
        gapPx: blueMinX - greenMaxX,
      };
    });

    expect(metrics.redCount).toBeGreaterThan(100);
    expect(metrics.dashCount).toBeGreaterThan(20);
    // Heavy 0.50mm line scaled 3.0x expands to >= 4px while SHX glyph stroke stays crisp hairline (<= 2px).
    expect(metrics.redSpanY).toBeGreaterThanOrEqual(4);
    expect(metrics.dashSpanY).toBeLessThanOrEqual(2);
    expect(metrics.dashSpanY).toBeLessThan(metrics.redSpanY);

    // Narrow "27/19" (green) and adjacent "℃" (blue) render clearly with positive horizontal gap.
    expect(metrics.greenCount).toBeGreaterThan(25);
    expect(metrics.blueCount).toBeGreaterThan(20);
    expect(metrics.gapPx).toBeGreaterThanOrEqual(2);

    // Confirm SRH0 search indexes both labels cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, '27/19');
    await assertSearchHit(page, '℃');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R18: WebGL2 renders full-height U+25CB in 二○二六年 (ratio >= 0.80) and MTEXT \\P\\P clears embedded table band with zero overlap', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const r18Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '4',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'DATE_TXT', '70', '0', '62', '1', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'NOTE_TXT', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'TABLE_BOX', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'TABLE', '2', 'STYLE', '70', '2',
      '0', 'STYLE', '2', 'HEI_TT', '70', '0', '40', '0.0', '41', '1.0', '50', '0.0',
      '71', '0', '42', '800.0', '3', 'simhei.ttf', '4', '',
      '1001', 'ACAD', '1000', 'SimHei', '1071', '0',
      '0', 'STYLE', '2', 'SONG_TT', '70', '0', '40', '0.0', '41', '1.0', '50', '0.0',
      '71', '0', '42', '320.0', '3', 'simsun.ttf', '4', '',
      '1001', 'ACAD', '1000', 'SimSun', '1071', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Corner ticks anchoring [0..10000, 0..10000] extents.
      '0', 'LINE', '8', '0', '10', '0', '20', '0', '11', '100', '21', '0',
      '0', 'LINE', '8', '0', '10', '9900', '20', '10000', '11', '10000', '21', '10000',
      // Top red TrueType CJK date "二○二六年" for pixel-level '○' height ratio assertion.
      '0', 'TEXT', '8', 'DATE_TXT', '7', 'HEI_TT',
      '10', '1500', '20', '7600', '40', '800', '41', '1.0', '1', '二○二六年',
      // Embedded blue table border occupying Y = [3850..4850], X = [1000..7500].
      '0', 'LINE', '8', 'TABLE_BOX', '10', '1000', '20', '3850', '11', '7500', '21', '3850',
      '0', 'LINE', '8', 'TABLE_BOX', '10', '7500', '20', '3850', '11', '7500', '21', '4850',
      '0', 'LINE', '8', 'TABLE_BOX', '10', '7500', '20', '4850', '11', '1000', '21', '4850',
      '0', 'LINE', '8', 'TABLE_BOX', '10', '1000', '20', '4850', '11', '1000', '21', '3850',
      // Green SimSun AtLeast MTEXT with 4 blank paragraph rows (\P\P\P\P) clearing the table band.
      '0', 'MTEXT', '8', 'NOTE_TXT', '7', 'SONG_TT',
      '10', '1200', '20', '6200', '40', '320', '41', '6000',
      '71', '1', '72', '1', '73', '1', '44', '1.0',
      '1', '第一行说明\\P第二行说明\\P\\P\\P\\P第六行表下说明',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r18_circle_and_mtext_table.dxf', Buffer.from(r18Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r18_circle_and_mtext_table.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // Wait for fonts & 2 animation frames so GlyphAtlas finishes any lazy CJK slice swaps.
    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;

      // 1. Cluster red glyph columns in top date band (y in 0.04..0.34) for "二○二六年".
      const topY0 = Math.floor(h * 0.04);
      const topY1 = Math.floor(h * 0.34);
      const colMinY = new Int32Array(w).fill(h);
      const colMaxY = new Int32Array(w).fill(-1);
      for (let y = topY0; y < topY1; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          if (data[i]! > 150 && data[i + 1]! < 100 && data[i + 2]! < 100) {
            if (y < colMinY[x]!) colMinY[x] = y;
            if (y > colMaxY[x]!) colMaxY[x] = y;
          }
        }
      }
      const glyphBoxes: Array<{ minX: number; maxX: number; minY: number; maxY: number; spanY: number }> = [];
      let cur: { minX: number; maxX: number; minY: number; maxY: number } | null = null;
      let gap = 0;
      for (let x = 0; x < w; x += 1) {
        const hasPx = colMaxY[x]! >= colMinY[x]!;
        if (hasPx) {
          if (!cur) {
            cur = { minX: x, maxX: x, minY: colMinY[x]!, maxY: colMaxY[x]! };
          } else {
            cur.maxX = x;
            if (colMinY[x]! < cur.minY) cur.minY = colMinY[x]!;
            if (colMaxY[x]! > cur.maxY) cur.maxY = colMaxY[x]!;
          }
          gap = 0;
        } else if (cur) {
          gap += 1;
          if (gap > 2) {
            if (cur.maxX - cur.minX + 1 >= 6) {
              glyphBoxes.push({ ...cur, spanY: cur.maxY - cur.minY + 1 });
            }
            cur = null;
            gap = 0;
          }
        }
      }
      if (cur && cur.maxX - cur.minX + 1 >= 6) {
        glyphBoxes.push({ ...cur, spanY: cur.maxY - cur.minY + 1 });
      }

      // 2. Locate blue embedded table box in lower canvas (y in 0.35..0.95).
      let tblMinX = w;
      let tblMaxX = -1;
      let tblMinY = h;
      let tblMaxY = -1;
      let blueCount = 0;
      for (let y = Math.floor(h * 0.35); y < Math.floor(h * 0.95); y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          if (data[i + 2]! > 150 && data[i]! < 100 && data[i + 1]! < 100) {
            blueCount += 1;
            if (x < tblMinX) tblMinX = x;
            if (x > tblMaxX) tblMaxX = x;
            if (y < tblMinY) tblMinY = y;
            if (y > tblMaxY) tblMaxY = y;
          }
        }
      }

      // 3. Count green MTEXT pixels above, strictly inside, and below the blue table box.
      let greenAbove = 0;
      let greenInsideTable = 0;
      let greenBelow = 0;
      for (let y = Math.floor(h * 0.32); y < Math.floor(h * 0.96); y += 1) {
        for (let x = Math.max(0, tblMinX); x <= Math.min(w - 1, tblMaxX); x += 1) {
          const i = (y * w + x) * 4;
          if (data[i + 1]! > 140 && data[i]! < 100 && data[i + 2]! < 100) {
            if (y < tblMinY - 3) {
              greenAbove += 1;
            } else if (y > tblMinY + 3 && y < tblMaxY - 3 && x > tblMinX + 3 && x < tblMaxX - 3) {
              greenInsideTable += 1;
            } else if (y > tblMaxY + 3) {
              greenBelow += 1;
            }
          }
        }
      }

      return {
        glyphCount: glyphBoxes.length,
        circleSpanY: glyphBoxes[1]?.spanY ?? 0,
        refHanziSpanY: glyphBoxes[4]?.spanY ?? 0,
        blueCount,
        greenAbove,
        greenInsideTable,
        greenBelow,
      };
    });

    // "二○二六年" yields 5 distinct glyph boxes; '○' height ratio vs '年' must be >= 0.80.
    expect(stats.glyphCount).toBe(5);
    expect(stats.refHanziSpanY).toBeGreaterThanOrEqual(16);
    expect(stats.circleSpanY / stats.refHanziSpanY).toBeGreaterThanOrEqual(0.8);

    // Embedded table interior has ZERO green MTEXT overlap while lines render above and below.
    expect(stats.blueCount).toBeGreaterThan(100);
    expect(stats.greenAbove).toBeGreaterThan(40);
    expect(stats.greenInsideTable).toBe(0);
    expect(stats.greenBelow).toBeGreaterThan(40);

    // Verify SRH0 indexes both the date string and post-table note line.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, '二○二六年');
    await assertSearchHit(page, '第六行表下说明');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R19: derived asymmetric HATCH trims cleanly, 2D UCS HUD renders Model X/Y & Paper blue set-square with rotation, toggle, $UCSICON=0, and print exclusion', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // Synthetic DXF with:
    // 1. $UCSICON = 1 (HUD visible on Model and Layout1)
    // 2. Derived flag=33 SOLID HATCH rectangle [2000..8000, 1500..4500] with asymmetric overshoots
    //    (+600 on top/right, +150 on bottom/left) -> Stage 4 trims to exact filled interior with zero bleed.
    // 3. Paper Space Layout1 with active viewport viewing Model Space.
    const r19UcsOnDxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$TILEMODE', '70', '1',
      '9', '$UCSICON', '70', '1',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'BLOCKS',
      '0', 'BLOCK', '5', '70', '330', '71', '8', '0', '2', '*Paper_Space', '70', '0',
      '10', '0', '20', '0', '30', '0',
      '0', 'ENDBLK', '8', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Outer reference frame [0..10000, 0..6000]
      '0', 'LINE', '8', '0', '10', '0', '20', '0', '11', '10000', '21', '0',
      '0', 'LINE', '8', '0', '10', '10000', '20', '0', '11', '10000', '21', '6000',
      '0', 'LINE', '8', '0', '10', '10000', '20', '6000', '11', '0', '21', '6000',
      '0', 'LINE', '8', '0', '10', '0', '20', '6000', '11', '0', '21', '0',
      // Derived flag=33 asymmetric overshoot SOLID HATCH (ACI=1 red) covering [2000..8000, 1500..4500]
      '0', 'HATCH', '8', '0', '62', '1', '2', 'SOLID', '70', '1', '71', '0',
      '91', '1', '92', '33', '93', '4',
      // Bottom edge with asymmetric overshoots (-150 left, +600 right)
      '72', '1', '10', '1850', '20', '1500', '11', '8600', '21', '1500',
      // Right edge with asymmetric overshoots (-150 bottom, +600 top)
      '72', '1', '10', '8000', '20', '1350', '11', '8000', '21', '5100',
      // Top edge with asymmetric overshoots (+600 right, -150 left)
      '72', '1', '10', '8600', '20', '4500', '11', '1850', '21', '4500',
      // Left edge with asymmetric overshoots (+600 top, -150 bottom)
      '72', '1', '10', '2000', '20', '5100', '11', '2000', '21', '1350',
      '97', '0', '75', '0', '76', '1', '98', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'OBJECTS',
      '0', 'LAYOUT', '5', '80',
      '100', 'AcDbPlotSettings', '72', '1',
      '100', 'AcDbLayout', '1', 'Sheet1', '71', '1',
      '10', '0.0', '20', '0.0', '11', '420.0', '21', '297.0',
      '330', '71',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    const r19UcsOffDxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      '0', 'LINE', '8', '0', '10', '0', '20', '0', '11', '1000', '21', '1000',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r19_hatch_and_ucsicon.dxf', Buffer.from(r19UcsOnDxf, 'utf8'));
    await waitForDrawingSettled(page, 'r19_hatch_and_ucsicon.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // 1. Derived asymmetric HATCH center fills solid red cleanly without bowtie hollowing.
    const hatchCenter = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(hatchCenter.redCount).toBeGreaterThan(hatchCenter.total * 0.6);

    // 2. Model Space 2D $UCSICON HUD is visible, non-overlapping with toolbar/status pill, and drawn.
    const ucsOverlay = page.getByTestId('ucs-icon-overlay');
    await expect(ucsOverlay).toBeVisible();
    await expect(ucsOverlay).toHaveAttribute('data-space', 'model');
    await expect(ucsOverlay).toHaveAttribute('data-rotation-deg', '0');

    const boxes = await page.evaluate(() => {
      const ucs = document.querySelector('[data-testid="ucs-icon-overlay"]')?.getBoundingClientRect();
      const rail = document.querySelector('[data-testid="left-tool-rail"]')?.getBoundingClientRect();
      const status = document.querySelector('[data-testid="status-capsule"]')?.getBoundingClientRect();
      return { ucs, rail, status };
    });
    expect(boxes.ucs && boxes.rail && boxes.status).toBeTruthy();
    // Clear of left floating tool rail and bottom status capsule.
    expect(boxes.ucs!.left).toBeGreaterThanOrEqual(boxes.rail!.right - 1);
    expect(boxes.ucs!.right).toBeLessThanOrEqual(boxes.status!.left + 1);

    const modelHudPixels = await page.evaluate(() => {
      const c = document.querySelector<HTMLCanvasElement>('[data-testid="ucs-icon-canvas"]');
      if (!c) return { nonZero: 0, blueCount: 0 };
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) return { nonZero: 0, blueCount: 0 };
      const d = ctx.getImageData(0, 0, c.width, c.height).data;
      let nonZero = 0;
      let blueCount = 0;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i + 3]! > 20) {
          nonZero += 1;
          if (d[i + 2]! > d[i]! + 40 && d[i + 2]! > d[i + 1]! + 15) blueCount += 1;
        }
      }
      return { nonZero, blueCount };
    });
    expect(modelHudPixels.nonZero).toBeGreaterThan(100);

    // 3. Rotate view 90 deg CCW via Display Settings -> Model X/Y axes rotate (+X points up).
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await page.getByTestId('view-rotation-90').click();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toBeHidden();

    await expect(ucsOverlay).toHaveAttribute('data-rotation-deg', '90');
    const originY90 = Number(await ucsOverlay.getAttribute('data-origin-y'));
    const xTipY90 = Number(await ucsOverlay.getAttribute('data-x-tip-y'));
    expect(xTipY90).toBeLessThan(originY90 - 30);

    // 4. Switch directly to Paper Space layout via LayoutPanel while rotated 90 deg -> HUD & camera both stay at 90 deg
    //    and HUD renders blue 30-60-90 double set-square (--color-markup-blue).
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'Sheet1';
    await paperBtn.click();
    await page.keyboard.press('Escape');
    await waitForDrawingSettled(page, 'r19_hatch_and_ucsicon.dxf', paperName);

    await expect(ucsOverlay).toHaveAttribute('data-space', 'paper');
    await expect(ucsOverlay).toHaveAttribute('data-rotation-deg', '90');
    await expect(ucsOverlay).toHaveAttribute('data-color-token', '--color-markup-blue');
    const paperHudPixels = await page.evaluate(() => {
      const c = document.querySelector<HTMLCanvasElement>('[data-testid="ucs-icon-canvas"]');
      if (!c) return { nonZero: 0, blueCount: 0 };
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) return { nonZero: 0, blueCount: 0 };
      const d = ctx.getImageData(0, 0, c.width, c.height).data;
      let nonZero = 0;
      let blueCount = 0;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i + 3]! > 20) {
          nonZero += 1;
          if (d[i + 2]! > d[i]! + 40 && d[i + 2]! > d[i + 1]! + 15) blueCount += 1;
        }
      }
      return { nonZero, blueCount };
    });
    expect(paperHudPixels.blueCount).toBeGreaterThan(60);

    // Reset back to 0 deg cleanly on Paper Space.
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('view-rotation-0').click();
    await page.keyboard.press('Escape');
    await expect(ucsOverlay).toHaveAttribute('data-rotation-deg', '0');

    // 5. Print/Export preview excludes the DOM UCS HUD (bottom-left of captured PNG has 0 blue HUD pixels).
    await page.getByTestId('btn-export-print').click();
    await expect(page.getByTestId('print-export-dialog')).toBeVisible();
    const previewImg = page.getByTestId('print-preview-image');
    await expect(previewImg).toBeVisible();
    await expect
      .poll(() =>
        previewImg.evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth > 0 && img.naturalHeight > 0),
      )
      .toBe(true);
    const previewSample = await previewImg.evaluate(async (img: HTMLImageElement) => {
      if (typeof img.decode === 'function') {
        await img.decode();
      }
      const w = img.naturalWidth;
      const h = img.naturalHeight;
      if (w <= 0 || h <= 0) return { w, h, blueCount: -1 };
      const c = document.createElement('canvas');
      c.width = w;
      c.height = h;
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) return { w, h, blueCount: -1 };
      ctx.drawImage(img, 0, 0, w, h);
      const regionW = Math.max(1, Math.floor(w * 0.16));
      const regionH = Math.max(1, Math.floor(h * 0.2));
      const d = ctx.getImageData(0, h - regionH, regionW, regionH).data;
      let blueCount = 0;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i + 2]! > d[i]! + 40 && d[i + 2]! > d[i + 1]! + 15) blueCount += 1;
      }
      return { w, h, blueCount };
    });
    expect(previewSample.w).toBeGreaterThan(0);
    expect(previewSample.h).toBeGreaterThan(0);
    expect(previewSample.blueCount).toBe(0);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('print-export-dialog')).toBeHidden();

    // 6. Display Settings "显示坐标轴图标" Switch toggles HUD off and back on cleanly.
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-ucs-icon').click();
    await page.keyboard.press('Escape');
    await expect(ucsOverlay).toHaveCount(0);

    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-ucs-icon').click();
    await page.keyboard.press('Escape');
    await expect(ucsOverlay).toBeVisible();

    // 7. Uploading a DXF with $UCSICON = 0 automatically hides the HUD even when user toggle is ON.
    await uploadBuffer(page, 'r19_ucsicon_off.dxf', Buffer.from(r19UcsOffDxf, 'utf8'));
    await waitForDrawingSettled(page, 'r19_ucsicon_off.dxf');
    await expect(ucsOverlay).toHaveCount(0);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R20 + R21: adaptive block splines render smooth red curves and far-origin f32 clusters render cleanly without fake dots or errors', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const g = (code: number, value: string | number): string => `${code}\r\n${value}\r\n`;
    const header = g(0, 'SECTION') + g(2, 'HEADER') + g(9, '$ACADVER') + g(1, 'AC1021') + g(9, '$INSUNITS') + g(70, 4) + g(0, 'ENDSEC');

    // R20: a curved rational-free cubic spline block referenced by 12 INSERTs (block cache path).
    const ctrl: Array<[number, number]> = [
      [0, 0],
      [5, 12],
      [15, -8],
      [25, 9],
      [30, 0],
    ];
    let spline = g(0, 'SPLINE') + g(8, '0') + g(62, 1) + g(70, 8) + g(71, 3) + g(72, 9) + g(73, 5) + g(74, 0);
    for (const k of [0, 0, 0, 0, 0.5, 1, 1, 1, 1]) spline += g(40, k);
    for (const [x, y] of ctrl) spline += g(10, x) + g(20, y) + g(30, 0);
    let inserts = '';
    for (let i = 0; i < 12; i += 1) {
      inserts += g(0, 'INSERT') + g(8, '0') + g(2, 'R20SPL') + g(10, i * 40) + g(20, 0) + g(30, 0);
    }
    const r20Dxf =
      header +
      g(0, 'SECTION') + g(2, 'BLOCKS') +
      g(0, 'BLOCK') + g(8, '0') + g(2, 'R20SPL') + g(70, 0) + g(10, 0) + g(20, 0) + g(30, 0) + g(3, 'R20SPL') +
      spline +
      g(0, 'ENDBLK') + g(8, '0') + g(0, 'ENDSEC') +
      g(0, 'SECTION') + g(2, 'ENTITIES') + inserts + g(0, 'ENDSEC') + g(0, 'EOF');

    await page.goto('/');
    await uploadBuffer(page, 'r20_adaptive_splines.dxf', Buffer.from(r20Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r20_adaptive_splines.dxf');
    const curveBand = await sampleCanvasRegion(page, { x: 0.15, y: 0.3, w: 0.7, h: 0.4 });
    expect(curveBand.redCount).toBeGreaterThan(50);

    // R21: mirrored clusters at (+-700,000, +-700,000) mm (one f32 ULP = 0.0625 mm) with large red
    // frames, sub-ULP micro edges, explicit POINT dots, and isolated 0.01 mm LINEs.
    let far = '';
    for (const [lo, hi] of [
      [-700000, -300000],
      [300000, 700000],
    ] as const) {
      const frame: Array<[number, number]> = [
        [lo, lo],
        [hi, lo],
        [hi, hi],
        [lo, hi],
      ];
      far += g(0, 'LWPOLYLINE') + g(8, '0') + g(62, 1) + g(90, 6) + g(70, 1);
      far += g(10, lo) + g(20, lo) + g(10, lo + 0.001) + g(20, lo);
      for (const [x, y] of frame.slice(1)) far += g(10, x) + g(20, y);
      far += g(10, lo) + g(20, lo + 0.002);
      far += g(0, 'POINT') + g(8, '0') + g(62, 1) + g(10, lo + 10) + g(20, lo + 10) + g(30, 0);
      far +=
        g(0, 'LINE') + g(8, '0') + g(62, 1) +
        g(10, lo + 100) + g(20, lo + 100) + g(30, 0) +
        g(11, lo + 100.01) + g(21, lo + 100) + g(31, 0);
    }
    const r21Dxf = header + g(0, 'SECTION') + g(2, 'ENTITIES') + far + g(0, 'ENDSEC') + g(0, 'EOF');

    await uploadBuffer(page, 'r21_far_origin_f32.dxf', Buffer.from(r21Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r21_far_origin_f32.dxf');
    // 1 px antialiased ACI 1 hairline frames sit in opposite quadrants of the fitted view.
    const leftHalf = await sampleCanvasRegion(page, { x: 0, y: 0.5, w: 0.5, h: 0.5 });
    const rightHalf = await sampleCanvasRegion(page, { x: 0.5, y: 0, w: 0.5, h: 0.5 });
    expect(leftHalf.nonBgCount).toBeGreaterThan(20);
    expect(rightHalf.nonBgCount).toBeGreaterThan(20);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R22: >256 MiB relocated incremental AC1024 DWG renders via WebGL2, recovers via secondHeaderAddr mirror, and rejects 1-bit dataChecksum corruption', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const buildR22Over256MiBDwg = (): { buf: Buffer; firstObjPageAddr: number } => {
      const odaCrc16 = (bytes: Uint8Array): number => {
        let crc = 0xc0c1;
        for (let idx = 0; idx < bytes.length; idx += 1) {
          crc ^= bytes[idx]!;
          for (let i = 0; i < 8; i += 1) {
            crc = (crc & 1) !== 0 ? ((crc >>> 1) ^ 0xa001) & 0xffff : (crc >>> 1) & 0xffff;
          }
        }
        return crc & 0xffff;
      };
      const ieeeCrc32 = (bytes: Uint8Array): number => {
        let crc = 0xffffffff >>> 0;
        for (let idx = 0; idx < bytes.length; idx += 1) {
          crc ^= bytes[idx]!;
          for (let i = 0; i < 8; i += 1) {
            crc = (crc & 1) !== 0 ? ((crc >>> 1) ^ 0xedb88320) >>> 0 : crc >>> 1;
          }
        }
        return (~crc) >>> 0;
      };
      const odaAdler32 = (seed: number, bytes: Uint8Array): number => {
        let s1 = seed & 0xffff;
        let s2 = (seed >>> 16) & 0xffff;
        for (let off = 0; off < bytes.length; off += 0x15b0) {
          const end = Math.min(bytes.length, off + 0x15b0);
          for (let i = off; i < end; i += 1) {
            s1 += bytes[i]!;
            s2 += s1;
          }
          s1 %= 0xfff1;
          s2 %= 0xfff1;
        }
        return (((s2 << 16) | s1) >>> 0);
      };
      const unmaskR2004Header = (plain: Uint8Array): Uint8Array => {
        const out = new Uint8Array(plain.length);
        let seed = 1 >>> 0;
        for (let i = 0; i < plain.length; i += 1) {
          seed = (Math.imul(seed, 0x000343fd) + 0x00269ec3) >>> 0;
          out[i] = plain[i]! ^ ((seed >>> 16) & 0xff);
        }
        return out;
      };
      const encodeLz77Literals = (raw: Uint8Array): Uint8Array => {
        const hdr: number[] = [];
        if (raw.length <= 18) {
          hdr.push(raw.length - 3);
        } else {
          hdr.push(0x00);
          let rem = raw.length - 18;
          while (rem > 0xff) {
            hdr.push(0x00);
            rem -= 0xff;
          }
          hdr.push(rem);
        }
        const out = new Uint8Array(hdr.length + raw.length + 1);
        out.set(hdr, 0);
        out.set(raw, hdr.length);
        out[hdr.length + raw.length] = 0x11;
        return out;
      };
      const encodeLz77ZeroPage = (len: number): Uint8Array => {
        const out: number[] = [0x01, 0, 0, 0, 0, 0x20];
        let extra = len - 4 - 33;
        while (extra > 0xff) {
          out.push(0x00);
          extra -= 0xff;
        }
        out.push(extra, 0x00, 0x00, 0x11);
        return Uint8Array.from(out);
      };
      const encodeMc = (v: number): number[] => {
        const neg = v < 0;
        let mag = Math.abs(v);
        const out: number[] = [];
        for (;;) {
          if (mag < 0x40) {
            out.push((mag & 0x3f) | (neg ? 0x40 : 0));
            break;
          }
          out.push((mag & 0x7f) | 0x80);
          mag = Math.floor(mag / 128);
        }
        return out;
      };
      const encodeUmc = (val: number): number[] => {
        const out: number[] = [];
        let v = val >>> 0;
        do {
          let b = v & 0x7f;
          v >>>= 7;
          if (v !== 0) b |= 0x80;
          out.push(b);
        } while (v !== 0);
        return out;
      };

      class Bw {
        buf: number[] = [];
        bits = 0;
        bit(b: boolean) {
          if (this.bits % 8 === 0) this.buf.push(0);
          if (b) this.buf[this.bits >> 3] = (this.buf[this.bits >> 3] ?? 0) | (1 << (7 - (this.bits & 7)));
          this.bits += 1;
        }
        u(v: number, n: number) {
          for (let i = n - 1; i >= 0; i -= 1) this.bit(((v >>> i) & 1) !== 0);
        }
        rc(v: number) { this.u(v & 0xff, 8); }
        rs(v: number) { this.rc(v & 0xff); this.rc((v >>> 8) & 0xff); }
        bs(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v === 256) this.u(3, 2);
          else if (v < 256) { this.u(1, 2); this.rc(v); }
          else { this.u(0, 2); this.rs(v); }
        }
        bl(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v < 256) { this.u(1, 2); this.rc(v); }
          else { this.u(0, 2); this.rc(v); this.rc(v >>> 8); this.rc(v >>> 16); this.rc(v >>> 24); }
        }
        bd(v: number) {
          if (v === 0) this.u(2, 2);
          else if (v === 1) this.u(1, 2);
          else { this.u(0, 2); this.rd(v); }
        }
        rd(v: number) {
          const ab = new ArrayBuffer(8);
          new DataView(ab).setFloat64(0, v, true);
          for (const b of new Uint8Array(ab)) this.rc(b);
        }
        bot(v: number) { this.u(0, 2); this.rc(v); }
        tu(s: string) {
          this.bs(s.length);
          for (let i = 0; i < s.length; i += 1) this.rs(s.charCodeAt(i));
        }
        appendBits(other: Bw) {
          for (let i = 0; i < other.bits; i += 1) {
            this.bit((((other.buf[i >> 3] ?? 0) >>> (7 - (i & 7))) & 1) !== 0);
          }
        }
      }

      const packObj = (dat: Bw, strOpt: Bw | null, hdl: Bw): Uint8Array => {
        const body = new Bw();
        body.appendBits(dat);
        if (strOpt) {
          body.appendBits(strOpt);
          body.rs(strOpt.bits);
          body.bit(true);
        } else {
          body.bit(false);
        }
        const bitsize = body.bits;
        body.appendBits(hdl);
        const totalBytes = Math.ceil(body.bits / 8);
        const hdlBits = totalBytes * 8 - bitsize;
        while (body.buf.length < totalBytes) body.buf.push(0);
        const umc = encodeUmc(hdlBits);
        const out = new Uint8Array(2 + umc.length + totalBytes + 2);
        out[0] = totalBytes & 0xff;
        out[1] = (totalBytes >>> 8) & 0xff;
        out.set(umc, 2);
        out.set(body.buf, 2 + umc.length);
        const crc = odaCrc16(out.subarray(0, out.length - 2));
        out[out.length - 2] = crc & 0xff;
        out[out.length - 1] = (crc >>> 8) & 0xff;
        return out;
      };

      const makeBlockHeader = (handle: number, name: string, owned: number[]): Uint8Array => {
        const d = new Bw();
        d.bot(49); d.rc(0x01); d.rc(handle); d.bs(0); d.bl(0); d.bit(true); d.bs(0);
        for (let i = 0; i < 5; i += 1) d.bit(false);
        d.bl(owned.length); d.bd(0); d.bd(0); d.bd(0); d.rc(0); d.bl(0); d.bs(0); d.bit(true); d.rc(0);
        const s = new Bw();
        s.tu(name); s.tu(''); s.tu('');
        const h = new Bw();
        h.rc(0x41); h.rc(0x01); h.rc(0x00); h.rc(0x00);
        for (const oh of owned) { h.rc(0x41); h.rc(oh); }
        h.rc(0x00); h.rc(0x00);
        return packObj(d, s, h);
      };
      const makeLine = (handle: number, aci: number, x1: number, y1: number, x2: number, y2: number): Uint8Array => {
        const d = new Bw();
        d.bot(19); d.rc(0x01); d.rc(handle); d.bs(0); d.bit(false); d.u(2, 2); d.bl(0); d.bit(true);
        d.bs(aci); d.bd(1.0); d.u(0, 2); d.u(0, 2); d.u(0, 2); d.rc(0);
        d.bit(false); d.bit(false); d.bit(false); d.bs(0); d.rc(29);
        d.bit(true); d.rd(x1); d.u(3, 2); d.rd(x2); d.rd(y1); d.u(3, 2); d.rd(y2);
        d.bit(true); d.bit(true);
        const h = new Bw();
        h.rc(0x41); h.rc(0x10);
        return packObj(d, null, h);
      };

      const objBc = (() => {
        const d = new Bw();
        d.bot(48); d.rc(0x01); d.rc(0x01); d.bs(0); d.bl(0); d.bit(true); d.bl(0);
        const h = new Bw();
        h.rc(0x00); h.rc(0x41); h.rc(0x1f); h.rc(0x41); h.rc(0x30);
        return packObj(d, null, h);
      })();
      const objLc = (() => {
        const d = new Bw();
        d.bot(50); d.rc(0x01); d.rc(0x02); d.bs(0); d.bl(0); d.bit(true); d.bl(1);
        const h = new Bw();
        h.rc(0x00); h.rc(0x41); h.rc(0x10);
        return packObj(d, null, h);
      })();
      const objL0 = (() => {
        const d = new Bw();
        d.bot(51); d.rc(0x01); d.rc(0x10); d.bs(0); d.bl(0); d.bit(true); d.bs(0); d.bs(0x0010);
        d.bs(7); d.bl(0); d.rc(0);
        const s = new Bw(); s.tu('0');
        const h = new Bw(); h.rc(0x41); h.rc(0x02); h.rc(0x00); h.rc(0x00); h.rc(0x00);
        return packObj(d, s, h);
      })();
      const objMs = makeBlockHeader(0x1f, '*Model_Space', [0x40, 0x41, 0x42, 0x43, 0x44]);
      const objPs = makeBlockHeader(0x30, '*Paper_Space', []);
      // Red box + diagonal so WebGL2 canvas pixel verification is crisp and unambiguous.
      const l1 = makeLine(0x40, 1, 0, 0, 200, 0);
      const l2 = makeLine(0x41, 1, 200, 0, 200, 200);
      const l3 = makeLine(0x42, 1, 200, 200, 0, 200);
      const l4 = makeLine(0x43, 1, 0, 200, 0, 0);
      const l5 = makeLine(0x44, 1, 0, 0, 200, 200);

      const PAGE_SIZE = 0x7400; // 29,696 B
      const NUM_OBJ_PAGES = 9940; // 295,178,240 B = 295.18 MB (> 256 MiB)
      const page0 = new Uint8Array(PAGE_SIZE);
      let p0Cur = 0;
      const putP0 = (b: Uint8Array): number => {
        const off = p0Cur;
        page0.set(b, p0Cur);
        p0Cur += b.length;
        return off;
      };
      const offLc = putP0(objLc);
      const offL0 = putP0(objL0);
      const offPs = putP0(objPs);
      const offL1 = putP0(l1);
      const offL2 = putP0(l2);
      const offL3 = putP0(l3);
      const offL4 = putP0(l4);
      const offL5 = putP0(l5);

      const tailBase = (NUM_OBJ_PAGES - 1) * PAGE_SIZE; // 295,148,544
      const tailPage = new Uint8Array(PAGE_SIZE);
      let tCur = 4; // off = 295,148,548
      const putTail = (b: Uint8Array): number => {
        const off = tailBase + tCur;
        tailPage.set(b, tCur);
        tCur += b.length;
        return off;
      };
      const offBc = putTail(objBc);
      const offMs = putTail(objMs);

      // Build AcDb:Handles with 5-byte signed MC jumps (> 268 MB) + 0x00 microblock tail pad.
      const pairs: Array<[number, number]> = [
        [0x01, offBc],
        [0x02, offLc],
        [0x10, offL0],
        [0x1f, offMs],
        [0x30, offPs],
        [0x40, offL1],
        [0x41, offL2],
        [0x42, offL3],
        [0x43, offL4],
        [0x44, offL5],
      ];
      const hbody: number[] = [];
      let prevH = 0;
      let prevO = 0;
      for (const [h, o] of pairs) {
        hbody.push(...encodeUmc(h - prevH), ...encodeMc(o - prevO));
        prevH = h;
        prevO = o;
      }
      hbody.push(0x00, 0x00);
      const bsz = 2 + hbody.length;
      const hsec = new Uint8Array(bsz + 2 + 4);
      hsec[0] = (bsz >>> 8) & 0xff;
      hsec[1] = bsz & 0xff;
      hsec.set(hbody, 2);
      const hcrc = odaCrc16(hsec.subarray(0, bsz));
      hsec[bsz] = (hcrc >>> 8) & 0xff;
      hsec[bsz + 1] = hcrc & 0xff;
      hsec[bsz + 2] = 0x00;
      hsec[bsz + 3] = 0x02;
      const tcrc = odaCrc16(hsec.subarray(bsz + 2, bsz + 4));
      hsec[bsz + 4] = (tcrc >>> 8) & 0xff;
      hsec[bsz + 5] = tcrc & 0xff;

      const hdrRaw = Buffer.from('NO_HEADER_SENTINEL_R22', 'ascii');
      const hdrComp = encodeLz77Literals(hdrRaw);
      const hdlComp = encodeLz77Literals(hsec);
      const p0Comp = encodeLz77Literals(page0);
      const zeroComp = encodeLz77ZeroPage(PAGE_SIZE);
      const zeroCrc = odaAdler32(0, zeroComp);
      const tailComp = encodeLz77Literals(tailPage);
      const prevComp = encodeLz77ZeroPage(31744);

      const chunks: Uint8Array[] = [];
      let fileLen = 0x100;
      const fileHeader = new Uint8Array(0x100);
      Buffer.from('AC1024', 'ascii').copy(fileHeader, 0);
      fileHeader[0x13] = 30;
      chunks.push(fileHeader);

      const pageMapBuf = new Uint8Array((NUM_OBJ_PAGES + 16) * 16);
      const pmView = new DataView(pageMapBuf.buffer);
      let pmOff = 0;

      const infoBuf = new Uint8Array(20 + 4 * 96 + (NUM_OBJ_PAGES + 16) * 16);
      const infoView = new DataView(infoBuf.buffer);
      infoView.setUint32(0, 4, true);
      let infoOff = 20;

      const writeDataPage = (pid: number, secId: number, comp: Uint8Array, dataCrc: number, soff: number): number => {
        const addr = fileLen;
        const plain = new Uint8Array(32);
        const dv = new DataView(plain.buffer);
        dv.setUint32(0, 0x4163043b, true);
        dv.setUint32(4, secId, true);
        dv.setUint32(8, comp.length, true);
        dv.setUint32(12, 32 + comp.length, true);
        dv.setUint32(16, soff >>> 0, true);
        dv.setUint32(20, Math.floor(soff / 0x100000000) >>> 0, true);
        dv.setUint32(24, 0, true);
        dv.setUint32(28, dataCrc, true);
        const hdrCrc = odaAdler32(dataCrc, plain);
        dv.setUint32(24, hdrCrc, true);
        const mask = (0x4164536b ^ (addr >>> 0)) >>> 0;
        const page = new Uint8Array(32 + comp.length);
        const pdv = new DataView(page.buffer);
        for (let k = 0; k < 8; k += 1) {
          pdv.setUint32(k * 4, (dv.getUint32(k * 4, true) ^ mask) >>> 0, true);
        }
        page.set(comp, 32);
        chunks.push(page);
        fileLen += page.length;
        pmView.setInt32(pmOff, pid, true);
        pmView.setUint32(pmOff + 4, page.length, true);
        pmOff += 8;
        return addr;
      };
      const pushDescHeader = (name: string, secSize: number, numPages: number, maxDecomp: number, secId: number) => {
        infoView.setUint32(infoOff, secSize >>> 0, true);
        infoView.setUint32(infoOff + 4, Math.floor(secSize / 0x100000000) >>> 0, true);
        infoView.setUint32(infoOff + 8, numPages, true);
        infoView.setUint32(infoOff + 12, maxDecomp, true);
        infoView.setUint32(infoOff + 16, 0, true);
        infoView.setUint32(infoOff + 20, 2, true);
        infoView.setUint32(infoOff + 24, secId, true);
        infoView.setUint32(infoOff + 28, 0, true);
        Buffer.from(name, 'ascii').copy(infoBuf, infoOff + 32);
        infoOff += 96;
      };
      const pushPageRef = (pid: number, csz: number, soff: number) => {
        infoView.setInt32(infoOff, pid, true);
        infoView.setUint32(infoOff + 4, csz, true);
        infoView.setUint32(infoOff + 8, soff >>> 0, true);
        infoView.setUint32(infoOff + 12, Math.floor(soff / 0x100000000) >>> 0, true);
        infoOff += 16;
      };

      let nextPid = 1;
      const hdrPid = nextPid++;
      writeDataPage(hdrPid, 1, hdrComp, odaAdler32(0, hdrComp), 0);
      pushDescHeader('AcDb:Header', hdrRaw.length, 1, hdrRaw.length, 1);
      pushPageRef(hdrPid, hdrComp.length, 0);

      // Negative gap record
      chunks.push(new Uint8Array(0x20).fill(0xdd));
      fileLen += 0x20;
      pmView.setInt32(pmOff, -1, true);
      pmView.setUint32(pmOff + 4, 0x20, true);
      pmOff += 24;

      const hdlPid = nextPid++;
      writeDataPage(hdlPid, 2, hdlComp, odaAdler32(0, hdlComp), 0);
      pushDescHeader('AcDb:Handles', hsec.length, 1, hsec.length, 2);
      pushPageRef(hdlPid, hdlComp.length, 0);

      pushDescHeader('AcDb:AcDbObjects', NUM_OBJ_PAGES * PAGE_SIZE, NUM_OBJ_PAGES, PAGE_SIZE, 3);
      const p0Pid = nextPid++;
      const firstObjPageAddr = writeDataPage(p0Pid, 3, p0Comp, odaAdler32(0, p0Comp), 0);
      pushPageRef(p0Pid, p0Comp.length, 0);
      for (let i = 1; i < NUM_OBJ_PAGES - 1; i += 1) {
        const pid = nextPid++;
        const soff = i * PAGE_SIZE;
        writeDataPage(pid, 3, zeroComp, zeroCrc, soff);
        pushPageRef(pid, zeroComp.length, soff);
      }
      const tailPid = nextPid++;
      writeDataPage(tailPid, 3, tailComp, odaAdler32(0, tailComp), tailBase);
      pushPageRef(tailPid, tailComp.length, tailBase);

      const prevPid = nextPid++;
      writeDataPage(prevPid, 16, prevComp, odaAdler32(0, prevComp), 0);
      pushDescHeader('AcDb:Preview', 31744, 1, 31744, 16);
      pushPageRef(prevPid, prevComp.length, 0);

      const infoRaw = infoBuf.subarray(0, infoOff);
      const infoPid = nextPid++;
      const infoComp = encodeLz77Literals(infoRaw);
      const infoHdr = new Uint8Array(20);
      const ihDv = new DataView(infoHdr.buffer);
      ihDv.setUint32(0, 0x4163003b, true);
      ihDv.setUint32(4, infoRaw.length, true);
      ihDv.setUint32(8, infoComp.length, true);
      ihDv.setUint32(12, 2, true);
      ihDv.setUint32(16, odaAdler32(odaAdler32(0, infoHdr), infoComp), true);
      chunks.push(infoHdr, infoComp);
      fileLen += 20 + infoComp.length;
      pmView.setInt32(pmOff, infoPid, true);
      pmView.setUint32(pmOff + 4, 20 + infoComp.length, true);
      pmOff += 8;

      const mapRaw = pageMapBuf.subarray(0, pmOff);
      const mapPid = nextPid++;
      const mapAddr = fileLen;
      const mapComp = encodeLz77Literals(mapRaw);
      const mapHdr = new Uint8Array(20);
      const mhDv = new DataView(mapHdr.buffer);
      mhDv.setUint32(0, 0x41630e3b, true);
      mhDv.setUint32(4, mapRaw.length, true);
      mhDv.setUint32(8, mapComp.length, true);
      mhDv.setUint32(12, 2, true);
      mhDv.setUint32(16, odaAdler32(odaAdler32(0, mapHdr), mapComp), true);
      chunks.push(mapHdr, mapComp);
      fileLen += 20 + mapComp.length;

      const mirrorAddr = fileLen;
      const plainHdr = new Uint8Array(0x6c);
      Buffer.from('AcFssFcAJMB\0', 'ascii').copy(plainHdr, 0);
      const hDv = new DataView(plainHdr.buffer);
      hDv.setUint32(0x28, 10, true);
      hDv.setUint32(0x34, mirrorAddr >>> 0, true);
      hDv.setUint32(0x38, Math.floor(mirrorAddr / 0x100000000) >>> 0, true);
      hDv.setInt32(0x50, mapPid, true);
      hDv.setUint32(0x54, (mapAddr - 0x100) >>> 0, true);
      hDv.setInt32(0x5c, infoPid, true);
      hDv.setUint32(0x60, 4, true);
      hDv.setUint32(0x68, ieeeCrc32(plainHdr), true);
      const masked108 = unmaskR2004Header(plainHdr);
      fileHeader.set(masked108, 0x80);
      chunks.push(masked108);

      return { buf: Buffer.concat(chunks), firstObjPageAddr };
    };

    const { buf: dwg295, firstObjPageAddr } = buildR22Over256MiBDwg();
    await page.goto('/');

    // 1. Upload >256 MiB relocated incremental AC1024 DWG and verify WebGL2 rendering + tabs.
    await uploadBuffer(page, 'r22_relocated_295mb.dwg', dwg295);
    await waitForDrawingSettled(page, 'r22_relocated_295mb.dwg');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.locator('[data-testid="layout-panel"] [role="option"]')).toHaveCount(2);
    await page.keyboard.press('Escape');
    const modelRegion = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(modelRegion.redCount).toBeGreaterThan(80);

    // 2. Wipe primary header -> automatic secondHeaderAddr mirror recovery renders cleanly!
    const mirrorDwg = Buffer.from(dwg295);
    mirrorDwg.fill(0x55, 0x80, 0xec);
    await uploadBuffer(page, 'r22_mirror_recovery.dwg', mirrorDwg);
    await waitForDrawingSettled(page, 'r22_mirror_recovery.dwg');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);
    const mirrorRegion = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(mirrorRegion.redCount).toBeGreaterThan(80);

    // 3. 1-bit literal payload flip -> Fail-Closed 400 Bad Request via dataChecksum!
    const lz77HdrLen = 1 + Math.ceil((0x7400 - 18) / 255);
    const corruptDwg = Buffer.from(dwg295);
    const flipIdx = firstObjPageAddr + 32 + lz77HdrLen + 8;
    corruptDwg[flipIdx] = (corruptDwg[flipIdx] ?? 0) ^ 0x01;
    const rejectResp = await page.request.post('/api/v1/drawings', {
      multipart: {
        file: {
          name: 'r22_corrupt_data_crc.dwg',
          mimeType: 'application/octet-stream',
          buffer: corruptDwg,
        },
      },
    });
    expect(rejectResp.status()).toBe(400);

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R23: MTEXT inline \\F<primary>,<bigfont> SHX pair & BigFont compact punctuation clear lower section title with zero gap pixels', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const p1 =
      '1）暖通空调风管安装须严格按图施工：风口定位准确，支吊架间距合规，调试完成前严禁擅自改动。';
    const p9 =
      '9）冷冻水与冷却水主管按DN150及PN1.6设计，穿墙套管须依据GB50243规范预埋封堵，支吊架防锈涂装须满足设计要求，试压冲洗合格后方可绝热保温，竣工前须完成风量水力平衡调试验收。';
    const rawMtext =
      `\\A1;{\\Fgbenor,hztxt|c134;\\C7;${p1}` +
      '\\P2）风机盘管及新风机组就位前应核查预留孔洞尺寸与标高。' +
      '\\P3）空调风管采用镀锌钢板制作，咬口严密且漏风量符合规范。' +
      '\\P4）防火阀与排烟防火阀距墙体表面不大于200mm并设独立吊架。' +
      '\\P5）冷水管道最低点设泄水阀，最高点设自动排气阀并引至排水沟。' +
      '\\P6）管道保温层接缝须错开粘接严密，防潮层完整无破损渗漏。' +
      '\\P7）风管穿过变形缝两侧应设防火软接头并留足伸缩余量。' +
      '\\P8）机房内设备基础减振器须按荷载均匀布置并调平固定。' +
      `\\P${p9}}`;

    const r23Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '4',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'NOTE_MTEXT', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'SEC_TITLE', '70', '0', '62', '1', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'TABLE_GRID', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'TABLE', '2', 'STYLE', '70', '1',
      '0', 'STYLE', '2', 'PB-AC', '70', '0', '40', '0.0', '41', '0.8', '50', '0.0',
      '3', 'gbeitc.shx', '4', 'hztxt.shx',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      '0', 'TEXT', '5', '2301', '8', 'TABLE_GRID', '7', 'PB-AC',
      '10', '0.0', '20', '8600.0', '40', '169.229', '41', '0.8', '1', '一、暖通设计总说明',
      '0', 'MTEXT', '5', '2302', '8', 'NOTE_MTEXT', '7', 'PB-AC',
      '10', '0.0', '20', '8309.13', '40', '169.229', '41', '5921.613',
      '71', '1', '72', '1', '73', '1', '44', '1.0', '1', rawMtext,
      '0', 'TEXT', '5', '2303', '8', 'SEC_TITLE', '7', 'PB-AC',
      '10', '0.0', '20', '5213.22', '40', '169.229', '41', '0.8', '1', '二、主要空调设备参数表',
      '0', 'LINE', '5', '2304', '8', 'TABLE_GRID',
      '10', '0.0', '20', '5050.0', '11', '5921.613', '21', '5050.0',
      '0', 'LINE', '5', '2305', '8', 'TABLE_GRID',
      '10', '0.0', '20', '4400.0', '11', '5921.613', '21', '4400.0',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r23_mtext_inline_shx_pair.dxf', Buffer.from(r23Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r23_mtext_inline_shx_pair.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    // Wait for fonts & 2 animation frames so GlyphAtlas finishes lazy CJK rasterization.
    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;
      const bg = { r: 17, g: 19, b: 24 };

      let redMinX = w;
      let redMaxX = -1;
      let redMinY = h;
      let redMaxY = -1;
      let redCount = 0;

      let whiteMinX = w;
      let whiteMaxX = -1;
      let whiteMinY = h;
      let whiteMaxY = -1;
      let whiteCount = 0;

      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (r > 130 && g < 85 && b < 85) {
            redCount += 1;
            if (x < redMinX) redMinX = x;
            if (x > redMaxX) redMaxX = x;
            if (y < redMinY) redMinY = y;
            if (y > redMaxY) redMaxY = y;
          } else if (
            r > 120 &&
            g > 120 &&
            b > 120 &&
            Math.abs(r - g) < 30 &&
            Math.abs(g - b) < 30
          ) {
            whiteCount += 1;
            if (x < whiteMinX) whiteMinX = x;
            if (x > whiteMaxX) whiteMaxX = x;
            if (y < whiteMinY) whiteMinY = y;
            if (y > whiteMaxY) whiteMaxY = y;
          }
        }
      }

      const scanX0 = Math.max(0, Math.min(whiteMinX, redMinX));
      const scanX1 = Math.min(w - 1, Math.max(whiteMaxX, redMaxX));
      const gapY0 = whiteMaxY + 2;
      const gapY1 = redMinY - 2;
      let nonBgInGap = 0;
      if (gapY1 >= gapY0 && scanX1 >= scanX0) {
        for (let y = gapY0; y <= gapY1; y += 1) {
          for (let x = scanX0; x <= scanX1; x += 1) {
            const i = (y * w + x) * 4;
            const dist =
              Math.abs((data[i] ?? 0) - bg.r) +
              Math.abs((data[i + 1] ?? 0) - bg.g) +
              Math.abs((data[i + 2] ?? 0) - bg.b);
            if (dist > 30) {
              nonBgInGap += 1;
            }
          }
        }
      }

      let whiteInTitleBand = 0;
      if (redMaxY >= redMinY && scanX1 >= scanX0) {
        for (let y = redMinY; y <= redMaxY; y += 1) {
          for (let x = scanX0; x <= scanX1; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            if (r > 120 && g > 120 && b > 120 && Math.abs(r - g) < 30 && Math.abs(g - b) < 30) {
              whiteInTitleBand += 1;
            }
          }
        }
      }

      return {
        redCount,
        whiteCount,
        whiteMinY,
        whiteMaxY,
        redMinY,
        redMaxY,
        gapHeight: gapY1 - gapY0 + 1,
        nonBgInGap,
        whiteInTitleBand,
      };
    });

    expect(stats.whiteCount).toBeGreaterThan(200);
    expect(stats.redCount).toBeGreaterThan(50);
    expect(stats.gapHeight).toBeGreaterThanOrEqual(6);
    expect(stats.nonBgInGap).toBe(0);
    expect(stats.whiteInTitleBand).toBe(0);

    // Verify Ctrl+F search hits MTEXT critical clauses & lower section title cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, '严禁擅自改动');
    await assertSearchHit(page, '水力平衡调试验收');
    await assertSearchHit(page, '主要空调设备参数表');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R24: Sheet schedule-table cell text fits strictly inside column borders with zero neighbor-column bleed', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // 3-col x 4-row Sheet (ver=4, scale=150, row_h=7 -> 1050, text_h=5 -> 750, margin_ratio=0.20 -> pad=150):
    // - Col 0 (left neighbor, empty): w=14 -> 2100
    // - Col 1 (active cells): w=43 -> 6450 (padded avail_w = 6150)
    // - Col 2 (right neighbor, empty): w=14 -> 2100
    // Borders are ACI 5 (blue); cell text is ACI 3 (green).
    const w = new DwgBitWriter();
    w.writeBasicHeader(150.0);
    w.writeRc(4); // sheet_ver = 4
    // default CellAttr ver=1: style(0x04)|color(0x08)|align(0x10)|margin(0x20)|text_h(0x40) = 0x7C
    w.writeRc(1);
    w.writeRc(0x7c);
    w.pushHandle(0x204e); // _TEL_DIM
    w.writeBs(3); // ACI 3 green
    w.writeRc(5); // MC
    w.writeBd(0.2); // margin_ratio
    w.writeBd(5.0); // text_h_paper -> 750 world
    // 3 visible blue (ACI 5) grid styles: outer, inner_h, inner_v
    for (let i = 0; i < 3; i += 1) {
      w.writeRc(1);
      w.writeRc(1);
      w.writeBs(5);
      w.pushHandle(0);
      w.writeBd(0.0);
    }
    // TitleHeader (show = 0)
    w.writeRc(1);
    w.writeRc(1);
    w.writeRc(2);
    w.writeRc(0);
    w.writeBd(7.0);
    w.writeRc(0);
    w.writeRc(1);
    w.writeBs(0);
    w.writeRc(1);
    w.writeRc(0);
    w.writeString('');
    w.writeRc(1);
    w.writeRc(0);

    // 3 cols: [14, 43, 14]
    w.writeBs(3);
    for (const colW of [14.0, 43.0, 14.0]) {
      w.writeRc(1);
      w.writeRc(1);
      w.writeRc(0);
      w.writeRc(1);
      w.writeRc(2);
      w.writeRc(0);
      w.writeBd(colW);
    }
    // 4 rows: each h=7.0
    w.writeBs(4);
    for (let r = 0; r < 4; r += 1) {
      w.writeRc(1);
      w.writeRc(1);
      w.writeRc(2);
      w.writeRc(0);
      w.writeBd(7.0);
      w.writeRc(0);
    }
    w.writeBs(0); // n_merged = 0

    const rowTexts: Array<[string, number | null]> = [
      ['穿低压流体输送用焊接钢管(钢导管)敷设', null],
      ['280℃动作的常闭防烟阀', null],
      ['C-02A, 100X100 - 100X100', null],
      ['空调风管防烟防火阀联动控制', 0x204f],
    ];
    for (const [midTxt, styleOv] of rowTexts) {
      for (let c = 0; c < 3; c += 1) {
        w.writeRc(1); // Cell ver=1
        w.writeBs(0); // merge_idx
        w.writeRc(1); // CellAttr ver=1
        if (c === 1 && styleOv !== null) {
          w.writeRc(0x04);
          w.pushHandle(styleOv);
        } else {
          w.writeRc(0);
        }
        w.writeString(c === 1 ? midTxt : '');
      }
    }
    w.writeBd(7.0);
    w.writeRc(7); // BottomLeft at [0, 0, 0]
    w.write3Bd(0.0, 0.0, 0.0);
    w.writeBd(0.0);
    w.writeRc(0);

    const r24Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$DWGCODEPAGE', '3', 'ANSI_936',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      classesSection(['Sheet']),
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'STYLE', '70', '2',
      '0', 'STYLE', '5', '204E', '2', '_TEL_DIM', '70', '0', '40', '0.0', '41', '0.8', '50', '0.0',
      '3', 'SIMPLEX', '4', 'HZTXT',
      '0', 'STYLE', '5', '204F', '2', 'TT_SIMHEI', '70', '0', '40', '0.0', '41', '0.8', '50', '0.0',
      '3', '', '4', '',
      '1001', 'ACAD', '1000', 'SimHei', '1071', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      w.toDxfProxy('2401', '0', 500),
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r24_sheet_cell_fit.dxf', Buffer.from(r24Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r24_sheet_cell_fit.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;

      // Locate vertical and horizontal blue grid lines by column/row pixel counts.
      const colBlue = new Int32Array(w);
      const rowBlue = new Int32Array(h);
      let tblMinX = w;
      let tblMaxX = -1;
      let tblMinY = h;
      let tblMaxY = -1;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (b > 75 && b > r + 45 && b > g + 45) {
            colBlue[x] = (colBlue[x] ?? 0) + 1;
            rowBlue[y] = (rowBlue[y] ?? 0) + 1;
            if (x < tblMinX) tblMinX = x;
            if (x > tblMaxX) tblMaxX = x;
            if (y < tblMinY) tblMinY = y;
            if (y > tblMaxY) tblMaxY = y;
          }
        }
      }
      const tblW = Math.max(1, tblMaxX - tblMinX + 1);
      const tblH = Math.max(1, tblMaxY - tblMinY + 1);
      const vLines: number[] = [];
      let x = tblMinX;
      while (x <= tblMaxX) {
        if ((colBlue[x] ?? 0) > tblH * 0.5) {
          let xEnd = x;
          while (xEnd + 1 <= tblMaxX && (colBlue[xEnd + 1] ?? 0) > tblH * 0.5) {
            xEnd += 1;
          }
          vLines.push(Math.round((x + xEnd) / 2));
          x = xEnd + 1;
        } else {
          x += 1;
        }
      }
      const hLines: number[] = [];
      let y = tblMinY;
      while (y <= tblMaxY) {
        if ((rowBlue[y] ?? 0) > tblW * 0.5) {
          let yEnd = y;
          while (yEnd + 1 <= tblMaxY && (rowBlue[yEnd + 1] ?? 0) > tblW * 0.5) {
            yEnd += 1;
          }
          hLines.push(Math.round((y + yEnd) / 2));
          y = yEnd + 1;
        } else {
          y += 1;
        }
      }

      const [v0 = 0, v1 = 0, v2 = 0, v3 = 0] = vLines;
      let greenLeft = 0;
      let greenMiddle = 0;
      let greenRight = 0;
      const rowGreenCounts: number[] = [0, 0, 0, 0];
      if (vLines.length === 4 && hLines.length === 5) {
        for (let rIdx = 0; rIdx < 4; rIdx += 1) {
          const ry0 = (hLines[rIdx] ?? 0) + 2;
          const ry1 = (hLines[rIdx + 1] ?? 0) - 2;
          for (let py = ry0; py <= ry1; py += 1) {
            for (let px = v0; px <= v3; px += 1) {
              const i = (py * w + px) * 4;
              const r = data[i] ?? 0;
              const g = data[i + 1] ?? 0;
              const b = data[i + 2] ?? 0;
              if (g > 130 && r < 90 && b < 90) {
                if (px >= v0 + 2 && px <= v1 - 2) {
                  greenLeft += 1;
                } else if (px >= v1 + 2 && px <= v2 - 2) {
                  greenMiddle += 1;
                  rowGreenCounts[rIdx] = (rowGreenCounts[rIdx] ?? 0) + 1;
                } else if (px >= v2 + 2 && px <= v3 - 2) {
                  greenRight += 1;
                }
              }
            }
          }
        }
      }

      return {
        vLines,
        hLines,
        rowGreenCounts,
        greenLeft,
        greenMiddle,
        greenRight,
      };
    });

    expect(stats.vLines.length).toBe(4);
    expect(stats.hLines.length).toBe(5);
    expect(stats.greenMiddle).toBeGreaterThan(400);
    for (const rowCount of stats.rowGreenCounts) {
      expect(rowCount).toBeGreaterThan(60);
    }
    expect(stats.greenLeft).toBe(0);
    expect(stats.greenRight).toBe(0);

    // Verify Ctrl+F search indexes all 4 schedule rows cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, '穿低压流体输送用焊接钢管');
    await assertSearchHit(page, '280℃动作的常闭防烟阀');
    await assertSearchHit(page, 'C-02A, 100X100 - 100X100');
    await assertSearchHit(page, '空调风管防烟防火阀联动控制');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R25: keyhole inverted SPATIAL_FILTER unwraps finite $XCLIPFRAME and HATCH flag=33 extracts multi-island cycles while rejecting open gaps', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const r25Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '9', '$XCLIPFRAME', '280', '1',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '3',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'HATCH_GREEN', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'BLOCKS',
      '0', 'BLOCK', '8', '0', '2', 'KEYHOLE_BLK', '70', '0',
      '10', '0', '20', '0', '30', '0',
      // Red solid covering [500..4500, 1000..9000]; inverted keyhole [1500..3500, 3000..7000] punches a clean hole.
      dxfSolid('0', 1, 500, 1000, 4500, 9000),
      '0', 'TEXT', '8', '0', '10', '1800', '20', '4800', '40', '320', '1', 'KEYHOLE_CLIP_HIDDEN',
      '0', 'TEXT', '8', '0', '10', '750', '20', '1450', '40', '320', '1', 'KEYHOLE_OUTSIDE_KEEP',
      '0', 'ENDBLK', '8', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue outer reference frame [0..10000, 0..10000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '10000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '10000', '20', '0', '11', '10000', '21', '10000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '10000', '20', '10000', '11', '0', '21', '10000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '10000', '11', '0', '21', '0',
      // INSERT with keyhole inverted SPATIAL_FILTER bridging ±1e10 outer box to inner hole [1500..3500, 3000..7000]
      '0', 'INSERT', '5', '2510',
      '102', '{ACAD_XDICTIONARY', '360', '2511', '102', '}',
      '8', '0', '2', 'KEYHOLE_BLK', '10', '0', '20', '0', '30', '0',
      // HATCH flag=33 (External | Derived, non-polyline) with 2 closed islands + 1 unclosed dangling L-chain
      '0', 'HATCH', '5', '2520', '8', 'HATCH_GREEN', '62', '3',
      '10', '0', '20', '0', '30', '0',
      '210', '0', '220', '0', '230', '1',
      '2', 'SOLID',
      '70', '1',
      '71', '0',
      '91', '1',
      '92', '33',
      '93', '10',
      // Island 1: [5800..7300, 1500..4000]
      '72', '1', '10', '5800', '20', '1500', '11', '7300', '21', '1500',
      '72', '1', '10', '7300', '20', '1500', '11', '7300', '21', '4000',
      '72', '1', '10', '7300', '20', '4000', '11', '5800', '21', '4000',
      '72', '1', '10', '5800', '20', '4000', '11', '5800', '21', '1500',
      // Island 2: [7700..9200, 6000..8500]
      '72', '1', '10', '7700', '20', '6000', '11', '9200', '21', '6000',
      '72', '1', '10', '9200', '20', '6000', '11', '9200', '21', '8500',
      '72', '1', '10', '9200', '20', '8500', '11', '7700', '21', '8500',
      '72', '1', '10', '7700', '20', '8500', '11', '7700', '21', '6000',
      // Unclosed dangling L-chain (gap ~3605 >> tolerance): MUST NOT be forced closed into a giant triangle
      '72', '1', '10', '5800', '20', '4600', '11', '9200', '21', '4600',
      '72', '1', '10', '9200', '20', '4600', '11', '9200', '21', '5800',
      '97', '0',
      '75', '0',
      '76', '1',
      '98', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'OBJECTS',
      '0', 'DICTIONARY', '5', '2511', '100', 'AcDbDictionary', '3', 'ACAD_FILTER', '350', '2512',
      '0', 'DICTIONARY', '5', '2512', '100', 'AcDbDictionary', '3', 'SPATIAL', '350', '2513',
      '0', 'SPATIAL_FILTER', '5', '2513',
      '100', 'AcDbFilter',
      '100', 'AcDbSpatialFilter',
      '70', '9',
      '10', '-10000000000.0', '20', '-10000000000.0',
      '10', '10000000000.0', '20', '-10000000000.0',
      '10', '10000000000.0', '20', '10000000000.0',
      '10', '-10000000000.0', '20', '10000000000.0',
      '10', '1500.0', '20', '3000.0',
      '10', '1500.0', '20', '7000.0',
      '10', '3500.0', '20', '7000.0',
      '10', '3500.0', '20', '3000.0',
      '10', '1500.0', '20', '3000.0',
      '71', '1',
      '72', '0',
      '73', '0',
      IDENT_40,
      IDENT_40,
      '290', '0',
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r25_keyhole_xclip_hatch_multi.dxf', Buffer.from(r25Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r25_keyhole_xclip_hatch_multi.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;
      const bg = { r: 17, g: 19, b: 24 };

      // Detect blue [0..10000, 0..10000] reference frame to prove zoomToExtents filled the viewport.
      let minX = w;
      let maxX = -1;
      let minY = h;
      let maxY = -1;
      let blueCount = 0;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (b > 75 && b > r + 45 && b > g + 45) {
            blueCount += 1;
            if (x < minX) minX = x;
            if (x > maxX) maxX = x;
            if (y < minY) minY = y;
            if (y > maxY) maxY = y;
          }
        }
      }

      const sampleWorld = (wx0: number, wy0: number, wx1: number, wy1: number) => {
        const px0 = Math.max(0, Math.round(minX + (wx0 / 10000) * (maxX - minX)));
        const px1 = Math.min(w - 1, Math.round(minX + (wx1 / 10000) * (maxX - minX)));
        const py0 = Math.max(0, Math.round(minY + (1 - wy1 / 10000) * (maxY - minY)));
        const py1 = Math.min(h - 1, Math.round(minY + (1 - wy0 / 10000) * (maxY - minY)));
        let total = 0;
        let redCount = 0;
        let greenCount = 0;
        let nonBgCount = 0;
        for (let y = py0; y <= py1; y += 1) {
          for (let x = px0; x <= px1; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            total += 1;
            if (r > 130 && g < 85 && b < 85) redCount += 1;
            if (g > 130 && r < 90 && b < 90) greenCount += 1;
            const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
            if (dist > 30) nonBgCount += 1;
          }
        }
        return { total, redCount, greenCount, nonBgCount };
      };

      const frameW = maxX >= minX ? maxX - minX + 1 : 0;
      const frameH = maxY >= minY ? maxY - minY + 1 : 0;
      return {
        canvasW: w,
        canvasH: h,
        blueCount,
        frameW,
        frameH,
        keyholeLeftRing: sampleWorld(700, 3500, 1300, 6500),
        keyholeRightRing: sampleWorld(3700, 3500, 4300, 6500),
        keyholeInterior: sampleWorld(1800, 3400, 3200, 6600),
        hatchIsland1: sampleWorld(6050, 1800, 7050, 3700),
        hatchIsland2: sampleWorld(7950, 6300, 8950, 8200),
        danglingOpenGap: sampleWorld(7800, 4780, 8950, 5200),
      };
    });

    // Finite zoomToExtents: outer frame fills the viewport instead of collapsing to 1px under ±1e10.
    expect(stats.blueCount).toBeGreaterThan(200);
    expect(stats.frameW).toBeGreaterThan(stats.canvasW * 0.25);
    expect(stats.frameH).toBeGreaterThan(stats.canvasH * 0.4);

    // Inverted keyhole keeps outer red ring and clips interior cleanly to background.
    expect(stats.keyholeLeftRing.redCount).toBeGreaterThan(stats.keyholeLeftRing.total * 0.5);
    expect(stats.keyholeRightRing.redCount).toBeGreaterThan(stats.keyholeRightRing.total * 0.5);
    expect(stats.keyholeInterior.redCount).toBe(0);
    expect(stats.keyholeInterior.nonBgCount).toBe(0);

    // HATCH flag=33 renders both closed islands in green and leaves open dangling gap background-only.
    expect(stats.hatchIsland1.greenCount).toBeGreaterThan(stats.hatchIsland1.total * 0.5);
    expect(stats.hatchIsland2.greenCount).toBeGreaterThan(stats.hatchIsland2.total * 0.5);
    expect(stats.danglingOpenGap.greenCount).toBe(0);
    expect(stats.danglingOpenGap.nonBgCount).toBe(0);

    // Ctrl+F search verifies outside text is retained and keyhole interior text is clipped.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'KEYHOLE_OUTSIDE_KEEP');
    await assertSearchMiss(page, 'KEYHOLE_CLIP_HIDDEN');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R26: MTEXT \\px & world-unit \\p hanging indent render cleanly without overlap and 18-layout AppTopbar scrolls horizontally on mouse wheel', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const paperBlockLines: string[] = [];
    const layoutObjectLines: string[] = [];
    for (let i = 0; i < 17; i += 1) {
      const blkHandle = (0x3000 + i).toString(16).toUpperCase();
      const recHandle = (0x3100 + i).toString(16).toUpperCase();
      const layHandle = (0x3200 + i).toString(16).toUpperCase();
      const blkName = i === 0 ? '*Paper_Space' : `*Paper_Space${i - 1}`;
      const layName = `Sheet-${String(i + 1).padStart(2, '0')}`;
      paperBlockLines.push(
        '0', 'BLOCK', '5', blkHandle, '330', recHandle, '8', '0', '2', blkName, '70', '0',
        '10', '0', '20', '0', '30', '0',
        '0', 'ENDBLK', '8', '0',
      );
      layoutObjectLines.push(
        '0', 'LAYOUT', '5', layHandle,
        '100', 'AcDbPlotSettings', '72', '0',
        '100', 'AcDbLayout', '1', layName, '71', String(i + 1),
        '10', '0.0', '20', '0.0', '11', '297.0', '21', '210.0',
        '330', recHandle,
      );
    }

    const r26Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '9', '$TILEMODE', '70', '1',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '4',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'PX_TEXT', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'PW_TEXT', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'TABLE', '2', 'STYLE', '70', '1',
      '0', 'STYLE', '2', 'NOTE_ST', '70', '0', '40', '0.0', '41', '0.8', '50', '0.0',
      '3', 'gbeitc.shx', '4', 'hztxt.shx',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'BLOCKS',
      ...paperBlockLines,
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue reference frame [0..12000, 0..9000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '12000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '0', '11', '12000', '21', '9000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '9000', '11', '0', '21', '9000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '9000', '11', '0', '21', '0',
      // Brace-wrapped relative-em hanging indent ({\pxi-2,l3,t5;...}) at H=500 -> row 0 starts at X+500, wrapped rows at X+1500
      '0', 'MTEXT', '5', '2601', '8', 'PX_TEXT', '7', 'NOTE_ST',
      '10', '800.0', '20', '8200.0', '40', '500.0', '41', '10000.0',
      '71', '1', '72', '1', '73', '1', '44', '1.0',
      '1', '{\\pxi-2,l3,t5;1.\t第一条相对字高悬挂缩进施工说明文字，折行后第二行起始横坐标须严格对齐左缩进并保持清晰留白。}',
      // World-unit hanging indent (\pi-1000,l1500,t500;) at H=500 -> normalized to same i=-2, l=3 em hanging indent
      '0', 'MTEXT', '5', '2602', '8', 'PW_TEXT', '7', 'NOTE_ST',
      '10', '800.0', '20', '4200.0', '40', '500.0', '41', '10000.0',
      '71', '1', '72', '1', '73', '1', '44', '1.0',
      '1', '\\pi-1000,l1500,t500;2.\t第二条世界单位悬挂缩进施工说明文字，折行后第二行起始横坐标须严格对齐左缩进并保持清晰留白。',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'OBJECTS',
      ...layoutObjectLines,
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r26_mtext_indent_and_18_layouts.dxf', Buffer.from(r26Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r26_mtext_indent_and_18_layouts.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    // 1. Verify both \px (white) and \p (green) MTEXT blocks wrap with hanging indent and zero overlap.
    const textStats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;

      const whitePts: Array<[number, number]> = [];
      const greenPts: Array<[number, number]> = [];
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (r > 120 && g > 120 && b > 120 && Math.abs(r - g) < 30 && Math.abs(g - b) < 30) {
            whitePts.push([x, y]);
          } else if (g > 130 && r < 90 && b < 90) {
            greenPts.push([x, y]);
          }
        }
      }

      const analyzeBand = (pts: Array<[number, number]>) => {
        if (pts.length === 0) {
          return { count: 0, minY: h, maxY: -1, topMinX: w, lowerMinX: w };
        }
        let minY = h;
        let maxY = -1;
        for (const [, y] of pts) {
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
        const spanY = Math.max(1, maxY - minY);
        const topCutY = minY + spanY * 0.22;
        const lowerCutY = minY + spanY * 0.68;
        let topMinX = w;
        let lowerMinX = w;
        for (const [x, y] of pts) {
          if (y <= topCutY && x < topMinX) topMinX = x;
          if (y >= lowerCutY && x < lowerMinX) lowerMinX = x;
        }
        return { count: pts.length, minY, maxY, topMinX, lowerMinX };
      };

      return {
        pxBlock: analyzeBand(whitePts),
        pwBlock: analyzeBand(greenPts),
      };
    });

    expect(textStats.pxBlock.count).toBeGreaterThan(150);
    expect(textStats.pwBlock.count).toBeGreaterThan(150);
    expect(textStats.pxBlock.maxY + 4).toBeLessThan(textStats.pwBlock.minY);
    expect(textStats.pxBlock.lowerMinX - textStats.pxBlock.topMinX).toBeGreaterThanOrEqual(10);
    expect(textStats.pwBlock.lowerMinX - textStats.pwBlock.topMinX).toBeGreaterThanOrEqual(10);

    // 2. Verify Ctrl+F indexes both MTEXT paragraphs cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, '相对字高悬挂缩进');
    await assertSearchHit(page, '世界单位悬挂缩进');
    await page.keyboard.press('Escape');

    // 3. Verify 18-layout LayoutPanel renders all 18 options inside ScrollArea and scrolls vertically via mouse wheel.
    await page.getByTestId('btn-layout-switcher').click();
    const layoutPanel = page.getByTestId('layout-panel');
    await expect(layoutPanel).toBeVisible();
    await expect(page.getByTestId('layout-total-count')).toHaveText('18');
    const listbox = layoutPanel.locator('[role="listbox"]');
    await expect(listbox.locator('[role="option"]')).toHaveCount(18);
    const scroller = layoutPanel.locator('.xcad-scroller');
    const initialScrollTop = await scroller.evaluate((el) => el.scrollTop);
    expect(initialScrollTop).toBe(0);

    const scrollerBox = await scroller.boundingBox();
    expect(scrollerBox).not.toBeNull();
    await page.mouse.move(
      scrollerBox!.x + scrollerBox!.width / 2,
      scrollerBox!.y + scrollerBox!.height / 2,
    );
    await page.mouse.wheel(0, 240);

    await expect
      .poll(async () => scroller.evaluate((el) => el.scrollTop))
      .toBeGreaterThan(0);

    await page.mouse.wheel(0, -480);
    await expect
      .poll(async () => scroller.evaluate((el) => el.scrollTop))
      .toBe(0);
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R27: OLE2FRAME EMF table preserves white paper backing and dark ink across dark/gray/light themes with Ctrl+F search and zero-missing-image embedded 24-bit DIB', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // Pure-TS [MS-CFB] v3 (512B sector) container storing a single regular FAT stream (>= 4096 B).
    const buildCfbV3SingleStream = (streamName: string, rawPayload: Uint8Array): Uint8Array => {
      const sectorSize = 512;
      const streamLen = Math.max(4096, rawPayload.length);
      const numStreamSectors = Math.ceil(streamLen / sectorSize);
      const totalSectors = 2 + numStreamSectors; // sector 0 = FAT, sector 1 = Directory, 2.. = stream
      const out = new Uint8Array((1 + totalSectors) * sectorSize);
      const dv = new DataView(out.buffer);

      // File header (bytes 0..512)
      out.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1], 0);
      dv.setUint16(0x18, 0x003e, true); // MinorVersion
      dv.setUint16(0x1a, 0x0003, true); // MajorVersion = 3
      dv.setUint16(0x1c, 0xfffe, true); // ByteOrder = LE
      dv.setUint16(0x1e, 9, true); // SectorShift = 9 (512B)
      dv.setUint16(0x20, 6, true); // MiniSectorShift = 6 (64B)
      dv.setUint32(0x2c, 1, true); // Number of FAT sectors
      dv.setUint32(0x30, 1, true); // First directory sector = 1
      dv.setUint32(0x38, 0x1000, true); // MiniStreamCutoffSize = 4096
      dv.setUint32(0x3c, 0xfffffffe, true); // FirstMiniFatSector = ENDOFCHAIN
      dv.setUint32(0x40, 0, true); // Number of MiniFAT sectors
      dv.setUint32(0x44, 0xfffffffe, true); // FirstDifatSector = ENDOFCHAIN
      dv.setUint32(0x48, 0, true); // Number of DIFAT sectors
      dv.setUint32(0x4c, 0, true); // DIFAT[0] = sector 0 (FAT)
      for (let i = 1; i < 109; i += 1) {
        dv.setUint32(0x4c + i * 4, 0xffffffff, true); // FREESECT
      }

      // Sector 0 (offset 512): FAT
      const fatOff = sectorSize;
      for (let i = 0; i < 128; i += 1) {
        dv.setUint32(fatOff + i * 4, 0xffffffff, true);
      }
      dv.setUint32(fatOff + 0 * 4, 0xfffffffd, true); // FATSECT
      dv.setUint32(fatOff + 1 * 4, 0xfffffffe, true); // Directory ENDOFCHAIN
      for (let k = 0; k < numStreamSectors; k += 1) {
        const nextSec = k + 1 < numStreamSectors ? 2 + k + 1 : 0xfffffffe;
        dv.setUint32(fatOff + (2 + k) * 4, nextSec, true);
      }

      // Sector 1 (offset 1024): Directory (Entry 0 = Root Entry, Entry 1 = Stream)
      const writeDirEntry = (
        slot: number,
        name: string,
        objType: number,
        childId: number,
        startSector: number,
        size: number,
      ) => {
        const base = sectorSize * 2 + slot * 128;
        for (let i = 0; i < name.length; i += 1) {
          dv.setUint16(base + i * 2, name.charCodeAt(i), true);
        }
        dv.setUint16(base + name.length * 2, 0, true);
        dv.setUint16(base + 0x40, (name.length + 1) * 2, true);
        out[base + 0x42] = objType;
        out[base + 0x43] = 1; // Black RB node
        dv.setUint32(base + 0x44, 0xffffffff, true); // LeftSibling = NOSTREAM
        dv.setUint32(base + 0x48, 0xffffffff, true); // RightSibling = NOSTREAM
        dv.setUint32(base + 0x4c, childId >>> 0, true); // ChildID
        dv.setUint32(base + 0x74, startSector >>> 0, true); // StartingSectorLocation
        dv.setUint32(base + 0x78, size >>> 0, true); // StreamSize (low 32)
      };
      writeDirEntry(0, 'Root Entry', 5, 1, 0xfffffffe, 0);
      writeDirEntry(1, streamName, 2, 0xffffffff, 2, streamLen);

      // Sectors 2..: Stream payload (zero-padded to >= 4096 B so it uses regular FAT)
      out.set(rawPayload, sectorSize * 3);
      return out;
    };

    // Pure-TS [MS-EMF] vector table (1000x600 logical space) with PATCOPY header shading,
    // black #000000 grid lines, CJK + ASCII text ("OLE设备清单", "R27_TABLE_OK"), and an
    // unobstructed lower-right cell exposing pure #FFFFFF paper backing.
    const buildR27EmfTable = (): Uint8Array => {
      const records: Uint8Array[] = [];
      const u32Rec = (type: number, words: number[]): Uint8Array => {
        const buf = new Uint8Array((2 + words.length) * 4);
        const dv = new DataView(buf.buffer);
        dv.setUint32(0, type, true);
        dv.setUint32(4, buf.length, true);
        for (let i = 0; i < words.length; i += 1) {
          dv.setInt32(8 + i * 4, words[i] ?? 0, true);
        }
        return buf;
      };

      // Placeholder EMR_HEADER (108 B) patched once record count & total bytes are known.
      const hdr = new Uint8Array(108);
      records.push(hdr);

      // Mapping mode & extents
      records.push(u32Rec(17, [8])); // EMR_SETMAPMODE (MM_ANISOTROPIC)
      records.push(u32Rec(10, [0, 0])); // EMR_SETWINDOWORGEX
      records.push(u32Rec(9, [1000, 600])); // EMR_SETWINDOWEXTEX
      records.push(u32Rec(12, [0, 0])); // EMR_SETVIEWPORTORGEX
      records.push(u32Rec(11, [1000, 600])); // EMR_SETVIEWPORTEXTEX

      // Soft blue-tint header fill via EMR_CREATEBRUSHINDIRECT + EMR_BITBLT(PATCOPY)
      records.push(u32Rec(39, [1, 0, 0x00f5dcc8, 0])); // ihBrush=1, BS_SOLID, RGB(200,220,245)
      records.push(u32Rec(37, [1])); // EMR_SELECTOBJECT(1)
      const bitblt = new Uint8Array(100);
      const bdv = new DataView(bitblt.buffer);
      bdv.setUint32(0, 76, true); // EMR_BITBLT
      bdv.setUint32(4, 100, true);
      bdv.setInt32(8, 20, true);
      bdv.setInt32(12, 20, true);
      bdv.setInt32(16, 980, true);
      bdv.setInt32(20, 180, true);
      bdv.setInt32(24, 20, true); // xDest
      bdv.setInt32(28, 20, true); // yDest
      bdv.setInt32(32, 960, true); // cxDest
      bdv.setInt32(36, 160, true); // cyDest
      bdv.setUint32(40, 0x00f00021, true); // dwRop = PATCOPY
      bdv.setFloat32(52, 1.0, true); // xformSrc eM11
      bdv.setFloat32(64, 1.0, true); // xformSrc eM22
      records.push(bitblt);

      // Black #000000 grid lines via EMR_CREATEPEN + EMR_MOVETOEX / EMR_LINETO
      records.push(u32Rec(38, [2, 0, 4, 0, 0x00000000])); // ihPen=2, PS_SOLID, width=4, black
      records.push(u32Rec(37, [2])); // EMR_SELECTOBJECT(2)
      const addLine = (x0: number, y0: number, x1: number, y1: number) => {
        records.push(u32Rec(27, [x0, y0])); // EMR_MOVETOEX
        records.push(u32Rec(54, [x1, y1])); // EMR_LINETO
      };
      addLine(20, 20, 980, 20);
      addLine(20, 180, 980, 180);
      addLine(20, 380, 980, 380);
      addLine(20, 580, 980, 580);
      addLine(20, 20, 20, 580);
      addLine(500, 20, 500, 580);
      addLine(980, 20, 980, 580);

      // Font (ihFont=3, lfHeight=-72, GB2312_CHARSET=134, "SimSun") & black text color
      const fontRec = new Uint8Array(332);
      const fdv = new DataView(fontRec.buffer);
      fdv.setUint32(0, 82, true); // EMR_EXTCREATEFONTINDIRECTW
      fdv.setUint32(4, 332, true);
      fdv.setUint32(8, 3, true); // ihFont = 3
      fdv.setInt32(12, -72, true); // lfHeight
      fdv.setInt32(28, 400, true); // lfWeight
      fontRec[35] = 134; // lfCharSet = GB2312_CHARSET
      const face = 'SimSun';
      for (let i = 0; i < face.length; i += 1) {
        fdv.setUint16(40 + i * 2, face.charCodeAt(i), true);
      }
      records.push(fontRec);
      records.push(u32Rec(37, [3])); // EMR_SELECTOBJECT(3)
      records.push(u32Rec(24, [0x00000000])); // EMR_SETTEXTCOLOR = #000000
      records.push(u32Rec(22, [0])); // EMR_SETTEXTALIGN = TA_LEFT | TA_TOP

      const addExtTextOutW = (x: number, y: number, text: string) => {
        const strBytes = text.length * 2;
        const paddedStrBytes = (strBytes + 3) & ~3;
        const offString = 76;
        const offDx = offString + paddedStrBytes;
        const recSize = offDx + text.length * 4;
        const buf = new Uint8Array(recSize);
        const dv = new DataView(buf.buffer);
        dv.setUint32(0, 84, true); // EMR_EXTTEXTOUTW
        dv.setUint32(4, recSize, true);
        dv.setInt32(8, x, true);
        dv.setInt32(12, y, true);
        dv.setInt32(16, x + text.length * 50, true);
        dv.setInt32(20, y + 72, true);
        dv.setUint32(24, 1, true); // GM_COMPATIBLE
        dv.setFloat32(28, 1.0, true); // exScale
        dv.setFloat32(32, 1.0, true); // eyScale
        dv.setInt32(36, x, true); // ptlReference.x
        dv.setInt32(40, y, true); // ptlReference.y
        dv.setUint32(44, text.length, true); // nChars
        dv.setUint32(48, offString, true); // offString
        dv.setUint32(52, 0, true); // fOptions
        dv.setUint32(72, offDx, true); // offDx
        for (let i = 0; i < text.length; i += 1) {
          const code = text.charCodeAt(i);
          dv.setUint16(offString + i * 2, code, true);
          dv.setUint32(offDx + i * 4, code > 0x7f ? 60 : 38, true);
        }
        records.push(buf);
      };
      addExtTextOutW(50, 65, 'OLE设备清单');
      addExtTextOutW(50, 245, 'R27_TABLE_OK');

      // EMR_EOF (20 B)
      const eof = new Uint8Array(20);
      const edv = new DataView(eof.buffer);
      edv.setUint32(0, 14, true);
      edv.setUint32(4, 20, true);
      edv.setUint32(8, 0, true);
      edv.setUint32(12, 16, true);
      edv.setUint32(16, 20, true);
      records.push(eof);

      let totalBytes = 0;
      for (const r of records) totalBytes += r.length;

      const hdv = new DataView(hdr.buffer);
      hdv.setUint32(0, 1, true); // EMR_HEADER
      hdv.setUint32(4, 108, true);
      hdv.setInt32(8, 0, true);
      hdv.setInt32(12, 0, true);
      hdv.setInt32(16, 1000, true);
      hdv.setInt32(20, 600, true);
      hdv.setInt32(24, 0, true);
      hdv.setInt32(28, 0, true);
      hdv.setInt32(32, 10000, true);
      hdv.setInt32(36, 6000, true);
      hdv.setUint32(40, 0x464d4520, true); // " EMF"
      hdv.setUint32(44, 0x00010000, true);
      hdv.setUint32(48, totalBytes, true);
      hdv.setUint32(52, records.length, true);
      hdv.setUint16(56, 5, true); // nHandles
      hdv.setInt32(72, 1000, true);
      hdv.setInt32(76, 600, true);
      hdv.setInt32(80, 100, true);
      hdv.setInt32(84, 60, true);
      hdv.setInt32(100, 100000, true);
      hdv.setInt32(104, 60000, true);

      const out = new Uint8Array(totalBytes);
      let off = 0;
      for (const r of records) {
        out.set(r, off);
        off += r.length;
      }
      return out;
    };

    // Pure-TS 24-bit uncompressed BMP (64x64 vivid orange RGB(230, 80, 30)) for embedded DIB OLE test.
    const build24BitBmp = (width: number, height: number, r: number, g: number, b: number): Uint8Array => {
      const rowStride = (width * 3 + 3) & ~3;
      const pixelBytes = rowStride * height;
      const totalSize = 14 + 40 + pixelBytes;
      const out = new Uint8Array(totalSize);
      const dv = new DataView(out.buffer);
      out[0] = 0x42; // 'B'
      out[1] = 0x4d; // 'M'
      dv.setUint32(2, totalSize, true);
      dv.setUint32(10, 54, true); // bfOffBits
      dv.setUint32(14, 40, true); // biSize = BITMAPINFOHEADER
      dv.setInt32(18, width, true);
      dv.setInt32(22, height, true);
      dv.setUint16(26, 1, true); // biPlanes
      dv.setUint16(28, 24, true); // biBitCount = 24
      dv.setUint32(30, 0, true); // BI_RGB
      dv.setUint32(34, pixelBytes, true);
      for (let y = 0; y < height; y += 1) {
        for (let x = 0; x < width; x += 1) {
          const p = 54 + y * rowStride + x * 3;
          out[p] = b;
          out[p + 1] = g;
          out[p + 2] = r;
        }
      }
      return out;
    };

    // 128-byte 0x5580 OLE2FRAME outer affine header followed immediately by [MS-CFB] payload.
    const buildOle2FramePayload = (
      ul: [number, number, number],
      ur: [number, number, number],
      lr: [number, number, number],
      ll: [number, number, number],
      cfbBytes: Uint8Array,
    ): Uint8Array => {
      const out = new Uint8Array(128 + cfbBytes.length);
      const dv = new DataView(out.buffer);
      dv.setUint16(0, 0x5580, true);
      dv.setUint16(2, 2, true);
      dv.setUint32(4, 1, true);
      const writePt = (off: number, pt: [number, number, number]) => {
        dv.setFloat64(off, pt[0], true);
        dv.setFloat64(off + 8, pt[1], true);
        dv.setFloat64(off + 16, pt[2], true);
      };
      writePt(16, ul);
      writePt(40, ur);
      writePt(64, lr);
      writePt(88, ll);
      dv.setUint32(112, 1, true); // DVASPECT_CONTENT
      dv.setUint32(116, cfbBytes.length, true);
      out.set(cfbBytes, 128);
      return out;
    };

    const dxfOle2Frame = (
      handleHex: string,
      layer: string,
      userType: string,
      ul: [number, number, number],
      lr: [number, number, number],
      payload: Uint8Array,
    ): string => {
      const lines: string[] = [
        '0', 'OLE2FRAME',
        '5', handleHex,
        '100', 'AcDbEntity',
        '8', layer,
        '100', 'AcDbOle2Frame',
        '70', '2',
        '3', userType,
        '10', String(ul[0]), '20', String(ul[1]), '30', String(ul[2]),
        '11', String(lr[0]), '21', String(lr[1]), '31', String(lr[2]),
        '71', '3',
        '72', '0',
        '90', String(payload.length),
      ];
      for (let i = 0; i < payload.length; i += 120) {
        let hex = '';
        const end = Math.min(payload.length, i + 120);
        for (let j = i; j < end; j += 1) {
          hex += (payload[j] ?? 0).toString(16).toUpperCase().padStart(2, '0');
        }
        lines.push('310', hex);
      }
      lines.push('1', 'OLE');
      return lines.join('\r\n');
    };

    const vectorCfb = buildCfbV3SingleStream('CONTENTS', buildR27EmfTable());
    const vectorPayload = buildOle2FramePayload(
      [500, 7000, 0],
      [6500, 7000, 0],
      [6500, 1000, 0],
      [500, 1000, 0],
      vectorCfb,
    );

    const rasterCfb = buildCfbV3SingleStream('CONTENTS', build24BitBmp(64, 64, 230, 80, 30));
    const rasterPayload = buildOle2FramePayload(
      [7200, 6500, 0],
      [11500, 6500, 0],
      [11500, 1500, 0],
      [7200, 1500, 0],
      rasterCfb,
    );

    const r27Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '2',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue reference frame [0..12000, 0..8000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '12000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '0', '11', '12000', '21', '8000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '8000', '11', '0', '21', '8000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '8000', '11', '0', '21', '0',
      dxfOle2Frame('2701', '0', 'Static Enhanced Metafile', [500, 7000, 0], [6500, 1000, 0], vectorPayload),
      dxfOle2Frame('2702', '0', 'Paintbrush Picture', [7200, 6500, 0], [11500, 1500, 0], rasterPayload),
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    const uploadResponsePromise = page.waitForResponse(
      (resp) => resp.url().includes('/api/v1/drawings') && resp.request().method() === 'POST',
    );
    await uploadBuffer(page, 'r27_ole2frame_dual_track.dxf', Buffer.from(r27Dxf, 'utf8'));
    const uploadResp = await uploadResponsePromise;
    expect(uploadResp.status()).toBe(201);
    const uploadJson = (await uploadResp.json()) as { missingImages?: string[] };
    expect(uploadJson.missingImages ?? []).toEqual([]);

    await waitForDrawingSettled(page, 'r27_ole2frame_dual_track.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);
    await expect(page.getByTestId('missing-images-banner')).toHaveCount(0);

    // Wait for fonts and embedded raster texture decode/upload to settle.
    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const sampleR27Canvas = async () =>
      page.evaluate(() => {
        const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
        if (!canvas || canvas.width === 0 || canvas.height === 0) {
          throw new Error('cad-canvas missing');
        }
        const scratch = document.createElement('canvas');
        scratch.width = canvas.width;
        scratch.height = canvas.height;
        const ctx = scratch.getContext('2d', { willReadFrequently: true });
        if (!ctx) throw new Error('2D context missing');
        ctx.drawImage(canvas, 0, 0);
        const { width: w, height: h } = scratch;
        const data = ctx.getImageData(0, 0, w, h).data;

        // Locate blue [0..12000, 0..8000] reference frame (remains blue across all 3 themes).
        let minX = w;
        let maxX = -1;
        let minY = h;
        let maxY = -1;
        for (let y = 0; y < h; y += 1) {
          for (let x = 0; x < w; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            if (b > 75 && b > r + 45 && b > g + 45) {
              if (x < minX) minX = x;
              if (x > maxX) maxX = x;
              if (y < minY) minY = y;
              if (y > maxY) maxY = y;
            }
          }
        }

        const sampleWorld = (wx0: number, wy0: number, wx1: number, wy1: number) => {
          const px0 = Math.max(0, Math.round(minX + (wx0 / 12000) * (maxX - minX)));
          const px1 = Math.min(w - 1, Math.round(minX + (wx1 / 12000) * (maxX - minX)));
          const py0 = Math.max(0, Math.round(minY + (1 - wy1 / 8000) * (maxY - minY)));
          const py1 = Math.min(h - 1, Math.round(minY + (1 - wy0 / 8000) * (maxY - minY)));
          let total = 0;
          let whitePaperCount = 0;
          let darkInkCount = 0;
          let orangeRasterCount = 0;
          for (let y = py0; y <= py1; y += 1) {
            for (let x = px0; x <= px1; x += 1) {
              const i = (y * w + x) * 4;
              const r = data[i] ?? 0;
              const g = data[i + 1] ?? 0;
              const b = data[i + 2] ?? 0;
              total += 1;
              if (r >= 250 && g >= 250 && b >= 250) whitePaperCount += 1;
              if (r < 60 && g < 60 && b < 60) darkInkCount += 1;
              if (r > 180 && g > 45 && g < 130 && b < 75) orangeRasterCount += 1;
            }
          }
          return { total, whitePaperCount, darkInkCount, orangeRasterCount };
        };

        return {
          frameW: maxX >= minX ? maxX - minX + 1 : 0,
          frameH: maxY >= minY ? maxY - minY + 1 : 0,
          // Unobstructed lower-right cell of vector OLE table -> pure #FFFFFF paper backing
          paperCell: sampleWorld(4100, 1650, 5800, 2550),
          // Upper + middle table rows -> dark #000000 grid lines & text
          inkBand: sampleWorld(700, 3000, 6300, 6600),
          // Embedded 24-bit DIB bitmap interior -> vivid orange RGB(230, 80, 30)
          rasterBox: sampleWorld(7600, 1900, 11100, 6100),
        };
      });

    // Verify all 3 themes: dark, gray, and light.
    for (const theme of ['dark', 'gray', 'light'] as const) {
      await page.getByTestId('btn-display-settings').click();
      await page.getByTestId(`theme-option-${theme}`).click();
      await page.keyboard.press('Escape');
      await expect
        .poll(async () => page.evaluate(() => document.documentElement.getAttribute('data-theme')))
        .toBe(theme);

      await expect
        .poll(
          async () => {
            const s = await sampleR27Canvas();
            return s.rasterBox.orangeRasterCount;
          },
          { timeout: 10000 },
        )
        .toBeGreaterThan(200);

      const stats = await sampleR27Canvas();
      expect(stats.frameW, `${theme}: frameW`).toBeGreaterThan(200);
      expect(stats.frameH, `${theme}: frameH`).toBeGreaterThan(150);
      expect(
        stats.paperCell.whitePaperCount,
        `${theme}: OLE paper backing stays pure white (>= 250)`,
      ).toBeGreaterThan(stats.paperCell.total * 0.85);
      expect(
        stats.inkBand.darkInkCount,
        `${theme}: OLE grid lines & text stay dark and readable`,
      ).toBeGreaterThan(40);
      expect(
        stats.rasterBox.orangeRasterCount,
        `${theme}: embedded 24-bit DIB renders orange pixels`,
      ).toBeGreaterThan(stats.rasterBox.total * 0.6);
    }

    // Verify Ctrl+F full-text search indexes both CJK and ASCII OLE table text.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'OLE设备清单');
    await assertSearchHit(page, 'R27_TABLE_OK');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R28: O(k) hybrid proxy gate and StandardAecClassKind Core Architectural entities render geometry and searchable text in WebGL2', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    // 1. Hybrid fast-path: Wall carrying drawable 0x07 magenta polygon proxy graphics at [800..2600, 6800..8400]
    const fastPathWall = new StandardOdaBitWriter();
    fastPathWall.writeWallBase(120.0, 120.0, 100.0);
    fastPathWall.writeRc(0);
    fastPathWall.write3Bd(800.0, 7600.0, 0.0);
    fastPathWall.write3Bd(2600.0, 7600.0, 0.0);
    fastPathWall.writeBd(0.0);
    const drawableProxy = buildDrawablePolygonProxy(6, [
      [800, 6800, 0],
      [2600, 6800, 0],
      [2600, 8400, 0],
      [800, 8400, 0],
    ]);

    // 2. Hybrid 0x13-only shell -> native parametric Column (concrete fill in red) at [3600..5400, 6600..8400]
    const shellCol = new StandardOdaBitWriter();
    shellCol.writeColumnBase(100.0, 3000.0);
    shellCol.writeRc(0); // v = 0
    shellCol.writeSrc(0); // col_type
    shellCol.writeCurve2d(
      [
        [3600, 6600, 0],
        [5400, 6600, 0],
        [5400, 8400, 0],
        [3600, 8400, 0],
      ],
      true,
    );
    shellCol.writeSbl(0); // n_holes
    shellCol.writeRc(0); // fill_flag = 0 -> concrete solid fill

    // 3. Native parametric Wall (handle 0x2810, green) clipped by hosted Opening ("M1221")
    const nativeWall = new StandardOdaBitWriter();
    nativeWall.writeWallBase(200.0, 200.0, 100.0);
    nativeWall.writeRc(0);
    nativeWall.write3Bd(1000.0, 4400.0, 0.0);
    nativeWall.write3Bd(6500.0, 4400.0, 0.0);
    nativeWall.writeBd(0.0);

    const nativeOpening = new StandardOdaBitWriter();
    nativeOpening.writeEntityBase(0, { scale: 100.0 });
    nativeOpening.writeRc(0); // OpeningBase ver = 0
    nativeOpening.writeBl(0); // flags
    nativeOpening.writeString('M1221');
    nativeOpening.write3Bd(3550.0, 3800.0, 0.0);
    nativeOpening.pushHandle(0); // text_style_id
    nativeOpening.writeBs(7); // label_color
    // 10 x BD: ds[0]=text_h_mm, ds[2]=open_h, ds[4]=wall_w
    for (const d of [3.5, 0.0, 2100.0, 0.0, 400.0, 0.0, 0.0, 0.0, 0.0, 0.0]) {
      nativeOpening.writeBd(d);
    }
    nativeOpening.writeCurve2d([], false);
    for (let i = 0; i < 4; i += 1) nativeOpening.pushHandle(0);
    nativeOpening.writeBd(0.0);
    nativeOpening.writeBd(0.0);
    nativeOpening.writeRc(0); // Opening v = 0
    nativeOpening.writeBl(0); // sub_type = 0 (swing door)
    nativeOpening.pushHandle(0x2810); // host_wall_id
    nativeOpening.writeSrc(0); // align_flag
    nativeOpening.write3Bd(3750.0, 4400.0, 0.0);
    nativeOpening.writeBd(1200.0); // width
    nativeOpening.writeBd(0.0); // angle
    nativeOpening.writeRc(0); // flip_flags
    nativeOpening.pushHandle(0);
    nativeOpening.pushHandle(0);
    nativeOpening.writeBd(0.0);
    nativeOpening.writeBd(0.0);
    nativeOpening.writeBd(0.0);
    nativeOpening.writeSrc(0);
    nativeOpening.writeBd(0.0);

    // 4. Native parametric AxisLabel ("A1") at bottom-left
    const axisLabel = new StandardOdaBitWriter();
    axisLabel.writeSymbBase(100.0);
    axisLabel.writeRc(0); // v = 0
    axisLabel.writeCurve2d(
      [
        [1500, 1500, 0],
        [1500, 2800, 0],
      ],
      false,
    );
    axisLabel.writeBs(1); // n_items
    axisLabel.writeString('A1');
    axisLabel.writeBd(0.0);
    axisLabel.writeBd(0.0);
    axisLabel.writeBd(0.0);
    axisLabel.writeBs(0);
    axisLabel.writeBs(1); // axis_flags
    axisLabel.writeBd(0.0);
    axisLabel.writeBd(2.0);
    axisLabel.writeBd(2.0);
    axisLabel.writeBd(4.0); // radius_mm
    axisLabel.writeBit(0);

    // 5. Native parametric SymbElevation ("±0.000") at top-right
    const elevSym = new StandardOdaBitWriter();
    elevSym.writeSymbBase(100.0);
    elevSym.writeRc(0); // v = 0
    elevSym.writeRc(0); // elev_style
    elevSym.write3Bd(8200.0, 7400.0, 0.0);
    elevSym.writeString('±0.000');
    elevSym.writeBd(15.0); // bar_len_mm
    elevSym.writeBd(0.0);
    elevSym.writeBd(0.0);
    elevSym.writeBd(0.0);
    elevSym.write3Bd(0.0, 0.0, 0.0);
    elevSym.writeRc(0);
    elevSym.writeString('');
    elevSym.write3Bd(0.0, 0.0, 0.0);

    // 6. Native parametric Sheet (2x2 schedule table with "R28_SHEET_OK") at bottom-center
    const stdSheet = new StandardOdaBitWriter();
    stdSheet.writeEntityBase(0, { scale: 100.0 });
    stdSheet.writeRc(0); // v = 0
    // CellAttr default_attr
    stdSheet.writeRc(1);
    stdSheet.writeRc(0x7c);
    stdSheet.pushHandle(0);
    stdSheet.writeBs(7);
    stdSheet.writeRc(5);
    stdSheet.writeBd(0.15);
    stdSheet.writeBd(3.5);
    // 3 x LineStyle (outer, inner_h, inner_v)
    for (let i = 0; i < 3; i += 1) {
      stdSheet.writeRc(1);
      stdSheet.writeRc(1);
      stdSheet.writeBs(5);
      stdSheet.pushHandle(0);
      stdSheet.writeBd(0.0);
    }
    // TitleHeader (show = 0)
    stdSheet.writeRc(1);
    stdSheet.writeRc(1);
    stdSheet.writeRc(2);
    stdSheet.writeRc(0);
    stdSheet.writeBd(6.0);
    stdSheet.writeRc(0);
    stdSheet.writeRc(1);
    stdSheet.writeBs(0);
    stdSheet.writeRc(1);
    stdSheet.writeRc(0);
    stdSheet.writeString('');
    stdSheet.writeRc(1);
    stdSheet.writeRc(0);
    stdSheet.writeBd(7.0); // def_row_h
    stdSheet.writeRc(2); // corner_mode = 2 (BottomLeft)
    stdSheet.write3Bd(3600.0, 1200.0, 0.0);
    stdSheet.writeBd(0.0); // rot_angle
    stdSheet.writeRc(0); // auto_mode
    // 2 cols x 14mm (1400 world)
    stdSheet.writeBs(2);
    for (let c = 0; c < 2; c += 1) {
      stdSheet.writeRc(1);
      stdSheet.writeRc(1);
      stdSheet.writeRc(0);
      stdSheet.writeRc(1);
      stdSheet.writeRc(2);
      stdSheet.writeRc(0);
      stdSheet.writeBd(14.0);
    }
    // 2 rows x 7mm (700 world)
    stdSheet.writeBs(2);
    for (let r = 0; r < 2; r += 1) {
      stdSheet.writeRc(1);
      stdSheet.writeRc(1);
      stdSheet.writeRc(2);
      stdSheet.writeRc(0);
      stdSheet.writeBd(7.0);
      stdSheet.writeRc(0);
    }
    stdSheet.writeBs(0); // n_merged
    for (const cellText of ['编号', '名称', 'S1', 'R28_SHEET_OK']) {
      stdSheet.writeRc(1);
      stdSheet.writeBs(0);
      stdSheet.writeRc(1);
      stdSheet.writeRc(0);
      stdSheet.writeString(cellText);
    }

    // 7. Polymorphic Space ("配电室R28") at bottom-right
    const stdSpace = new StandardOdaBitWriter();
    stdSpace.writeEntityBase(2, { polymorphic: true, impTypeId: 0, impVer: 0, scale: 100.0 });
    stdSpace.writeRc(0); // v = 0
    stdSpace.write3Bd(8400.0, 3200.0, 0.0);
    stdSpace.writeString('R28');
    stdSpace.writeString('配电室R28');
    stdSpace.writeCurve2d(
      [
        [7200, 1400, 0],
        [11200, 1400, 0],
        [11200, 4400, 0],
        [7200, 4400, 0],
      ],
      true,
    );
    stdSpace.writeCurve2d([], false);
    stdSpace.writeBl(1); // display_flags
    stdSpace.pushHandle(0);
    stdSpace.writeBd(4.0); // text_h_mm
    stdSpace.writeBd(0.0); // text_rot
    stdSpace.writeBd(100.0); // space_scale
    stdSpace.writeIdArray();
    stdSpace.writeIdArray();
    stdSpace.writeSrc(0);
    stdSpace.writeString('');
    stdSpace.writeBs(0);
    stdSpace.pushHandle(0);
    stdSpace.writeBd(0.0);
    stdSpace.writeBd(0.0);
    stdSpace.writeRc(0);
    stdSpace.writeString('');
    stdSpace.writeBs(0);

    const r28Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      stdClassesSection([
        'Wall',
        'Opening',
        'Column',
        'AxisLabel',
        'SymbElevation',
        'Sheet',
        'Space',
      ]),
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '4',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'COL_RED', '70', '0', '62', '1', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'WALL_GREEN', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue reference frame [0..12000, 0..9000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '12000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '0', '11', '12000', '21', '9000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '9000', '11', '0', '21', '9000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '9000', '11', '0', '21', '0',
      fastPathWall.toDxfProxy('2801', '0', 500, drawableProxy),
      shellCol.toDxfProxy('2802', 'COL_RED', 502, buildSelectionMarkerOnlyProxy(1)),
      nativeWall.toDxfProxy('2810', 'WALL_GREEN', 500),
      nativeOpening.toDxfProxy('2811', '0', 501),
      axisLabel.toDxfProxy('2812', '0', 503),
      elevSym.toDxfProxy('2813', '0', 504),
      stdSheet.toDxfProxy('2814', '0', 505),
      stdSpace.toDxfProxy('2815', '0', 506),
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r28_standard_oda_core_arch.dxf', Buffer.from(r28Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r28_standard_oda_core_arch.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;
      const bg = { r: 17, g: 19, b: 24 };

      let minX = w;
      let maxX = -1;
      let minY = h;
      let maxY = -1;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (b > 75 && b > r + 45 && b > g + 45) {
            if (x < minX) minX = x;
            if (x > maxX) maxX = x;
            if (y < minY) minY = y;
            if (y > maxY) maxY = y;
          }
        }
      }

      const sampleWorld = (wx0: number, wy0: number, wx1: number, wy1: number) => {
        const px0 = Math.max(0, Math.round(minX + (wx0 / 12000) * (maxX - minX)));
        const px1 = Math.min(w - 1, Math.round(minX + (wx1 / 12000) * (maxX - minX)));
        const py0 = Math.max(0, Math.round(minY + (1 - wy1 / 9000) * (maxY - minY)));
        const py1 = Math.min(h - 1, Math.round(minY + (1 - wy0 / 9000) * (maxY - minY)));
        let total = 0;
        let magentaCount = 0;
        let redCount = 0;
        let greenCount = 0;
        let nonBgCount = 0;
        for (let y = py0; y <= py1; y += 1) {
          for (let x = px0; x <= px1; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            total += 1;
            if (r > 130 && b > 130 && g < 90) magentaCount += 1;
            if (r > 130 && g < 85 && b < 85) redCount += 1;
            if (g > 130 && r < 90 && b < 90) greenCount += 1;
            const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
            if (dist > 30) nonBgCount += 1;
          }
        }
        return { total, magentaCount, redCount, greenCount, nonBgCount };
      };

      return {
        frameW: maxX >= minX ? maxX - minX + 1 : 0,
        frameH: maxY >= minY ? maxY - minY + 1 : 0,
        proxyFastPathBox: sampleWorld(1100, 7100, 2300, 8100),
        columnBox: sampleWorld(3900, 6900, 5100, 8100),
        wallLeftSpan: sampleWorld(1200, 4050, 2800, 4750),
        wallRightSpan: sampleWorld(4700, 4050, 6300, 4750),
        axisRegion: sampleWorld(800, 900, 2400, 3200),
        elevRegion: sampleWorld(7600, 6800, 10600, 8200),
      };
    });

    expect(stats.frameW).toBeGreaterThan(200);
    expect(stats.frameH).toBeGreaterThan(150);
    // Drawable 0x07 proxy fast-path renders magenta polygon.
    expect(stats.proxyFastPathBox.magentaCount).toBeGreaterThan(stats.proxyFastPathBox.total * 0.5);
    // 0x13-only shell bypasses proxy fast-path and renders native concrete-filled red Column.
    expect(stats.columnBox.redCount).toBeGreaterThan(stats.columnBox.total * 0.5);
    // Native green Wall spans render on both sides of the Opening cutout.
    expect(stats.wallLeftSpan.greenCount).toBeGreaterThan(15);
    expect(stats.wallRightSpan.greenCount).toBeGreaterThan(15);
    // AxisLabel & SymbElevation emit visible non-background WebGL2 primitives.
    expect(stats.axisRegion.nonBgCount).toBeGreaterThan(15);
    expect(stats.elevRegion.nonBgCount).toBeGreaterThan(15);

    // Ctrl+F indexes Opening, AxisLabel, SymbElevation, Sheet, and Space text cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'M1221');
    await assertSearchHit(page, '±0.000');
    await assertSearchHit(page, 'R28_SHEET_OK');
    await assertSearchHit(page, '配电室R28');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R29: StandardAecClassKind Core MEP entities render HVAC ducts, VRF branch triangle, plumbing pipe/fitting, and searchable duct callout in WebGL2', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const writeDuctBase = (w: StandardOdaBitWriter, width: number, height: number) => {
      w.writeRc(0); // DuctBase v = 0
      w.writeBl(0); // shape = 0 (rect)
      w.writeBd(width);
      w.writeBd(height);
      w.writeBit(0);
      w.writeBit(0);
      w.writeBit(0);
      w.writeString('SA');
      for (let i = 0; i < 5; i += 1) {
        w.writeRc(0);
        w.pushHandle(0);
        w.writeBd(0.0);
        w.writeBd(0.0);
      }
      w.writeIdArray();
      w.writeIdArray();
      w.writeBit(0);
      w.writeBd(0.0);
    };

    // 1. Horizontal straight HvacDuct (imp=0, green) across [1000..5600, 5800..6600]
    const hvacHoriz = new StandardOdaBitWriter();
    hvacHoriz.writePipeBase(0, [0, 0, 1], 100.0);
    writeDuctBase(hvacHoriz, 800.0, 500.0);
    hvacHoriz.write3Bd(1000.0, 6200.0, 0.0);
    hvacHoriz.write3Bd(5600.0, 6200.0, 0.0);
    hvacHoriz.writeBd(0.0);
    hvacHoriz.writeBit(0);

    // 2. Vertical shaft riser HvacDuct (imp=1, green) at (7600, 6200)
    const hvacRiser = new StandardOdaBitWriter();
    hvacRiser.writePipeBase(1, [1, 0, 0], 100.0);
    writeDuctBase(hvacRiser, 1000.0, 800.0);
    hvacRiser.write3Bd(7600.0, 6200.0, 0.0);
    hvacRiser.writeBit(0);
    hvacRiser.writeBd(3000.0);
    hvacRiser.writeBit(0);
    hvacRiser.writeBit(0);

    // 3. HvacPipeFitting (imp=8 VRF refrigerant branch triangle, red) at (9800, 6200)
    const vrfBranch = new StandardOdaBitWriter();
    vrfBranch.writePipeNodeBase(8, [9800, 6200, 0], 100.0);
    vrfBranch.writeRc(0);
    vrfBranch.writeString('VRF');
    vrfBranch.writeBit(0);
    vrfBranch.writeBit(0);
    vrfBranch.writeBd(0.0);
    vrfBranch.writeString('');
    vrfBranch.writeBit(0);
    vrfBranch.writeBd(0.0);
    for (let i = 0; i < 4; i += 1) {
      vrfBranch.writeRc(0);
      vrfBranch.pushHandle(0);
      vrfBranch.writeBd(0.0);
      vrfBranch.writeBd(0.0);
    }
    // BranchDefList: n = 1
    vrfBranch.writeBl(1);
    vrfBranch.writeRc(0); // bv = 0
    vrfBranch.writeBl(0); // shape
    vrfBranch.writeBd(200.0);
    vrfBranch.writeBd(200.0);
    vrfBranch.write3Bd(9800.0, 6200.0, 0.0);
    vrfBranch.write3Bd(1.0, 0.0, 0.0);
    vrfBranch.write3Bd(0.0, 0.0, 1.0);
    vrfBranch.writeBl(0);
    // imp == 8 tail
    vrfBranch.writeRc(0); // v = 0
    vrfBranch.writeBit(0); // b_flip
    vrfBranch.writeBd(900.0); // tri_height
    vrfBranch.writeBd(400.0); // stub_len
    vrfBranch.writeBl(0);
    vrfBranch.writeBit(0);
    vrfBranch.writeBl(0);
    vrfBranch.writeBd(0.0);

    // 4. Horizontal PlumbingPipe (imp=0, cyan) across [1000..5600, 2600]
    const wtPipe = new StandardOdaBitWriter();
    wtPipe.writePipeBase(0, [0, 0, 1], 100.0);
    wtPipe.writeRc(0); // WtPipeBase v = 0
    wtPipe.writeString('J');
    wtPipe.writeString('DN100');
    wtPipe.writeBd(100.0);
    wtPipe.writeBl(0);
    wtPipe.writeBd(110.0);
    wtPipe.pushHandle(0);
    wtPipe.writeSrc(1); // double-line mode
    wtPipe.writeSrc(0);
    wtPipe.writeString('');
    wtPipe.writeBd(0.0);
    wtPipe.pushHandle(0);
    wtPipe.writeBit(0);
    // imp == 0 horizontal segment
    wtPipe.write3Bd(1000.0, 2600.0, 0.0);
    wtPipe.write3Bd(5600.0, 2600.0, 0.0);
    wtPipe.writeBd(0.0);
    wtPipe.writeBd(0.0);
    wtPipe.writeBd(0.0);
    wtPipe.writeBl(0);

    // 5. PlumbingFitting (imp=3 tee, cyan) at (5600, 2600)
    const wtTee = new StandardOdaBitWriter();
    wtTee.writePipeNodeBase(3, [5600, 2600, 0], 100.0);
    wtTee.writeRc(1); // v = 1
    wtTee.writeBd(0.0);
    wtTee.pushHandle(0);
    wtTee.writeSrc(0); // single-line
    wtTee.writeBl(2); // n_branches = 2
    for (const [px, py, dx, dy] of [
      [6800, 2600, 1, 0],
      [5600, 3800, 0, 1],
    ] as const) {
      wtTee.writeBd(100.0);
      wtTee.writeBd(110.0);
      wtTee.write3Bd(px, py, 0.0);
      wtTee.writeBit(0);
      wtTee.writeBit(0);
      wtTee.writeBd(0.0);
      wtTee.write3Bd(dx, dy, 0.0);
      wtTee.writeBl(0);
      wtTee.writeBd(0.0); // v > 0
    }
    wtTee.writeString('J');
    wtTee.pushHandle(0);
    wtTee.writeBit(0);

    // 6. HvacLabel (imp=0 duct callout "SA-800x500", white)
    const hvacLabel = new StandardOdaBitWriter();
    hvacLabel.writeEntityBase(2, { polymorphic: true, impTypeId: 0, impVer: 0, scale: 100.0 });
    hvacLabel.writeRc(0); // v = 0
    hvacLabel.writeBl(1); // n_items = 1
    hvacLabel.writeRc(0);
    hvacLabel.writeString('SA-800x500');
    hvacLabel.writeString('');
    hvacLabel.writeString('');
    hvacLabel.writeString('');
    hvacLabel.writeBl(0);
    hvacLabel.writeBl(0);
    hvacLabel.writeBit(0);
    hvacLabel.writeString('');
    hvacLabel.writeBl(0);
    hvacLabel.writeBd(4.0); // text_h_mm
    // style_block: H, 4xBD, 3xH, BD width_factor, B
    hvacLabel.pushHandle(0);
    hvacLabel.writeBd(0.0);
    hvacLabel.writeBd(0.0);
    hvacLabel.writeBd(0.0);
    hvacLabel.writeBd(0.0);
    hvacLabel.pushHandle(0);
    hvacLabel.pushHandle(0);
    hvacLabel.pushHandle(0);
    hvacLabel.writeBd(0.8);
    hvacLabel.writeBit(0);
    hvacLabel.pushHandle(0); // host_id
    // imp == 0 tail
    hvacLabel.write3Bd(2200.0, 4400.0, 0.0); // text_pos
    hvacLabel.write3Bd(3000.0, 6200.0, 0.0); // attach_pt
    hvacLabel.write3Bd(2600.0, 4800.0, 0.0); // elbow_pt
    hvacLabel.writeBd(0.0); // rot_rad
    hvacLabel.writeBl(0);
    hvacLabel.writeBl(0);
    hvacLabel.writeBl(0);
    hvacLabel.writeBd(0.0);
    hvacLabel.writeBit(0);

    const r29Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      stdClassesSection([
        'HvacDuct',
        'HvacPipeFitting',
        'PlumbingPipe',
        'PlumbingFitting',
        'HvacLabel',
      ]),
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '5',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'DUCT_GREEN', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'VRF_RED', '70', '0', '62', '1', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'PIPE_CYAN', '70', '0', '62', '4', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue reference frame [0..12000, 0..8000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '12000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '0', '11', '12000', '21', '8000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '12000', '20', '8000', '11', '0', '21', '8000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '8000', '11', '0', '21', '0',
      hvacHoriz.toDxfProxy('2901', 'DUCT_GREEN', 500),
      hvacRiser.toDxfProxy('2902', 'DUCT_GREEN', 500),
      vrfBranch.toDxfProxy('2903', 'VRF_RED', 501),
      wtPipe.toDxfProxy('2904', 'PIPE_CYAN', 502),
      wtTee.toDxfProxy('2905', 'PIPE_CYAN', 503),
      hvacLabel.toDxfProxy('2906', '0', 504),
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r29_standard_oda_core_mep.dxf', Buffer.from(r29Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r29_standard_oda_core_mep.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;

      let minX = w;
      let maxX = -1;
      let minY = h;
      let maxY = -1;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (b > 75 && b > r + 45 && b > g + 45) {
            if (x < minX) minX = x;
            if (x > maxX) maxX = x;
            if (y < minY) minY = y;
            if (y > maxY) maxY = y;
          }
        }
      }

      const sampleWorld = (wx0: number, wy0: number, wx1: number, wy1: number) => {
        const px0 = Math.max(0, Math.round(minX + (wx0 / 12000) * (maxX - minX)));
        const px1 = Math.min(w - 1, Math.round(minX + (wx1 / 12000) * (maxX - minX)));
        const py0 = Math.max(0, Math.round(minY + (1 - wy1 / 8000) * (maxY - minY)));
        const py1 = Math.min(h - 1, Math.round(minY + (1 - wy0 / 8000) * (maxY - minY)));
        let greenCount = 0;
        let redCount = 0;
        let cyanCount = 0;
        for (let y = py0; y <= py1; y += 1) {
          for (let x = px0; x <= px1; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            if (g > 130 && r < 90 && b < 90) greenCount += 1;
            if (r > 130 && g < 85 && b < 85) redCount += 1;
            if (g > 130 && b > 130 && r < 90) cyanCount += 1;
          }
        }
        return { greenCount, redCount, cyanCount };
      };

      return {
        frameW: maxX >= minX ? maxX - minX + 1 : 0,
        frameH: maxY >= minY ? maxY - minY + 1 : 0,
        horizDuct: sampleWorld(800, 5500, 5800, 6900),
        riserDuct: sampleWorld(6800, 5400, 8400, 7000),
        vrfBranch: sampleWorld(9200, 5200, 11400, 7200),
        plumbingRun: sampleWorld(800, 2100, 7000, 4000),
      };
    });

    expect(stats.frameW).toBeGreaterThan(200);
    expect(stats.frameH).toBeGreaterThan(150);
    expect(stats.horizDuct.greenCount).toBeGreaterThan(40);
    expect(stats.riserDuct.greenCount).toBeGreaterThan(30);
    expect(stats.vrfBranch.redCount).toBeGreaterThan(20);
    expect(stats.plumbingRun.cyanCount).toBeGreaterThan(40);

    // Ctrl+F indexes HvacLabel duct callout text cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'SA-800x500');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });

  test('R30: 54-class G1/G2 standard-ODA entities render in WebGL2 with searchable text while G3 FloorDef and unknown no-proxy shells emit zero extents pollution', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    const shell0x13 = buildSelectionMarkerOnlyProxy(1);

    // --- G1 Arch ---
    // 1. RectStair (ComposeStairBase + RectStair r_ver=1, display_flags=0x400 -> "上R30"/"下R30")
    const rectStair = new StandardOdaBitWriter();
    rectStair.writeEntityBase(0, { scale: 100.0 });
    rectStair.writeRc(0); // ComposeStairBase c_ver = 0
    rectStair.writeBl(0x400); // display_flags: show up/down text
    rectStair.writeRc(1); // floor_pos = 1 (standard twin flights)
    for (const d of [0, 300.0, 0, 0, 0, 0, 0, 0, 0, 0]) {
      rectStair.writeBd(d);
    }
    rectStair.writeSbs(0); // extra_flag16
    rectStair.writeBd(0.0); // cut_angle
    rectStair.writeBd(0.0); // rotation
    rectStair.write3Bd(1000.0, 5800.0, 0.0); // pos
    rectStair.writeBd(3.5); // text_h_mm
    rectStair.writeBd(0.0); // cut_off1
    rectStair.writeBd(0.0); // cut_off2
    rectStair.writeBs(1); // handrail_flags
    for (let i = 0; i < 6; i += 1) rectStair.pushHandle(0);
    rectStair.writeString('上R30');
    rectStair.writeString('下R30');
    // RectStair tail (r_ver = 1)
    rectStair.writeRc(1);
    rectStair.writeBd(1200.0); // flight1_w
    rectStair.writeBd(1200.0); // landing_depth
    rectStair.writeBs(8); // steps1
    rectStair.writeBs(8); // steps2
    rectStair.writeBd(2600.0); // total_w
    rectStair.writeRc(0); // mirror_flag
    rectStair.writeRc(0); // layout_mode
    for (let i = 0; i < 6; i += 1) rectStair.writeBd(0.0);

    // 2. DrawingIndex ("J-01" / "R30_IDX") at (5400, 8200)
    const drawIdx = new StandardOdaBitWriter();
    drawIdx.writeSymbBase(100.0);
    drawIdx.writeRc(0); // v = 0
    drawIdx.write3Bd(5400.0, 8200.0, 0.0);
    drawIdx.writeBd(5.0); // radius_mm
    drawIdx.writeBd(0.0); // ring_w_mm
    drawIdx.writeString('J-01');
    drawIdx.writeString('R30_IDX');
    drawIdx.writeRc(0); // style_mode
    drawIdx.writeBit(0); // show_note
    drawIdx.writeString('');
    drawIdx.writeBd(0.0);
    drawIdx.writeBd(0.0);
    drawIdx.pushHandle(0);
    drawIdx.writeRc(0); // index_type

    // 3. NorthThumb ("N") at (7400, 8200)
    const northThumb = new StandardOdaBitWriter();
    northThumb.writeSymbBase(100.0);
    northThumb.writeRc(1); // v = 1
    northThumb.write3Bd(7400.0, 8200.0, 0.0);
    northThumb.writeBd(6.0); // radius_mm
    northThumb.writeBd(Math.PI / 2); // angle
    northThumb.writeBd(8.0); // text_dist_mm
    northThumb.writeBd(Math.PI / 2); // text_angle
    northThumb.writeString('N');

    // 4. CutLine (zigzag break) along Y=6200 from X=4800..8200
    const cutLine = new StandardOdaBitWriter();
    cutLine.writeEntityBase(0, { scale: 100.0 });
    cutLine.writeRc(1); // v = 1
    cutLine.writeCurve2d(
      [
        [4800, 6200, 0],
        [8200, 6200, 0],
      ],
      false,
    );
    cutLine.writeRc(0); // style_flags
    cutLine.writeBit(0); // flip
    cutLine.writeRc(1); // n_seg_types
    cutLine.writeRc(1); // zigzag segment
    cutLine.writeBit(0); // extra_bool
    cutLine.writeSrc(1); // zigzag_count
    cutLine.writeBd(1.0); // zigzag_scale

    // 5. SectionMark ("1-1") along Y=7000 from X=4800..8200
    const secMark = new StandardOdaBitWriter();
    secMark.writeSymbBase(100.0);
    secMark.writeRc(0); // v = 0
    secMark.writeBd(Math.PI / 2); // view_angle
    secMark.writeBit(1); // show_both_ends
    secMark.writeString('1-1');
    secMark.write3Bd(4800.0, 7350.0, 0.0);
    secMark.write3Bd(8200.0, 7350.0, 0.0);
    secMark.writeCurve2d(
      [
        [4800, 7000, 0],
        [8200, 7000, 0],
      ],
      false,
    );

    // --- G1 Dual-Mode MEP (no blocks -> GB/T 50114 / 50106 parametric fallbacks) ---
    // 6. HvacTerminal (diffuser fallback, cyan) at (10400, 8000)
    const hvacTerm = new StandardOdaBitWriter();
    hvacTerm.writePipeNodeBase(0, [10400, 8000, 0], 100.0);
    hvacTerm.writeRc(0); // v = 0
    hvacTerm.writeSbl(0); // term_type = diffuser
    hvacTerm.writeString('SA');
    hvacTerm.writeString('SFK');
    hvacTerm.writeString('600x600');
    hvacTerm.writeBd(1000.0); // width
    hvacTerm.writeBd(1000.0); // height
    hvacTerm.writeBd(300.0); // depth
    hvacTerm.writeBd(0.0);
    hvacTerm.writeBd(0.0); // rot_rad
    hvacTerm.write3Bd(10400.0, 8000.0, 0.0);
    hvacTerm.writeBd(500.0);
    hvacTerm.writeBd(0.0);
    hvacTerm.writeBd(0.0);
    hvacTerm.pushHandle(0); // h_block_2d absent
    hvacTerm.pushHandle(0); // h_block_3d absent
    hvacTerm.writeIdArray();
    hvacTerm.writeIdArray();

    // 7. HvacDuctValve (damper box + label "FD-R30", red) at (13200, 8000)
    const ductValve = new StandardOdaBitWriter();
    ductValve.writePipeNodeBase(0, [13200, 8000, 0], 100.0);
    ductValve.writeRc(2); // v = 2 (includes flip_bit + label_text)
    ductValve.writeBd(900.0); // duct_w
    ductValve.writeBd(700.0); // valve_len
    ductValve.writeBd(500.0); // duct_h
    ductValve.writeString('FD');
    ductValve.writeBd(0.0); // rot_rad
    for (let i = 0; i < 5; i += 1) ductValve.pushHandle(0);
    ductValve.writeBl(0);
    ductValve.writeString('SA');
    ductValve.writeBit(1); // has_actuator
    ductValve.writeBit(0); // flip_bit (v > 0 && v < 4)
    ductValve.writeString('FD-R30'); // label_text (v > 1)
    ductValve.write3Bd(0.0, 650.0, 0.0); // label_off

    // 8. PlumbingValve (bowtie fallback, cyan) at (10400, 6200)
    const wtValve = new StandardOdaBitWriter();
    wtValve.writePipeNodeBase(0, [10400, 6200, 0], 100.0);
    wtValve.writeRc(0); // v = 0
    wtValve.writeString('GV');
    wtValve.writeBd(100.0);
    wtValve.writeBd(900.0); // nominal_len
    wtValve.writeBd(0.0);
    wtValve.writeBd(1.0); // size_factor
    wtValve.writeBit(1); // use_fixed_len
    wtValve.writeBd(0.0); // rot_rad
    wtValve.writeBs(0); // flip_mode
    wtValve.writeBit(0); // has_bypass
    wtValve.writeBd(900.0);
    wtValve.writeBd(500.0);
    wtValve.writeBd(500.0);
    wtValve.writeBd(900.0);
    wtValve.pushHandle(0);
    wtValve.pushHandle(0);

    // 9. HvacAxialFan (casing + impeller + chevron fallback, red) at (13200, 6200)
    const axialFan = new StandardOdaBitWriter();
    axialFan.writePipeNodeBase(0, [13200, 6200, 0], 100.0);
    axialFan.writeRc(0); // v = 0
    axialFan.pushHandle(0); // h_block
    axialFan.writeBit(0); // is_schematic
    axialFan.pushHandle(0); // h_block_3d
    axialFan.writeString('AXF-800');
    axialFan.writeString('SA');
    axialFan.writeString('FAN');
    axialFan.writeBd(900.0); // width
    axialFan.writeBd(1100.0); // length
    axialFan.writeBd(0.0);
    axialFan.write3Bd(1.0, 0.0, 0.0); // flow_dir
    axialFan.writeBit(0);
    axialFan.writeBit(0);
    axialFan.writeSbl(0);
    axialFan.writeBd(0.0);
    axialFan.writeBd(0.0);
    axialFan.writeBit(0);
    axialFan.writeBd(0.0);
    axialFan.writeBd(0.0);
    axialFan.writeSbl(0);
    axialFan.writeSbl(0);
    for (let i = 0; i < 4; i += 1) axialFan.writeBd(0.0);
    axialFan.write3Bd(0.0, 0.0, 0.0);
    axialFan.write3Bd(0.0, 0.0, 0.0);
    axialFan.writeBd(0.0);
    axialFan.writeBd(0.0);
    axialFan.writeBit(0);

    // --- G2 Shared-Kernel Derived ---
    // 10. CircleWall (handle 0x3020, yellow) centered at (3200, 2800), R=1600, clipped at top (3200, 4400) by Opening
    const circleWall = new StandardOdaBitWriter();
    circleWall.writeWallBase(180.0, 180.0, 100.0);
    circleWall.writeRc(0); // v = 0
    circleWall.write3Bd(3200.0, 2800.0, 0.0);
    circleWall.writeBd(1600.0);

    const circleOpening = new StandardOdaBitWriter();
    circleOpening.writeEntityBase(0, { scale: 100.0 });
    circleOpening.writeRc(0); // OpeningBase ver = 0
    circleOpening.writeBl(0);
    circleOpening.writeString('');
    circleOpening.write3Bd(3200.0, 4400.0, 0.0);
    circleOpening.pushHandle(0);
    circleOpening.writeBs(7);
    for (const d of [3.5, 0.0, 2100.0, 0.0, 360.0, 0.0, 0.0, 0.0, 0.0, 0.0]) {
      circleOpening.writeBd(d);
    }
    circleOpening.writeCurve2d([], false);
    for (let i = 0; i < 4; i += 1) circleOpening.pushHandle(0);
    circleOpening.writeBd(0.0);
    circleOpening.writeBd(0.0);
    circleOpening.writeRc(0); // Opening v = 0
    circleOpening.writeBl(0); // sub_type
    circleOpening.pushHandle(0x3020); // host_wall_id = CircleWall
    circleOpening.writeSrc(0);
    circleOpening.write3Bd(3200.0, 4400.0, 0.0); // center at top of circle
    circleOpening.writeBd(900.0); // width
    circleOpening.writeBd(0.0); // tangent angle
    circleOpening.writeRc(0);
    circleOpening.pushHandle(0);
    circleOpening.pushHandle(0);
    circleOpening.writeBd(0.0);
    circleOpening.writeBd(0.0);
    circleOpening.writeBd(0.0);
    circleOpening.writeSrc(0);
    circleOpening.writeBd(0.0);

    // 11. ArcStair (green) centered at (8200, 2000), R_in=900, R_out=2100, sweep=PI
    const arcStair = new StandardOdaBitWriter();
    arcStair.writeEntityBase(0, { scale: 100.0 });
    arcStair.writeRc(0); // StairBase s_ver = 0
    arcStair.writeBs(10); // step_count
    arcStair.writeBd(150.0); // step_height
    arcStair.writeRc(0); // stair_flags
    arcStair.writeBd(0.0);
    arcStair.writeBd(0.0);
    arcStair.writeBl(0); // stair_mode
    arcStair.writeBd(0.0);
    arcStair.writeBd(0.0);
    arcStair.writeBd(0.0);
    arcStair.pushHandle(0);
    arcStair.pushHandle(0);
    arcStair.writeRc(0); // ArcStair a_ver = 0
    arcStair.write3Bd(8200.0, 2000.0, 0.0);
    arcStair.writeBd(900.0);
    arcStair.writeBd(2100.0);
    arcStair.writeBd(0.0);
    arcStair.writeBd(Math.PI);

    // 12. MepPipeFlange (cyan) at (12600, 2800)
    const pipeFlange = new StandardOdaBitWriter();
    pipeFlange.writePipeSysBase(0, [0, 0, 1], 100.0);
    pipeFlange.writeRc(0); // attach_ver
    pipeFlange.writeRc(0); // fl_ver
    pipeFlange.write3Bd(12600.0, 2800.0, 0.0);
    pipeFlange.write3Bd(1.0, 0.0, 0.0);
    pipeFlange.writeBd(1200.0); // flange_w
    pipeFlange.writeBd(800.0); // flange_h
    pipeFlange.writeSrc(0); // shape

    // --- G3 Non-Graphical Shell & Unknown No-Proxy Guard (at ±1e7!) ---
    // 13. FloorDef at [1e7, 1e7, 0] -> MUST emit 0 primitives and 0 extents pollution!
    const farFloorDef = new StandardOdaBitWriter();
    farFloorDef.writeEntityBase(0, { scale: 100.0 });
    farFloorDef.writeRc(0); // v = 0
    farFloorDef.writeString('F1_FAR');
    farFloorDef.writeBd(0.0);
    farFloorDef.write3Bd(1.0e7, 1.0e7, 0.0);
    farFloorDef.writeBd(3600.0);
    farFloorDef.pushHandle(0);
    farFloorDef.writeBd(120.0);
    farFloorDef.writeBl(0);
    farFloorDef.writeBit(1);
    farFloorDef.write3Bd(1.0e7, 1.0e7, 0.0);
    farFloorDef.write3Bd(1.001e7, 1.001e7, 0.0);

    // 14. Unregistered unknown class ("CUSTOM_UNKNOWN_PHASE32_TEST") at [-1e7, -1e7, 0] with 0x13-only shell
    const unknownFar = new StandardOdaBitWriter();
    unknownFar.writeEntityBase(0, { scale: 100.0 });
    unknownFar.write3Bd(-1.0e7, -1.0e7, 0.0);

    const r30Dxf = [
      '0', 'SECTION', '2', 'HEADER',
      '9', '$ACADVER', '1', 'AC1021',
      '9', '$INSUNITS', '70', '4',
      '9', '$UCSICON', '70', '0',
      '0', 'ENDSEC',
      stdClassesSection(
        [
          'RectStair',
          'DrawingIndex',
          'NorthThumb',
          'CutLine',
          'SectionMark',
          'HvacTerminal',
          'HvacDuctValve',
          'PlumbingValve',
          'HvacAxialFan',
          'CircleWall',
          'Opening',
          'ArcStair',
          'MepPipeFlange',
          'FloorDef',
        ],
        ['CUSTOM_UNKNOWN_PHASE32_TEST'],
      ),
      '0', 'SECTION', '2', 'TABLES',
      '0', 'TABLE', '2', 'LAYER', '70', '6',
      '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'FRAME_BLUE', '70', '0', '62', '5', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'ARCH_GREEN', '70', '0', '62', '3', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'MEP_CYAN', '70', '0', '62', '4', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'MEP_RED', '70', '0', '62', '1', '6', 'Continuous', '370', '0',
      '0', 'LAYER', '2', 'WALL_YELLOW', '70', '0', '62', '2', '6', 'Continuous', '370', '0',
      '0', 'ENDTAB',
      '0', 'ENDSEC',
      '0', 'SECTION', '2', 'ENTITIES',
      // Blue reference frame [0..15000, 0..10000]
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '0', '11', '15000', '21', '0',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '15000', '20', '0', '11', '15000', '21', '10000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '15000', '20', '10000', '11', '0', '21', '10000',
      '0', 'LINE', '8', 'FRAME_BLUE', '10', '0', '20', '10000', '11', '0', '21', '0',
      rectStair.toDxfProxy('3001', 'ARCH_GREEN', 500, shell0x13),
      drawIdx.toDxfProxy('3002', '0', 501, shell0x13),
      northThumb.toDxfProxy('3003', '0', 502, shell0x13),
      cutLine.toDxfProxy('3004', 'ARCH_GREEN', 503, shell0x13),
      secMark.toDxfProxy('3005', '0', 504, shell0x13),
      hvacTerm.toDxfProxy('3006', 'MEP_CYAN', 505, shell0x13),
      ductValve.toDxfProxy('3007', 'MEP_RED', 506, shell0x13),
      wtValve.toDxfProxy('3008', 'MEP_CYAN', 507, shell0x13),
      axialFan.toDxfProxy('3009', 'MEP_RED', 508, shell0x13),
      circleWall.toDxfProxy('3020', 'WALL_YELLOW', 509, shell0x13),
      circleOpening.toDxfProxy('3021', '0', 510, shell0x13),
      arcStair.toDxfProxy('3022', 'ARCH_GREEN', 511, shell0x13),
      pipeFlange.toDxfProxy('3023', 'MEP_CYAN', 512, shell0x13),
      farFloorDef.toDxfProxy('3024', '0', 513, shell0x13),
      unknownFar.toDxfProxy('3025', '0', 514, shell0x13),
      '0', 'ENDSEC',
      '0', 'EOF',
      '',
    ].join('\r\n');

    await page.goto('/');
    await uploadBuffer(page, 'r30_standard_oda_full54_g1_g2_g3.dxf', Buffer.from(r30Dxf, 'utf8'));
    await waitForDrawingSettled(page, 'r30_standard_oda_full54_g1_g2_g3.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);

    await page.evaluate(async () => {
      if (document.fonts?.ready) {
        await document.fonts.ready;
      }
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });

    const stats = await page.evaluate(() => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas missing');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D context missing');
      ctx.drawImage(canvas, 0, 0);
      const { width: w, height: h } = scratch;
      const data = ctx.getImageData(0, 0, w, h).data;
      const bg = { r: 17, g: 19, b: 24 };

      let minX = w;
      let maxX = -1;
      let minY = h;
      let maxY = -1;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          const i = (y * w + x) * 4;
          const r = data[i] ?? 0;
          const g = data[i + 1] ?? 0;
          const b = data[i + 2] ?? 0;
          if (b > 75 && b > r + 45 && b > g + 45) {
            if (x < minX) minX = x;
            if (x > maxX) maxX = x;
            if (y < minY) minY = y;
            if (y > maxY) maxY = y;
          }
        }
      }

      const sampleWorld = (wx0: number, wy0: number, wx1: number, wy1: number) => {
        const px0 = Math.max(0, Math.round(minX + (wx0 / 15000) * (maxX - minX)));
        const px1 = Math.min(w - 1, Math.round(minX + (wx1 / 15000) * (maxX - minX)));
        const py0 = Math.max(0, Math.round(minY + (1 - wy1 / 10000) * (maxY - minY)));
        const py1 = Math.min(h - 1, Math.round(minY + (1 - wy0 / 10000) * (maxY - minY)));
        let greenCount = 0;
        let cyanCount = 0;
        let redCount = 0;
        let yellowCount = 0;
        let nonBgCount = 0;
        for (let y = py0; y <= py1; y += 1) {
          for (let x = px0; x <= px1; x += 1) {
            const i = (y * w + x) * 4;
            const r = data[i] ?? 0;
            const g = data[i + 1] ?? 0;
            const b = data[i + 2] ?? 0;
            if (g > 130 && r < 90 && b < 90) greenCount += 1;
            if (g > 130 && b > 130 && r < 90) cyanCount += 1;
            if (r > 130 && g < 85 && b < 85) redCount += 1;
            if (r > 130 && g > 130 && b < 90) yellowCount += 1;
            const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
            if (dist > 30) nonBgCount += 1;
          }
        }
        return { greenCount, cyanCount, redCount, yellowCount, nonBgCount };
      };

      return {
        canvasW: w,
        canvasH: h,
        frameW: maxX >= minX ? maxX - minX + 1 : 0,
        frameH: maxY >= minY ? maxY - minY + 1 : 0,
        rectStairRegion: sampleWorld(800, 5600, 4000, 9600),
        indexNorthRegion: sampleWorld(4600, 6000, 8400, 9200),
        mepCyanRegion: sampleWorld(9500, 5500, 11400, 8900),
        mepRedRegion: sampleWorld(12300, 5500, 14200, 8900),
        circleWallIntactBottom: sampleWorld(2200, 800, 4200, 1600),
        circleWallOpeningGap: sampleWorld(2950, 4150, 3450, 4650),
        arcStairRegion: sampleWorld(5800, 1800, 10600, 4400),
        pipeFlangeRegion: sampleWorld(12000, 1800, 13400, 3800),
      };
    });

    // 1. Tight zoomToExtents proves G3 FloorDef (1e7) and unknown no-proxy (-1e7) add zero extents pollution.
    expect(stats.frameW).toBeGreaterThan(stats.canvasW * 0.35);
    expect(stats.frameH).toBeGreaterThan(stats.canvasH * 0.4);

    // 2. G1 & G2 parametric geometry renders visibly in WebGL2, and CircleWall opening gap stays clipped.
    expect(stats.rectStairRegion.greenCount).toBeGreaterThan(50);
    expect(stats.indexNorthRegion.nonBgCount).toBeGreaterThan(50);
    expect(stats.mepCyanRegion.cyanCount).toBeGreaterThan(30);
    expect(stats.mepRedRegion.redCount).toBeGreaterThan(30);
    expect(stats.circleWallIntactBottom.yellowCount).toBeGreaterThan(20);
    expect(stats.circleWallOpeningGap.yellowCount).toBe(0);
    expect(stats.arcStairRegion.greenCount).toBeGreaterThan(40);
    expect(stats.pipeFlangeRegion.cyanCount).toBeGreaterThan(10);

    // 3. Ctrl+F indexes DrawingIndex, HvacDuctValve, and RectStair text cleanly.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await assertSearchHit(page, 'R30_IDX');
    await assertSearchHit(page, 'FD-R30');
    await assertSearchHit(page, '上R30');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });
});
