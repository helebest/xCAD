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
export const XCF_SRH0_RECORD_BYTES = 40;
export const XCF_CHR0_RECORD_BYTES = 24;
export const XCF_IMG0_RECORD_BYTES = 64;
export const XCF_TIL0_RECORD_BYTES = 48;
export const XCF_ARC0_RECORD_BYTES = 48;
export const XCF_SEG0_RECORD_BYTES = 24;
export const XCF_RNG0_RECORD_BYTES = 56;
export const XCF_RNL0_RECORD_BYTES = 8;
export const XCF_RNV0_RECORD_BYTES = 8;
export const XCF_LAYM_RECORD_BYTES = 16;
export const XCF_RAS0_HEADER_BYTES = 16;
export const XCF_SUBF_RECORD_BYTES = 48;

export const XCF_MAX_DRAW_ORDER = (1 << 22) - 1;
export const XCF_DRAW_ORDER_MASK = XCF_MAX_DRAW_ORDER;
export const XCF_ORDER_FLAGS_SHIFT = 24;

export const XCF_MODE_COMPACT = 0 as const;
export const XCF_MODE_PROGRESSIVE_LOD0 = 1 as const;
export const XCF_MODE_PROGRESSIVE_TILE = 2 as const;
export const XCF_MODE_SEARCH_INDEX = 3 as const;
export const XCF_MODE_PROGRESSIVE_ARCHIVE = 4 as const;

export type XcfModeValue =
  | typeof XCF_MODE_COMPACT
  | typeof XCF_MODE_PROGRESSIVE_LOD0
  | typeof XCF_MODE_PROGRESSIVE_TILE
  | typeof XCF_MODE_SEARCH_INDEX
  | typeof XCF_MODE_PROGRESSIVE_ARCHIVE;

export const RAS0_MIME_PNG = 1 as const;
export const RAS0_MIME_JPEG = 2 as const;
export const RAS0_MIME_BMP = 3 as const;
export const RAS0_MIME_GIF = 4 as const;

export const SUBFRAME_KIND_LOD0 = 0 as const;
export const SUBFRAME_KIND_TILE = 1 as const;
export const SUBFRAME_KIND_SEARCH_INDEX = 2 as const;

export type XcfSubframeKind =
  | typeof SUBFRAME_KIND_LOD0
  | typeof SUBFRAME_KIND_TILE
  | typeof SUBFRAME_KIND_SEARCH_INDEX;

export const LAYER_FLAG_VISIBLE = 1 << 0;
export const LAYER_FLAG_FROZEN = 1 << 1;
export const LAYER_FLAG_LOCKED = 1 << 2;
export const LAYER_FLAG_PLOTTABLE = 1 << 3;
export const LAYER_FLAG_ACI7 = 1 << 4;

/** Layout flag (`XcfLayoutEntry.flags`): bit 0 hides the 2D `$UCSICON` HUD for this layout. */
export const LAYOUT_FLAG_UCSICON_OFF = 1 << 0;
/** Layout flag (`XcfLayoutEntry.flags`): bit 1 marks the active layout carried by this standalone XCF. */
export const LAYOUT_FLAG_ACTIVE = 1 << 1;

export const LINE_FLAG_ACI7 = 1 << 0;
export const LINE_FLAG_GLYPH_STROKE = 1 << 1;
export const LINE_FLAG_WIPEOUT_FRAME = 1 << 2;
export const LINE_FLAG_DOT_POINT = 1 << 3;
export const LINE_FLAG_ARC_TESSELLATION = 1 << 4;
export const LINE_FLAG_LINETYPE_DASH = 1 << 5;
export const LINE_FLAG_HATCH_PATTERN = 1 << 6;
export const LINE_FLAG_LITERAL_COLOR = 1 << 7;

export const ARC_FLAG_FULL_CIRCLE = 1 << 0;
export const RING_FLAG_HAS_HOLES = 1 << 0;
export const RING_FLAG_IS_HATCH = 1 << 1;

export const SNAP_CHUNK_LIN0 = 0;
export const SNAP_CHUNK_SEG0 = 1;
export const SNAP_CHUNK_ARC0 = 2;
export const SNAP_CHUNK_RNG0 = 3;
export const SNAP_CHUNK_RNL0 = 4;
export const SNAP_CHUNK_RNV0 = 5;

export const TRI_FLAG_ACI7 = 1 << 0;
export const TRI_FLAG_WIPEOUT_MASK = 1 << 1;
export const TRI_FLAG_TRANSLUCENT = 1 << 2;
export const TRI_FLAG_LITERAL_COLOR = 1 << 7;

export const TEXT_FLAG_ACI7 = 1 << 0;
export const TEXT_FLAG_LITERAL_COLOR = 1 << 7;

export const IMG_FLAG_ACI7 = 1 << 0;
export const IMG_FLAG_TRANSPARENT = 1 << 1;
export const IMG_FLAG_CLIP_INVERTED = 1 << 2;

export const TEXT_DECOR_UNDERLINE = 1 << 0;
export const TEXT_DECOR_OVERLINE = 1 << 1;
export const TEXT_DECOR_STRIKETHROUGH = 1 << 2;
export const TEXT_DECOR_BOLD = 1 << 3;
export const TEXT_DECOR_ITALIC = 1 << 4;

export const ENTITY_REF_NONE = 0xffffffff;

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
  | 'ENT0'
  | 'SRH0'
  | 'CHR0'
  | 'IMG0'
  | 'TIL0'
  | 'ARC0'
  | 'SEG0'
  | 'RNG0'
  | 'RNL0'
  | 'RNV0'
  | 'LAYM'
  | 'RAS0'
  | 'SUBF'
  | 'BLOB';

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
  /** Optional encoder generation encoded in `HEAD.reserved[0..2]` (`u16` LE). */
  encoderVersion?: number;
}

export interface XcfLayoutMeta {
  extentsF64: [number, number, number, number];
  name: string;
  primCount: number;
  layoutId: number;
  isPaper: boolean;
  flags: number;
  /** True when `LAYOUT_FLAG_UCSICON_OFF` is set on this layout (`$UCSICON` hidden). */
  ucsIconOff?: boolean;
  /** True when `LAYOUT_FLAG_ACTIVE` (`1 << 1`) is set on this layout. */
  isActive?: boolean;
  /** Canonical layout global name from `TAG_LAYM` (e.g. `*Model_Space`, `*Paper_Space`). */
  globalName?: string;
  /** Uppercase hexadecimal layout handle from `TAG_LAYM` (e.g. `1F`). */
  handleHex?: string;
}

export interface XcfInlineRasterSlice {
  /** Canonical 16-char lowercase hex XXH3/asset hash matching `IMG0.assetHash64Hex`. */
  assetHashHex: string;
  /** Resolved MIME type (`image/png`, `image/jpeg`, `image/bmp`, `image/gif`, or `application/octet-stream`). */
  mimeType: string;
  /** Raw wire `mime_kind` code (`1=png`, `2=jpeg`, `3=bmp`, `4=gif`). */
  mimeKind: number;
  /** Entry flags from `XcfInlineRasterHeader.flags`. */
  flags: number;
  /** Byte offset of the image payload inside the `Raw(0)` frame buffer. */
  byteOffset: number;
  /** Exact unpadded byte length of the image payload. */
  byteLength: number;
  /** View over the unpadded image bytes. */
  bytes: Uint8Array;
}

export interface XcfSubframeEntry {
  /** Exact byte offset from byte `0` of the outer `ProgressiveArchive` `.xcf` file. */
  fileOffset: number;
  /** Stored (typically `Deflate(1)`) byte length of this sub-frame. */
  byteLen: number;
  /** Uncompressed `Raw(0)` byte length of this sub-frame. */
  rawLen: number;
  /** Canonical 16-char lowercase hex XXH3-64 digest matching sub-frame `XcfHeader.checksum_xxh3`. */
  etagXxh3Hex: string;
  /** Local RTE bounding box `[minX, minY, maxX, maxY]`. */
  bboxRte: [number, number, number, number];
  /** Hilbert curve sort key for spatial tiles. */
  hilbertCode: number;
  /** Tile index (`0..K-1`) for `Tile` sub-frames. */
  tileId: number;
  /** Sub-frame kind (`0=Lod0`, `1=Tile`, `2=SearchIndex`). */
  subframeKind: XcfSubframeKind;
  /** Sub-frame flags. */
  flags: number;
}

export interface XcfProgressiveArchiveDirectory {
  version: number;
  chunkCount: number;
  rawByteLen: number;
  checksumXxh3Hex: string;
  subfByteOffset: number;
  subfPayloadLen: number;
  subframes: XcfSubframeEntry[];
  lod0: XcfSubframeEntry | null;
  tiles: XcfSubframeEntry[];
  searchIndex: XcfSubframeEntry | null;
}

export interface XcfHeaderInspection {
  version: number;
  mode: XcfModeValue;
  compression: number;
  chunkCount: number;
  rawByteLen: number;
  checksumXxh3Hex: string;
  /** Present when `mode === XCF_MODE_PROGRESSIVE_ARCHIVE` and at least 40 bytes were provided. */
  subfPayloadLen?: number;
  /** Minimum prefix bytes (`40 + subfPayloadLen`) needed to parse `TAG_SUBF`. */
  subfRequiredBytes?: number;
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

export interface XcfTileMeta {
  bboxRte: [number, number, number, number];
  hilbertCode: number;
  primCount: number;
  rawByteLen: number;
  entityCount: number;
  /** Canonical 16-char lowercase hex XXH3-64 digest matching tile frame `XcfHeader.checksum_xxh3`. */
  etagXxh3Hex: string;
  tileId: number;
  gridX: number;
  gridY: number;
  gridOrder: number;
  flags: number;
}

export interface XcfImageMeta {
  originRte: [number, number];
  uExtent: [number, number];
  vExtent: [number, number];
  /** Canonical 16-char lowercase hex hash, or `''` when unbound (`asset_hash64 == 0`). */
  assetHash64Hex: string;
  clipVertStart: number;
  clipVertCount: number;
  orderAndFlags: number;
  drawOrder: number;
  flags: number;
  entityIdx: number;
  name: string;
  pixelWidth: number;
  pixelHeight: number;
  layerId: number;
  viewportId: number;
  alpha: number;
}

export interface XcfCharBox {
  originRte: [number, number];
  advU: [number, number];
  heightV: [number, number];
}

export interface XcfSearchRunMeta {
  bboxRte: [number, number, number, number];
  textOff: number;
  textLen: number;
  chrStart: number;
  chrCount: number;
  entityRef: number;
  layerId: number;
  viewportId: number;
  flags: number;
}

export interface TextSearchOptions {
  caseSensitive?: boolean;
  maxResults?: number;
}

export interface TextSearchMatch {
  runIndex: number;
  text: string;
  matchStartChar: number;
  matchCharCount: number;
  viewportId: number;
  layerId: number;
  entityRef: number;
  runBboxRte: [number, number, number, number];
  charBoxes: XcfCharBox[];
}

export interface SearchIndexSummary {
  runCount: number;
  charBoxCount: number;
  totalChars: number;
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
  /** Stream mode (`0=Compact`, `1=ProgressiveLod0`, `2=ProgressiveTile`, `3=SearchIndex`). */
  mode: XcfModeValue;
  /** Canonical 16-char lowercase hex XXH3-64 checksum from the 32-byte XCF header. */
  checksumXxh3Hex: string;
  /** Raw IEEE-754 little-endian bits `[xLo, xHi, yLo, yHi]` of `HEAD.origin_f64`. */
  originF64Bits: [number, number, number, number];
  /** Chunk directory keyed by tag. */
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
  /** Parsed `TIL0` spatial Hilbert tile directory entries (present in `ProgressiveLod0`). */
  tiles: XcfTileMeta[];
  /** Parsed `IMG0` raster image placement records. */
  images: XcfImageMeta[];
  /** Parsed `RAS0` inline raster image slices embedded directly inside the XCF frame. */
  inlineRasters?: XcfInlineRasterSlice[];
  /** True when the mounted frame carries inline `SRH0`/`CHR0` search chunks. */
  hasInlineSearch?: boolean;
  /** Count of `SRH0` searchable text runs (present in `SearchIndex`). */
  searchRunsCount: number;
  /** Count of `CHR0` per-character oriented parallelogram boxes (present in `SearchIndex`). */
  charBoxesCount: number;
  /** Core primitive counts derived from chunk byte lengths. */
  counts: {
    lines: number;
    tris: number;
    texts: number;
    entities: number;
    clipVerts: number;
  };
  /** Contiguous layer and viewport index ranges computed during WASM streaming validation. */
  ranges: XcfRangeTables;
  /** Standalone JS-owned `ArrayBuffer` carrying the packed Hilbert R-Tree SnapPack (`XSP1`). */
  snapPackBuffer?: ArrayBuffer;
  /** Counts of analytic geometry chunks present in this frame. */
  analyticCounts?: {
    arcs: number;
    segs: number;
    rings: number;
    ringLoops: number;
    ringVerts: number;
  };
}

export interface WorkerInitWasmModuleRequest {
  id: number;
  type: 'initWasmModule';
  module: WebAssembly.Module;
}

export interface WorkerIndexRequest {
  id: number;
  type: 'index';
  buffer: ArrayBuffer;
  chunkSize?: number;
}

export interface WorkerMountSceneRequest {
  id: number;
  type: 'mountScene';
  sceneKey: string;
  buffer: ArrayBuffer;
  chunkSize?: number;
  deferBackground?: boolean;
}

export interface WorkerHydrateSceneBackgroundRequest {
  id: number;
  type: 'hydrateSceneBackground';
  sceneKey: string;
}

export interface SceneBackgroundHydrationResult {
  snapPackBuffer?: ArrayBuffer;
  searchSummary?: SearchIndexSummary;
}

export interface WorkerMountTileRequest {
  id: number;
  type: 'mountTile';
  sceneKey: string;
  tileId: number;
  buffer: ArrayBuffer;
  expectedEtagXxh3?: string;
  chunkSize?: number;
}

export interface WorkerMountSearchRequest {
  id: number;
  type: 'mountSearch';
  sceneKey: string;
  buffer: ArrayBuffer;
  chunkSize?: number;
}

export interface WorkerSearchTextRequest {
  id: number;
  type: 'searchText';
  sceneKey: string;
  query: string;
  options?: TextSearchOptions;
}

export interface WorkerEvictSceneRequest {
  id: number;
  type: 'evictScene';
  sceneKey: string;
}

export type WorkerRequest =
  | WorkerInitWasmModuleRequest
  | WorkerIndexRequest
  | WorkerMountSceneRequest
  | WorkerHydrateSceneBackgroundRequest
  | WorkerMountTileRequest
  | WorkerMountSearchRequest
  | WorkerSearchTextRequest
  | WorkerEvictSceneRequest;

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

export type WorkerResponse =
  | {
      id: number;
      ok: true;
      kind: 'index';
      payload: XcfIndexedPayload;
    }
  | {
      id: number;
      ok: true;
      kind: 'searchSummary';
      summary: SearchIndexSummary;
    }
  | {
      id: number;
      ok: true;
      kind: 'searchMatches';
      matches: TextSearchMatch[];
    }
  | {
      id: number;
      ok: true;
      kind: 'hydrateBackground';
      result: SceneBackgroundHydrationResult;
    }
  | {
      id: number;
      ok: true;
      kind: 'wasmInitialized';
    }
  | {
      id: number;
      ok: true;
      kind: 'evicted';
    }
  | {
      id: number;
      ok: false;
      error: string;
    };
