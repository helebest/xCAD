/**
 * Deterministic ASCII DXF fixture generators for real-browser WebGL2 E2E pixel assertions.
 */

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
