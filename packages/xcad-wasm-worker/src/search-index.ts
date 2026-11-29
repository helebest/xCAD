import {
  XCF_CHR0_RECORD_BYTES,
  XCF_SRH0_RECORD_BYTES,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfCharBox,
  type XcfIndexedPayload,
} from './xcf-types.js';

const utf8Decoder = new TextDecoder('utf-8', { fatal: true });

/**
 * Explicit 1:1 Unicode `CaseFolding.txt` (C/S) scalar mappings that JS `String.prototype.toLowerCase()`
 * does not fold identically (including engineering/CAD units `µ`, `Ω`, `K`, `Å`, `ẞ`, and Greek alternates).
 */
const SIMPLE_CASE_FOLD_OVERRIDES: Readonly<Record<string, string>> = {
  '\u00b5': '\u03bc', // MICRO SIGN -> GREEK SMALL LETTER MU
  '\u017f': 's', // LATIN SMALL LETTER LONG S -> s
  '\u03c2': '\u03c3', // GREEK SMALL LETTER FINAL SIGMA -> sigma
  '\u03d0': '\u03b2', // GREEK BETA SYMBOL -> beta
  '\u03d1': '\u03b8', // GREEK THETA SYMBOL -> theta
  '\u03d5': '\u03c6', // GREEK PHI SYMBOL -> phi
  '\u03d6': '\u03c0', // GREEK PI SYMBOL -> pi
  '\u03f0': '\u03ba', // GREEK KAPPA SYMBOL -> kappa
  '\u03f1': '\u03c1', // GREEK RHO SYMBOL -> rho
  '\u03f5': '\u03b5', // GREEK LUNATE EPSILON SYMBOL -> epsilon
  '\u1e9b': '\u1e61', // LATIN SMALL LETTER LONG S WITH DOT ABOVE -> s with dot above
  '\u1e9e': '\u00df', // LATIN CAPITAL LETTER SHARP S -> sharp s
  '\u1fbe': '\u03b9', // GREEK PROSGEGRAMMENI -> iota
  '\u2126': '\u03c9', // OHM SIGN -> omega
  '\u212a': 'k', // KELVIN SIGN -> k
  '\u212b': '\u00e5', // ANGSTROM SIGN -> latin small a with ring above
};

/**
 * Performs 1:1 Unicode simple case folding for a single Unicode scalar codepoint string.
 * Guarantees that every input Unicode scalar maps to strictly 1 output Unicode scalar
 * (characters whose `.toLowerCase()` expands to `>1` codepoints, such as `U+0130 'İ'`,
 * remain single-scalar so `CHR0` per-scalar indexing never drifts).
 */
export function simpleCaseFoldScalar(ch: string): string {
  const override = SIMPLE_CASE_FOLD_OVERRIDES[ch];
  if (override !== undefined) return override;
  const lower = ch.toLowerCase();
  const cp = lower.codePointAt(0);
  if (cp === undefined) return ch;
  const firstUnitLen = cp > 0xffff ? 2 : 1;
  if (lower.length === firstUnitLen) {
    return lower;
  }
  return ch;
}

/**
 * Applies 1:1 Unicode simple case folding across all Unicode scalar codepoints in `input`.
 * Invariant: `Array.from(simpleCaseFoldString(s)).length === Array.from(s).length`.
 */
export function simpleCaseFoldString(input: string): string {
  // Fast ASCII-only check: ASCII chars always fold 1:1 in 1 UTF-16 code unit.
  let allAscii = true;
  for (let i = 0; i < input.length; i += 1) {
    if (input.charCodeAt(i) > 0x7f) {
      allAscii = false;
      break;
    }
  }
  if (allAscii) {
    return input.toLowerCase();
  }

  const scalars = Array.from(input);
  let out = '';
  for (let i = 0; i < scalars.length; i += 1) {
    out += simpleCaseFoldScalar(scalars[i]!);
  }
  return out;
}

interface CompiledSearchRun {
  text: string;
  folded: string;
  bboxRte: [number, number, number, number];
  chrStart: number;
  chrCount: number;
  entityRef: number;
  layerId: number;
  viewportId: number;
  /** True when `text` and `folded` are pure BMP (`utf16Index === scalarIndex`). */
  isPureBmp: boolean;
  /** Present only for runs with supplementary-plane (`> U+FFFF`) scalars: maps UTF-16 offset -> scalar index. */
  textUtf16ToScalar: Uint32Array | null;
  foldedUtf16ToScalar: Uint32Array | null;
}

function buildUtf16ToScalarMap(str: string): Uint32Array {
  const map = new Uint32Array(str.length + 1);
  let scalarIdx = 0;
  let u16 = 0;
  while (u16 < str.length) {
    const cp = str.codePointAt(u16)!;
    const step = cp > 0xffff ? 2 : 1;
    map[u16] = scalarIdx;
    if (step === 2) {
      map[u16 + 1] = scalarIdx;
    }
    u16 += step;
    scalarIdx += 1;
  }
  map[str.length] = scalarIdx;
  return map;
}

/**
 * Compiled in-memory `search.xcf` (`SRH0 + CHR0`) index supporting sub-16ms P95 queries
 * at 1,000,000-character scale with strict 1:1 Unicode scalar `CHR0` alignment.
 */
export class CompiledSearchIndex {
  private readonly runs: CompiledSearchRun[];
  private readonly chrBytes: Uint8Array;
  private readonly chrView: DataView;
  private readonly totalChars: number;
  private readonly charBoxCount: number;

  // Flat NUL-delimited corpora enable native SIMD `String.prototype.indexOf` across 1M+ chars.
  private readonly foldedCorpus: string;
  private readonly exactCorpus: string;
  private readonly foldedRunOffsets: Uint32Array;
  private readonly exactRunOffsets: Uint32Array;
  private readonly hasEmbeddedNul: boolean;

  constructor(indexed: XcfIndexedPayload) {
    const buf = indexed.buffer;
    const view = new DataView(buf);
    const fullBytes = new Uint8Array(buf);
    const strSlice = indexed.chunkMap.STR0;
    const strPool = strSlice
      ? fullBytes.subarray(strSlice.byteOffset, strSlice.byteOffset + strSlice.byteLength)
      : new Uint8Array(0);

    // Coalesce CHR0 into one contiguous byte view for O(1) indexed access.
    const chrSlices = indexed.chunksByTag.CHR0 ?? (indexed.chunkMap.CHR0 ? [indexed.chunkMap.CHR0] : []);
    let totalChrBytes = 0;
    for (const s of chrSlices) totalChrBytes += s.byteLength;
    if (chrSlices.length === 1) {
      const s = chrSlices[0]!;
      this.chrBytes = fullBytes.subarray(s.byteOffset, s.byteOffset + s.byteLength);
      this.chrView = new DataView(buf, s.byteOffset, s.byteLength);
    } else if (totalChrBytes > 0) {
      const merged = new Uint8Array(totalChrBytes);
      let off = 0;
      for (const s of chrSlices) {
        merged.set(fullBytes.subarray(s.byteOffset, s.byteOffset + s.byteLength), off);
        off += s.byteLength;
      }
      this.chrBytes = merged;
      this.chrView = new DataView(merged.buffer, merged.byteOffset, merged.byteLength);
    } else {
      this.chrBytes = new Uint8Array(0);
      this.chrView = new DataView(this.chrBytes.buffer);
    }
    this.charBoxCount = Math.floor(this.chrBytes.byteLength / XCF_CHR0_RECORD_BYTES);

    const srhSlices = indexed.chunksByTag.SRH0 ?? (indexed.chunkMap.SRH0 ? [indexed.chunkMap.SRH0] : []);
    let estimatedRuns = 0;
    for (const s of srhSlices) estimatedRuns += Math.floor(s.byteLength / XCF_SRH0_RECORD_BYTES);

    const runs: CompiledSearchRun[] = new Array(estimatedRuns);
    const foldedParts: string[] = new Array(estimatedRuns);
    const exactParts: string[] = new Array(estimatedRuns);
    const foldedRunOffsets = new Uint32Array(estimatedRuns + 1);
    const exactRunOffsets = new Uint32Array(estimatedRuns + 1);

    let runIdx = 0;
    let totalChars = 0;
    let foldedOffset = 0;
    let exactOffset = 0;
    let hasEmbeddedNul = false;

    for (const s of srhSlices) {
      const count = Math.floor(s.byteLength / XCF_SRH0_RECORD_BYTES);
      for (let i = 0; i < count; i += 1) {
        const o = s.byteOffset + i * XCF_SRH0_RECORD_BYTES;
        const bboxRte: [number, number, number, number] = [
          view.getFloat32(o, true),
          view.getFloat32(o + 4, true),
          view.getFloat32(o + 8, true),
          view.getFloat32(o + 12, true),
        ];
        const textOff = view.getUint32(o + 16, true);
        const textLen = view.getUint32(o + 20, true);
        const chrStart = view.getUint32(o + 24, true);
        const chrCount = view.getUint32(o + 28, true);
        const entityRef = view.getUint32(o + 32, true);
        const layerId = view.getUint16(o + 36, true);
        const viewportId = view.getUint8(o + 38);

        if (textOff + textLen > strPool.byteLength) {
          throw new Error(`SRH0 text slice out of bounds (${textOff}..${textOff + textLen})`);
        }
        const text = utf8Decoder.decode(strPool.subarray(textOff, textOff + textLen));
        const folded = simpleCaseFoldString(text);
        if (!hasEmbeddedNul && text.includes('\u0000')) {
          hasEmbeddedNul = true;
        }

        const isPureBmp = text.length === chrCount && folded.length === chrCount;
        const textUtf16ToScalar = isPureBmp ? null : buildUtf16ToScalarMap(text);
        const foldedUtf16ToScalar = isPureBmp ? null : buildUtf16ToScalarMap(folded);

        runs[runIdx] = {
          text,
          folded,
          bboxRte,
          chrStart,
          chrCount,
          entityRef,
          layerId,
          viewportId,
          isPureBmp,
          textUtf16ToScalar,
          foldedUtf16ToScalar,
        };
        foldedParts[runIdx] = folded;
        exactParts[runIdx] = text;
        foldedRunOffsets[runIdx] = foldedOffset;
        exactRunOffsets[runIdx] = exactOffset;
        foldedOffset += folded.length + 1; // +1 for '\u0000' separator
        exactOffset += text.length + 1;
        totalChars += chrCount;
        runIdx += 1;
      }
    }

    foldedRunOffsets[runIdx] = foldedOffset;
    exactRunOffsets[runIdx] = exactOffset;

    this.runs = runs;
    this.totalChars = totalChars;
    this.foldedCorpus = foldedParts.join('\u0000');
    this.exactCorpus = exactParts.join('\u0000');
    this.foldedRunOffsets = foldedRunOffsets;
    this.exactRunOffsets = exactRunOffsets;
    this.hasEmbeddedNul = hasEmbeddedNul;
  }

  getSummary(): SearchIndexSummary {
    return {
      runCount: this.runs.length,
      charBoxCount: this.charBoxCount,
      totalChars: this.totalChars,
    };
  }

  private extractCharBoxes(chrStart: number, matchStartChar: number, matchCharCount: number): XcfCharBox[] {
    const boxes: XcfCharBox[] = new Array(matchCharCount);
    const dv = this.chrView;
    const baseIdx = chrStart + matchStartChar;
    for (let k = 0; k < matchCharCount; k += 1) {
      const idx = baseIdx + k;
      if (idx < 0 || idx >= this.charBoxCount) {
        boxes[k] = { originRte: [0, 0], advU: [0, 0], heightV: [0, 0] };
        continue;
      }
      const o = idx * XCF_CHR0_RECORD_BYTES;
      boxes[k] = {
        originRte: [dv.getFloat32(o, true), dv.getFloat32(o + 4, true)],
        advU: [dv.getFloat32(o + 8, true), dv.getFloat32(o + 12, true)],
        heightV: [dv.getFloat32(o + 16, true), dv.getFloat32(o + 20, true)],
      };
    }
    return boxes;
  }

  private findRunIndex(offsets: Uint32Array, pos: number): number {
    let lo = 0;
    let hi = this.runs.length - 1;
    while (lo <= hi) {
      const mid = (lo + hi) >>> 1;
      const start = offsets[mid]!;
      const next = offsets[mid + 1]!;
      if (pos < start) {
        hi = mid - 1;
      } else if (pos >= next) {
        lo = mid + 1;
      } else {
        return mid;
      }
    }
    return -1;
  }

  search(query: string, options: TextSearchOptions = {}): TextSearchMatch[] {
    if (query.length === 0 || this.runs.length === 0) return [];
    const caseSensitive = options.caseSensitive ?? false;
    const maxResults = Math.max(1, options.maxResults ?? 500);
    const needle = caseSensitive ? query : simpleCaseFoldString(query);
    if (needle.length === 0) return [];

    // Compute exact scalar count of query once.
    const needleScalarLen = Array.from(needle).length;

    // Fallback to per-run scan only if NUL character appears in corpus or query.
    if (this.hasEmbeddedNul || needle.includes('\u0000')) {
      return this.searchPerRun(needle, needleScalarLen, caseSensitive, maxResults);
    }

    const corpus = caseSensitive ? this.exactCorpus : this.foldedCorpus;
    const offsets = caseSensitive ? this.exactRunOffsets : this.foldedRunOffsets;
    const results: TextSearchMatch[] = [];
    let searchPos = 0;

    while (results.length < maxResults) {
      const hitIdx = corpus.indexOf(needle, searchPos);
      if (hitIdx < 0) break;

      const runIdx = this.findRunIndex(offsets, hitIdx);
      if (runIdx < 0) {
        searchPos = hitIdx + 1;
        continue;
      }

      const run = this.runs[runIdx]!;
      const runStart = offsets[runIdx]!;
      const runStr = caseSensitive ? run.text : run.folded;
      const localU16Start = hitIdx - runStart;
      const localU16End = localU16Start + needle.length;

      if (localU16End <= runStr.length) {
        let matchStartChar: number;
        let matchCharCount: number;
        if (run.isPureBmp) {
          matchStartChar = localU16Start;
          matchCharCount = needleScalarLen;
        } else {
          const map = caseSensitive ? run.textUtf16ToScalar! : run.foldedUtf16ToScalar!;
          // Guard against landing on a low surrogate half inside a supplementary character.
          if (localU16Start > 0 && map[localU16Start] === map[localU16Start - 1]) {
            searchPos = hitIdx + 1;
            continue;
          }
          matchStartChar = map[localU16Start]!;
          matchCharCount = map[localU16End]! - matchStartChar;
        }

        results.push({
          runIndex: runIdx,
          text: run.text,
          matchStartChar,
          matchCharCount,
          viewportId: run.viewportId,
          layerId: run.layerId,
          entityRef: run.entityRef,
          runBboxRte: run.bboxRte,
          charBoxes: this.extractCharBoxes(run.chrStart, matchStartChar, matchCharCount),
        });
      }

      // Advance by exactly 1 Unicode scalar so overlapping occurrences (e.g. "AA" in "AAAA") are never skipped.
      const hitCp = corpus.codePointAt(hitIdx);
      searchPos = hitIdx + (hitCp !== undefined && hitCp > 0xffff ? 2 : 1);
    }

    return results;
  }

  private searchPerRun(
    needle: string,
    needleScalarLen: number,
    caseSensitive: boolean,
    maxResults: number,
  ): TextSearchMatch[] {
    const results: TextSearchMatch[] = [];
    for (let runIdx = 0; runIdx < this.runs.length && results.length < maxResults; runIdx += 1) {
      const run = this.runs[runIdx]!;
      const haystack = caseSensitive ? run.text : run.folded;
      let pos = 0;
      while (results.length < maxResults) {
        const hit = haystack.indexOf(needle, pos);
        if (hit < 0) break;
        const end = hit + needle.length;
        let matchStartChar: number;
        let matchCharCount: number;
        if (run.isPureBmp) {
          matchStartChar = hit;
          matchCharCount = needleScalarLen;
        } else {
          const map = caseSensitive ? run.textUtf16ToScalar! : run.foldedUtf16ToScalar!;
          if (hit > 0 && map[hit] === map[hit - 1]) {
            pos = hit + 1;
            continue;
          }
          matchStartChar = map[hit]!;
          matchCharCount = map[end]! - matchStartChar;
        }
        results.push({
          runIndex: runIdx,
          text: run.text,
          matchStartChar,
          matchCharCount,
          viewportId: run.viewportId,
          layerId: run.layerId,
          entityRef: run.entityRef,
          runBboxRte: run.bboxRte,
          charBoxes: this.extractCharBoxes(run.chrStart, matchStartChar, matchCharCount),
        });
        // Advance by exactly 1 Unicode scalar so overlapping occurrences are never skipped.
        const hitCp = haystack.codePointAt(hit);
        pos = hit + (hitCp !== undefined && hitCp > 0xffff ? 2 : 1);
      }
    }
    return results;
  }
}
