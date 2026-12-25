/**
 * Deterministic CAD per-family horizontal advance metrics mirrored 1:1 from
 * `crates/xcad-vectorizer/src/cjk_metrics_table.rs` and `text_layout.rs::ttf_char_advance_for_family`.
 *
 * Ensures WebGL2 `TXT0` glyph positioning stays locked to `SRH0`/`CHR0` highlights and
 * centered/right-aligned CAD anchors regardless of which OS fonts are installed on Windows,
 * macOS, or Linux.
 */
import { normalizeCanonicalFontFamily } from './glyph-atlas.js';

/** Exact per-mille horizontal advances for printable ASCII (`0x20..=0x7E`) in Noto Sans SC 400. */
export const ASCII_ADVANCE_PER_MILLE: readonly number[] = [
  220, 275, 374, 521, 521, 880, 621, 231, 299, 299, 427, 521, 231, 324, 231, 396, 521, 521, 521,
  521, 521, 521, 521, 521, 521, 521, 231, 231, 521, 521, 521, 435, 885, 574, 632, 619, 661, 562,
  518, 661, 698, 257, 503, 607, 508, 770, 696, 714, 598, 714, 589, 569, 573, 694, 532, 842, 519,
  482, 592, 299, 396, 299, 521, 550, 586, 536, 593, 492, 595, 527, 279, 530, 575, 245, 245, 499,
  254, 889, 580, 586, 595, 595, 339, 441, 334, 577, 466, 742, 434, 468, 438, 299, 243, 299, 521,
];

/** Sorted `[startCp, endCp, advancePerMille]` runs mirroring `NON_FULLWIDTH_RUNS` (delta base-36 packed). */
export const NON_FULLWIDTH_RUNS: ReadonlyArray<readonly [number, number, number]> = (() => {
  const packed =
    '4g,64;,7n;:3,eh;,6r;;,ga;,mn;,a8;,bx;,eh;,90;,c1;,ga;,9c;;:1,b1;,ga;,gg;:1;,ga;,b1;,az;,bx;,n8;,nu;,nt;,c3;:5,fy;,ol;,h7;:3,fm;:3,75;,iz;,jc;:4,ju;;,ju;:3,ja;,de;,h2;,ga;:5,ew;,nz;,do;:3,en;:3,6t;,ga;,g4;:4,ga;;,ga;:3,g1;,d0;,gj;,d0;ia,fy;,hk;,ep;,gr;,fm;,gg;,je;,ju;,75;,gv;,es;,le;,jc;,fe;,ju;,ja;,gm;2,g6;,fx;,de;,l1;,ef;,k4;,jz;8,gb;,gg;,dm;,fv;,d6;,bz;,g1;,fb;,73;,dv;,ds;,gg;,db;,ca;,fx;,gr;,gc;,cv;,g1;,db;,f2;,jg;,dm;,jl;,kc;1k,fm;f,fy;,h9;,hk;,ep;,ir;,fm;,n4;,gq;:1,jl;,gr;,im;,le;,je;,ju;,ja;,gm;,h7;,fx;,es;,ln;,ef;,j0;,hj;,pd;,pi;,ls;,n4;,h9;,h7;,qr;,gz;,ew;,g8;,f2;,c2;,f1;,en;,ix;,dh;:1,gu;,e4;,f8;,iq;,gq;,ga;,gf;,gj;,do;,db;,d0;,le;,c2;,g0;,es;,lo;,lh;,hk;,j3;,ee;,do;,lp;,f0;2,en;5gx,dw;;d;,90;:1,eo;,oh;:1;2:1;,6f;2:1;,ae;2:2;3:2;9;2,6f;,ae;2;4:1,7s;;,f9;6;5,nk;:1,j3;8;bz;2:1;2:6;4;2;,eh;;2;5;3:3;3;2:9;6:3;6;6;2;3;4;k:2;2:3;3:1;3:1;3:1;3:1;b:5;3:1;a:4;7;5;q;r:1;k;a9:4f;4h:b;6:2;3:1;5:1;3:1;5:1;2:3;2:5;f:4;9;16ya:1q,dw;2:t,pk;4:5,pk;3:5,pk;3:5,pk;3:2,pk;c:6,dw';
  let cur = 0;
  return packed.split(';').map((tok) => {
    const [range, av] = tok.split(',');
    const [ds, sp] = range!.split(':');
    const s = cur + (ds ? parseInt(ds, 36) : 1);
    const e = s + (sp ? parseInt(sp, 36) : 0);
    cur = e;
    return [s, e, av ? parseInt(av, 36) : 1000] as const;
  });
})();

const FIXED_HALFWIDTH_CJK_FAMILIES = new Set<string>([
  'SimSun',
  'NSimSun',
  'SimHei',
  'FangSong',
  'KaiTi',
]);

/** Mirrors `xcad_dwg_sandbox::text_codes::is_cjk_char`. */
export function isCadCjkChar(ch: string): boolean {
  const cp = ch.codePointAt(0);
  if (cp === undefined) return false;
  return (
    cp === 0x2103 ||
    cp === 0x25cb ||
    (cp >= 0x2e80 && cp <= 0x2eff) ||
    (cp >= 0x3000 && cp <= 0x303f) ||
    (cp >= 0x3040 && cp <= 0x30ff) ||
    (cp >= 0x31c0 && cp <= 0x31ef) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe30 && cp <= 0xfe4f) ||
    (cp >= 0xff00 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6) ||
    (cp >= 0x20000 && cp <= 0x2a6df)
  );
}

/** Returns true for GB18030 fixed-halfwidth CJK TrueType families (`SimSun`, `SimHei`, `FangSong`, `KaiTi`). */
export function isFixedHalfwidthCjkFamily(fontFamily?: string): boolean {
  const canon = normalizeCanonicalFontFamily(fontFamily);
  return FIXED_HALFWIDTH_CJK_FAMILIES.has(canon);
}

/** Mirrors `xcad_vectorizer::cjk_metrics_table::lookup_cjk_advance_norm`. */
export function lookupCjkAdvanceNorm(ch: string): number | null {
  const cp = ch.codePointAt(0);
  if (cp === undefined) return null;
  if (cp >= 0x20 && cp <= 0x7e) {
    return (ASCII_ADVANCE_PER_MILLE[cp - 0x20] ?? 620) / 1000;
  }
  if (cp <= 0xffff) {
    let lo = 0;
    let hi = NON_FULLWIDTH_RUNS.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (NON_FULLWIDTH_RUNS[mid]![1] < cp) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    const run = NON_FULLWIDTH_RUNS[lo];
    if (run && cp >= run[0] && cp <= run[1]) {
      return run[2] / 1000;
    }
  }
  return null;
}

/**
 * Computes the deterministic horizontal advance (`advance / em`) for `ch` under `fontFamily`,
 * mirroring `xcad_vectorizer::text_layout::TextFontResources::ttf_char_advance_for_family` 1:1.
 */
export function computeCadCharAdvanceNorm(fontFamily: string | undefined, ch: string): number {
  const cp = ch.codePointAt(0);
  if (cp === undefined) return 0;
  // Honour Halfwidth Katakana / Halfwidth Forms (`U+FF61..=U+FFDC`, `U+FFE8..=U+FFEE`)
  // from the metrics table BEFORE fullwidth CJK / fixed-halfwidth-family fallbacks.
  if ((cp >= 0xff61 && cp <= 0xffdc) || (cp >= 0xffe8 && cp <= 0xffee)) {
    const noto = lookupCjkAdvanceNorm(ch);
    return noto !== null ? noto : 0.62;
  }
  if (isCadCjkChar(ch)) {
    return 1.0;
  }
  const canon = normalizeCanonicalFontFamily(fontFamily);
  if (cp >= 0x20 && cp <= 0x7e) {
    if (FIXED_HALFWIDTH_CJK_FAMILIES.has(canon)) {
      return 0.5;
    }
    if (canon === 'Courier New') {
      return 0.6;
    }
  } else if (cp > 0x7e && FIXED_HALFWIDTH_CJK_FAMILIES.has(canon)) {
    return 1.0;
  }
  const noto = lookupCjkAdvanceNorm(ch);
  if (noto !== null) {
    return noto;
  }
  return 0.62;
}
