/**
 * Deterministic CAD per-family horizontal advance metrics mirrored 1:1 from
 * `crates/xcad-vectorizer/src/cjk_metrics_table.rs` and `text_layout.rs::ttf_char_advance_for_family`.
 *
 * Ensures WebGL2 `TXT0` glyph positioning stays locked to `SRH0`/`CHR0` highlights and
 * centered/right-aligned CAD anchors regardless of which OS fonts are installed on Windows,
 * macOS, or Linux.
 */
import { normalizeCanonicalFontFamily } from './glyph-atlas.js';

function decodeBase36Pairs(packed: string): readonly number[] {
  const out = new Array<number>(packed.length >> 1);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = parseInt(packed.slice(i * 2, i * 2 + 2), 36);
  }
  return out;
}

/** Exact per-mille horizontal advances for printable ASCII (`0x20..=0x7E`) in Noto Sans SC 400. */
export const ASCII_ADVANCE_PER_MILLE: readonly number[] = decodeBase36Pairs(
  '647naeehehogh96f8b8bbveh6f906fb0eheheheheheheheheheh6f6fehehehc3olfyhkh7idfmeeidje75dzgve4lejcjugmjugdftfxjaesneefdegg8bb08behfagaewghdogjen7reqfz6t6tdv72opg4gagjgj9fc99ag1cykmc2d0c68b6r8beh',
);

/**
 * Per-family 95-entry printable ASCII (`0x20..=0x7E`) per-mille advance tables packed as 2-char
 * Base-36 pairs (190 chars each), mirrored 1:1 with `crates/xcad-vectorizer/src/cjk_metrics_table.rs`.
 */
const FAMILY_ASCII_TABLES: ReadonlyMap<string, readonly number[]> = new Map<
  string,
  readonly number[]
>([
  [
    'Microsoft YaHei',
    decodeBase36Pairs(
      '888pc4hqgaoqo6749a9acnkm6pc16pbvgagagagagagagagagaga6p6pkmkmkmdfsnjkhfill6faerkolh86b0hne9r5mlmnh0mni5g1fxkrissahxgsh89abk9akmcg87fdhrdxhsfr9nhsh47e7ff47eq1h4hohrhsamcvadh4ellye3epdo9a7h9akm',
    ),
  ],
  [
    'Microsoft YaHei Light',
    decodeBase36Pairs(
      '888ja2i4fgnjkw6f8h8hc6ji6oby6ob0fgapfgfgfxfgfgezfgfg6o6ojijijicwscivgbink8f0dyk1kb6u9qftdrozlamugbmmgoexfcjgi4qvgwg7h38hb08hjicg7geugtdbgtf58agtg26666db66oog2gugtgt9wbn8xg2dlkbcndldx8h6s8hji',
    ),
  ],
  [
    'DengXian',
    decodeBase36Pairs(
      '7m7wa3glendwkt668484bfij63dw63aienenenenenenenenenen6363ijijijc7qdhofjh8j4dzd9itj96v9gfdcwo1k9l1fcl1g1eaeeijh0pfg0f6fu84ad84ijbj76dxfyclfyea86fyfa6868d268ndfafxfyfy9fba8ufbcyjgc8d0cq846g84ij',
    ),
  ],
  [
    'DengXian Light',
    decodeBase36Pairs(
      '7m7w9bgsebdwjd5y7u7ubai266dw66a6ebebebebebebebebebeb6666i2i2i2byq8hhf4h9iqdwcxikit6a90encqn5jpl5f4kyffdte7i0gsovfnf0fu7ua67ui2bj6wdqfkccfke17ofkev5p5pcc5pmuevflfkfk96as89evclitbpclcw7u6a7ui2',
    ),
  ],
  [
    'Arial Narrow',
    decodeBase36Pairs(
      '6c6c83cocok9f74d7l7l8vdb6c7l6c6ccocococococococococo6c6cdbdbdbcon4f7f7ggggf7dxhqgg6cbef7coizgghqf7hqggf7dxggf7lif7f7dx6c6c6capco7lcocobecoco6ccoco5252be52izcocococo7lbe6ccobeggbebebe7m5x7mdb',
    ),
  ],
]);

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
 *
 * Hosted `/xcf` scenes leave `HEAD.encoderVersion === 0` (auto-upgraded by `xcad-server` to v13+);
 * pre-v13 standalone `.xcf` archives (`1..=12`) retain legacy Noto Sans SC ASCII advances so baked
 * anchors and `SRH0`/`CHR0` highlights stay aligned.
 */
export function computeCadCharAdvanceNorm(
  fontFamily: string | undefined,
  ch: string,
  encoderVersion = 13,
): number {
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
    if (encoderVersion === 0 || encoderVersion >= 13) {
      const familyTable = FAMILY_ASCII_TABLES.get(canon);
      if (familyTable) {
        return familyTable[cp - 0x20]! / 1000;
      }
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
