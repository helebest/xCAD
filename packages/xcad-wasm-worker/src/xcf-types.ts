export const XCF_HEADER_BYTES = 32;
export const XCF_CHUNK_HEADER_BYTES = 8;
export const XCF_HEAD_RECORD_BYTES = 64;
export const XCF_LAY0_RECORD_BYTES = 48;
export const XCF_LYR0_RECORD_BYTES = 24;
export const XCF_VPT0_RECORD_BYTES = 112;
export const XCF_VPC0_RECORD_BYTES = 8;
export const XCF_LIN0_RECORD_BYTES = 32;
export const XCF_TRI0_RECORD_BYTES = 40;
export const XCF_TXT0_RECORD_BYTES = 56;
export const XCF_ENT0_RECORD_BYTES = 32;

export const XCF_MAX_DRAW_ORDER = (1 << 22) - 1;
export const XCF_DRAW_ORDER_MASK = XCF_MAX_DRAW_ORDER;
export const XCF_ORDER_FLAGS_SHIFT = 24;

export const LAYER_FLAG_VISIBLE = 1 << 0;
export const LAYER_FLAG_FROZEN = 1 << 1;
export const LAYER_FLAG_LOCKED = 1 << 2;
export const LAYER_FLAG_PLOTTABLE = 1 << 3;
export const LAYER_FLAG_ACI7 = 1 << 4;

export const LINE_FLAG_ACI7 = 1 << 0;
export const LINE_FLAG_GLYPH_STROKE = 1 << 1;
export const LINE_FLAG_WIPEOUT_FRAME = 1 << 2;
export const LINE_FLAG_DOT_POINT = 1 << 3;

export const TRI_FLAG_ACI7 = 1 << 0;
export const TRI_FLAG_WIPEOUT_MASK = 1 << 1;
export const TRI_FLAG_TRANSLUCENT = 1 << 2;

export type XcfKnownTag =
  | 'HEAD'
  | 'STR0'
  | 'LAY0'
  | 'LYR0'
  | 'VPT0'
  | 'VPC0'
  | 'LIN0'
  | 'TRI0'
  | 'TXT0'
  | 'ENT0';

export interface XcfChunkSlice {
  tag: string;
  /** Byte offset of the unpadded chunk payload from the beginning of the `Raw(0)` frame. */
  byteOffset: number;
  /** Unpadded payload byte length. */
  byteLength: number;
}

export interface XcfIndexRange {
  key: number;
  start: number;
  count: number;
}

export interface XcfSceneHeadMeta {
  wcsExtents: [number, number, number, number];
  originF64: [number, number];
  ltscale: number;
  insUnits: number;
  measurement: number;
  layoutKind: number;
  psltscale: number;
  bgHint: number;
}

export interface XcfLayoutMeta {
  extentsF64: [number, number, number, number];
  name: string;
  primCount: number;
  layoutId: number;
  isPaper: boolean;
  flags: number;
}

export interface XcfLayerMeta {
  layerId: number;
  name: string;
  primCount: number;
  rgba: [number, number, number, number];
  flags: number;
  visible: boolean;
  frozen: boolean;
  locked: boolean;
  plottable: boolean;
  isAci7: boolean;
  defaultLwt01mm: number;
  aciIndex: number;
}

export interface XcfViewportMeta {
  viewportId: number;
  modelTargetF64: [number, number, number];
  viewDirF64: [number, number, number];
  viewCenterDcs: [number, number];
  viewTwistRad: number;
  scaleF64: number;
  paperCenterRte: [number, number];
  paperSize: [number, number];
  clipVertStart: number;
  clipVertCount: number;
  flags: number;
}

export interface XcfRangeTables {
  lineLayerRanges: XcfIndexRange[];
  lineViewportRanges: XcfIndexRange[];
  triLayerRanges: XcfIndexRange[];
  triViewportRanges: XcfIndexRange[];
  textLayerRanges: XcfIndexRange[];
  textViewportRanges: XcfIndexRange[];
}

export interface XcfIndexedPayload {
  /** Standalone JS-owned `ArrayBuffer` containing a canonical `Raw(0)` XCF v1 frame. */
  buffer: ArrayBuffer;
  /** True when the input was `Deflate(1)` and expanded into a compact `Raw(0)` JS `ArrayBuffer`. */
  wasDecompressed: boolean;
  /** Chunk directory keyed by tag (`HEAD`/`STR0`/`LAY0`/`LYR0`/`VPT0`/`VPC0`/`LIN0`/`TRI0`/`TXT0`/`ENT0`). */
  chunks: XcfChunkSlice[];
  /** Quick lookup map from known tag to first chunk slice (for singletons like `HEAD`/`STR0`). */
  chunkMap: Partial<Record<XcfKnownTag, XcfChunkSlice>>;
  /** All occurrences of each known tag in stream order (supports repeated non-singleton chunks). */
  chunksByTag: Partial<Record<XcfKnownTag, XcfChunkSlice[]>>;
  /** Parsed `HEAD` metadata. */
  head: XcfSceneHeadMeta;
  /** Parsed `LAY0` layout entries. */
  layouts: XcfLayoutMeta[];
  /** Parsed `LYR0` layer table records. */
  layers: XcfLayerMeta[];
  /** Parsed `VPT0` paper-space viewports. */
  viewports: XcfViewportMeta[];
  /** Primitive counts derived from chunk byte lengths. */
  counts: {
    lines: number;
    tris: number;
    texts: number;
    entities: number;
    clipVerts: number;
  };
  /** Contiguous layer and viewport index ranges computed during WASM streaming validation. */
  ranges: XcfRangeTables;
}

export interface WorkerIndexRequest {
  id: number;
  type: 'index';
  buffer: ArrayBuffer;
  chunkSize?: number;
}

export type WorkerIndexResponse =
  | {
      id: number;
      ok: true;
      payload: XcfIndexedPayload;
    }
  | {
      id: number;
      ok: false;
      error: string;
    };
