/**
 * Deterministic ASCII DXF & minimal PNG fixture generators for real-browser WebGL2 E2E pixel assertions.
 */
import zlib from 'node:zlib';

function dxfSolid(
  layer: string,
  aciColor: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  paperSpace = false,
): string {
  // DXF SOLID vertex order is bowtie: (0,0), (1,0), (0,1), (1,1) -> filled rectangle.
  return [
    '0',
    'SOLID',
    '8',
    layer,
    ...(paperSpace ? ['67', '1'] : []),
    '62',
    String(aciColor),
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

function wrapDxf(layers: Array<{ name: string; aci: number }>, entities: string[]): string {
  const layerEntries = layers
    .map((l) =>
      [
        '0',
        'LAYER',
        '2',
        l.name,
        '70',
        '0',
        '62',
        String(l.aci),
        '6',
        'CONTINUOUS',
      ].join('\r\n'),
    )
    .join('\r\n');

  return [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$INSUNITS',
    '70',
    '4',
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
    layerEntries,
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    ...entities,
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');
}

/**
 * Adversarial adjacent `draw_order` (k vs k+1) fixture:
 * - `LAYER_BLUE` is defined BEFORE `LAYER_RED` in TABLES -> LAYER so `xcad-vectorizer`
 *   assigns `layer_id = 0` to Blue and `layer_id = 1` to Red, sorting Blue FIRST in `TRI0`
 *   and Red SECOND in `TRI0`.
 * - Red is emitted first in ENTITIES (`draw_order = k`) and Blue second (`draw_order = k+1`).
 * - Therefore Blue wins occlusion ONLY via `DEPTH_TEST` + `drawOrderToNdcZ` (never submission order!).
 */
export function buildDrawOrderDxf(): Buffer {
  const content = wrapDxf(
    [
      { name: 'LAYER_BLUE', aci: 5 },
      { name: 'LAYER_RED', aci: 1 },
    ],
    [
      dxfSolid('LAYER_RED', 1, 0, 0, 100, 100), // ACI 1 = Red (draw_order k, layer_id 1 -> drawn 2nd)
      dxfSolid('LAYER_BLUE', 5, 25, 25, 75, 75), // ACI 5 = Blue (draw_order k+1, layer_id 0 -> drawn 1st)
    ],
  );
  return Buffer.from(content, 'utf8');
}

/**
 * ACI 7 auto-inversion fixture + spatially isolated CJK TEXT:
 * - Solid ACI 7 rectangle [10..90, 10..70] in lower half of extents.
 * - CJK TEXT ("建筑平面图") at y=96..114 strictly ABOVE the solid so E2E can verify
 *   both ACI 7 dark/light inversion AND non-empty CJK GlyphAtlas pixels independently.
 */
export function buildAci7AndCjkDxf(): Buffer {
  const textEnt = [
    '0',
    'TEXT',
    '8',
    '0',
    '62',
    '7',
    '10',
    '12',
    '20',
    '96',
    '40',
    '18',
    '1',
    '建筑平面图',
  ].join('\r\n');

  const content = wrapDxf(
    [{ name: '0', aci: 7 }],
    [dxfSolid('0', 7, 10, 10, 90, 70), textEnt],
  );
  return Buffer.from(content, 'utf8');
}

/**
 * Multi-layer fixture for instant Layer UBO visibility toggle:
 * - LAYER_RED: Red solid on left [0..40, 0..100]
 * - LAYER_GREEN: Green solid on right [60..100, 0..100]
 */
export function buildMultiLayerDxf(): Buffer {
  const content = wrapDxf(
    [
      { name: '0', aci: 7 },
      { name: 'LAYER_RED', aci: 1 },
      { name: 'LAYER_GREEN', aci: 3 },
    ],
    [
      dxfSolid('LAYER_RED', 1, 0, 0, 40, 100),
      dxfSolid('LAYER_GREEN', 3, 60, 0, 100, 100),
    ],
  );
  return Buffer.from(content, 'utf8');
}

/**
 * Paper-space rectangular + non-rectangular (VPC0 triangle) viewport Stencil clipping fixture:
 * - Model space: huge bright RED solid [-400..400, -400..400] that completely overflows every viewport.
 * - Paper space (Layout1):
 *   - Viewport 2 (rectangular): center (50, 50), size 100x100 -> clips strictly to [0..100, 0..100].
 *   - Viewport 3 (non-rectangular VPC0 triangle clip via handle C1):
 *     triangle vertices (150, 0), (250, 0), (200, 100).
 *     Points (156, 90) & (244, 90) lie inside [150..250, 0..100] yet OUTSIDE the triangle!
 */
export function buildPaperViewportClipDxf(): Buffer {
  const modelRedFlood = dxfSolid('0', 1, -400, -400, 400, 400, false);

  // Closed LWPOLYLINE in paper space defining the non-rectangular triangle clip boundary (handle C1).
  // Put on CLIP_BOUNDARY layer with color 7 (or faint) — its stroke sits strictly ON the edge,
  // never outside the triangle.
  const clipPoly = [
    '0',
    'LWPOLYLINE',
    '5',
    'C1',
    '8',
    'CLIP_BOUNDARY',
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
  ].join('\r\n');

  // Rectangular Viewport (id=2): [0..100, 0..100]
  const rectViewport = [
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
  ].join('\r\n');

  // Non-rectangular Viewport (id=3) clipped by handle C1: triangle (150,0)-(250,0)-(200,100)
  const polyViewport = [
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
  ].join('\r\n');

  const content = wrapDxf(
    [
      { name: '0', aci: 7 },
      { name: 'CLIP_BOUNDARY', aci: 8 },
    ],
    [modelRedFlood, clipPoly, rectViewport, polyViewport],
  );
  return Buffer.from(content, 'utf8');
}

function crc32(buf: Buffer): number {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c ^= buf[i]!;
    for (let k = 0; k < 8; k += 1) {
      c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

/** Synthesizes a valid RGBA8 PNG buffer at runtime (zero external binary fixture files). */
export function buildSolidPng(
  width: number,
  height: number,
  r: number,
  g: number,
  b: number,
  a = 255,
): Buffer {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const rowLen = 1 + width * 4;
  const raw = Buffer.alloc(rowLen * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * rowLen;
    raw[rowStart] = 0; // filter None
    for (let x = 0; x < width; x += 1) {
      const p = rowStart + 1 + x * 4;
      raw[p] = r;
      raw[p + 1] = g;
      raw[p + 2] = b;
      raw[p + 3] = a;
    }
  }
  const idat = zlib.deflateSync(raw);
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return Buffer.concat([sig, pngChunk('IHDR', ihdr), pngChunk('IDAT', idat), pngChunk('IEND', Buffer.alloc(0))]);
}

/**
 * Synthesizes a compact BLOCK+INSERT DXF that expands to > 300,000 primitives
 * (triggering `XcfMode::ProgressiveLod0(1)` + Hilbert `TILE_0..K-1`) plus a Paper Space
 * viewport with a foreground Pass-2 label occluding Model Space geometry.
 */
export function buildProgressiveTiledDxf(): Buffer {
  // Build 1 BLOCK `DETAIL_CELL` with 5 small green LWPOLYLINEs (each 200 segments = 1000 line prims)
  // confined inside [0..16, 0..16] so diagonal ~22.6 < 0.002 * 14142 (guaranteed routed to Hilbert tiles!).
  const blockEntities: string[] = [];
  for (let p = 0; p < 5; p += 1) {
    const verts: string[] = [];
    const yBase = p * 3.2;
    for (let s = 0; s <= 200; s += 1) {
      const x = (s / 200) * 16;
      const y = yBase + (s % 2 === 0 ? 0 : 2.6);
      verts.push('10', x.toFixed(2), '20', y.toFixed(2));
    }
    blockEntities.push(
      ['0', 'LWPOLYLINE', '8', 'DETAIL', '62', '3', '90', '201', '70', '0', ...verts].join('\r\n'),
    );
  }

  // Backbone LOD0 geometry: large blue frame [0..2200, 0..2200] + Pass-2 translucent green solid [400..1800, 400..1800]
  const modelTranslucentGreen = [
    '0',
    'SOLID',
    '8',
    'DETAIL',
    '62',
    '3',
    '440',
    String(0x02000080),
    '10',
    '400',
    '20',
    '400',
    '11',
    '1800',
    '21',
    '400',
    '12',
    '400',
    '22',
    '1800',
    '13',
    '1800',
    '23',
    '1800',
  ].join('\r\n');

  const modelEntities: string[] = [
    dxfSolid('FRAME', 5, 0, 0, 2200, 2200, false),
    modelTranslucentGreen,
    // Large red solid at upper-right to anchor extents [0..10000, 0..10000]
    dxfSolid('FRAME', 1, 9000, 9000, 10000, 10000, false),
  ];

  // 320 INSERTs across a 20x16 spatial grid -> 320 * 1000 = 320,000 line primitives (> 300k threshold!)
  // Pack extra density in center-right [5200..6600, 4200..5800] so zoomed/full view shows green tile pixels.
  let count = 0;
  for (let gy = 0; gy < 16; gy += 1) {
    for (let gx = 0; gx < 20; gx += 1) {
      const x = 600 + gx * 440;
      const y = 600 + gy * 560;
      modelEntities.push(
        ['0', 'INSERT', '8', 'DETAIL', '2', 'DETAIL_CELL', '10', String(x), '20', String(y)].join(
          '\r\n',
        ),
      );
      count += 1;
    }
  }
  void count;

  // Paper Space (Layout1): Viewport showing model space + Paper-Space Pass-2 text & translucent overlay
  const paperViewport = [
    '0',
    'VIEWPORT',
    '5',
    'B1',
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
    '1100',
    '22',
    '1100',
    '45',
    '2400',
  ].join('\r\n');

  // Paper-space Pass-2 translucent Red solid (`440` explicit alpha=216) drawn ABOVE the viewport
  // (higher draw_order -> must blend ON TOP of model-space Pass-2 translucent Green across viewports!).
  const paperOverlay = [
    '0',
    'SOLID',
    '8',
    'FRAME',
    '67',
    '1',
    '62',
    '1',
    '440',
    String(0x020000d8),
    '10',
    '30',
    '20',
    '30',
    '11',
    '70',
    '21',
    '30',
    '12',
    '30',
    '22',
    '70',
    '13',
    '70',
    '23',
    '70',
  ].join('\r\n');

  const content = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$INSUNITS',
    '70',
    '4',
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
    'LAYER',
    '2',
    'FRAME',
    '70',
    '0',
    '62',
    '5',
    '6',
    'CONTINUOUS',
    '0',
    'LAYER',
    '2',
    'DETAIL',
    '70',
    '0',
    '62',
    '3',
    '6',
    'CONTINUOUS',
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
    'DETAIL_CELL',
    '70',
    '0',
    '10',
    '0',
    '20',
    '0',
    ...blockEntities,
    '0',
    'ENDBLK',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    ...modelEntities,
    paperViewport,
    paperOverlay,
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');

  return Buffer.from(content, 'utf8');
}

/**
 * Display-settings fixture containing:
 * - Thick ACI 1 red horizontal line (`370` = 100 -> 1.00mm) at bottom y=15 (for lineweight scale test)
 * - SHX stroke TEXT (`STYLE` = `SHX_ENG` using `simplex.shx`) at middle y=50 (for `showText` SHX test)
 * - TTF CJK TEXT at top y=88 (for `showText` TTF test)
 */
export function buildDisplaySettingsDxf(): Buffer {
  const thickLine = [
    '0',
    'LINE',
    '8',
    '0',
    '62',
    '1',
    '370',
    '100',
    '10',
    '10',
    '20',
    '15',
    '11',
    '90',
    '21',
    '15',
  ].join('\r\n');

  const shxText = [
    '0',
    'TEXT',
    '8',
    '0',
    '7',
    'SHX_ENG',
    '62',
    '3',
    '10',
    '12',
    '20',
    '50',
    '40',
    '16',
    '1',
    'SHX888',
  ].join('\r\n');

  const ttfText = [
    '0',
    'TEXT',
    '8',
    '0',
    '62',
    '7',
    '10',
    '12',
    '20',
    '88',
    '40',
    '16',
    '1',
    '工程标准字体',
  ].join('\r\n');

  const content = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$INSUNITS',
    '70',
    '4',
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
    'TABLE',
    '2',
    'STYLE',
    '0',
    'STYLE',
    '2',
    'SHX_ENG',
    '70',
    '0',
    '40',
    '0',
    '41',
    '1',
    '3',
    'simplex.shx',
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    thickLine,
    shxText,
    ttfText,
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');
  return Buffer.from(content, 'utf8');
}

/**
 * Minimap quadrant fixture:
 * - Bottom-left [0..100, 0..100]: RED solid
 * - Top-right [300..400, 200..300]: BLUE solid
 */
export function buildMinimapQuadrantsDxf(): Buffer {
  const content = wrapDxf(
    [
      { name: '0', aci: 7 },
      { name: 'QUAD_RED', aci: 1 },
      { name: 'QUAD_BLUE', aci: 5 },
    ],
    [
      dxfSolid('QUAD_RED', 1, 0, 0, 100, 100),
      dxfSolid('QUAD_BLUE', 5, 300, 200, 400, 300),
    ],
  );
  return Buffer.from(content, 'utf8');
}

/**
 * Search fixture with rotated + oblique CJK and Latin text widely spaced across [0..1000, 0..600].
 */
export function buildSearchTextDxf(): Buffer {
  const frameLine = [
    '0',
    'LINE',
    '8',
    '0',
    '62',
    '8',
    '10',
    '0',
    '20',
    '0',
    '11',
    '1000',
    '21',
    '600',
  ].join('\r\n');

  const cjkRotated = [
    '0',
    'TEXT',
    '8',
    '0',
    '62',
    '7',
    '10',
    '680',
    '20',
    '420',
    '40',
    '18',
    '50',
    '25',
    '51',
    '12',
    '1',
    '轴网A-01建筑平面',
  ].join('\r\n');

  const latinText = [
    '0',
    'TEXT',
    '8',
    '0',
    '62',
    '3',
    '10',
    '120',
    '20',
    '100',
    '40',
    '16',
    '1',
    'BEAM-B12-STRUCT',
  ].join('\r\n');

  const content = wrapDxf([{ name: '0', aci: 7 }], [frameLine, cjkRotated, latinText]);
  return Buffer.from(content, 'utf8');
}

/**
 * Companion raster fixture with two `IMAGE` + `IMAGEDEF` entities:
 * - Image 1 (`batch_green.png` at [0..100, 0..100]): polygonal triangle clip boundary
 *   `(0,31) -> (31,31) -> (15.5,0)` in 32x32 pixel coords (bottom-left, bottom-right, top-center).
 * - Image 2 (`stage2_blue.png` at [120..220, 0..100]): unclipped rectangle for Stage-2 hot-bind.
 */
export function buildCompanionRasterClipDxf(): Buffer {
  const img1 = [
    '0',
    'IMAGE',
    '5',
    'E1',
    '8',
    '0',
    '10',
    '0',
    '20',
    '0',
    '30',
    '0',
    '11',
    '3.125',
    '21',
    '0',
    '31',
    '0',
    '12',
    '0',
    '22',
    '3.125',
    '32',
    '0',
    '13',
    '32',
    '23',
    '32',
    '340',
    '701',
    '70',
    '7',
    '280',
    '1',
    '281',
    '50',
    '282',
    '50',
    '283',
    '0',
    '71',
    '2',
    '91',
    '4',
    '14',
    '0',
    '24',
    '31',
    '14',
    '31',
    '24',
    '31',
    '14',
    '15.5',
    '24',
    '0',
    '14',
    '0',
    '24',
    '31',
  ].join('\r\n');

  const img2 = [
    '0',
    'IMAGE',
    '5',
    'E2',
    '8',
    '0',
    '10',
    '120',
    '20',
    '0',
    '30',
    '0',
    '11',
    '3.125',
    '21',
    '0',
    '31',
    '0',
    '12',
    '0',
    '22',
    '3.125',
    '32',
    '0',
    '13',
    '32',
    '23',
    '32',
    '340',
    '702',
    '70',
    '3',
    '280',
    '0',
    '281',
    '50',
    '282',
    '50',
    '283',
    '0',
  ].join('\r\n');

  const content = [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$INSUNITS',
    '70',
    '4',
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
    img1,
    img2,
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'OBJECTS',
    '0',
    'IMAGEDEF',
    '5',
    '701',
    '1',
    'refs\\batch_green.png',
    '0',
    'IMAGEDEF',
    '5',
    '702',
    '1',
    '/assets/stage2_blue.png',
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\r\n');

  return Buffer.from(content, 'utf8');
}
