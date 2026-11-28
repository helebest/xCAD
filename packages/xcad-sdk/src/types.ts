import type { XcfLayerMeta, XcfLayoutMeta, XcfSceneHeadMeta, XcfViewportMeta } from 'xcad-wasm-worker';

export type BackgroundTheme = 'dark' | 'light';
export type ViewerTool = 'pan' | 'zoom-window';

export interface HealthStatus {
  status: string;
  engine: string;
  xcfVersion: number;
}

export interface LayoutDto {
  layoutId: string;
  layoutIndex: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
  etag: string;
  xcfUrl: string;
}

export interface DrawingSummaryDto {
  docId: string;
  title: string;
  latestRevId: string | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface DrawingDetailDto {
  docId: string;
  title: string;
  revId: string | null;
  revNo: number | null;
  sourceSha256: string | null;
  sourceFormat: string | null;
  status: string | null;
  createdAtMs: number;
  layouts: LayoutDto[];
}

export interface XCadClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
  authToken?: string;
}

export interface ViewerLayerState extends XcfLayerMeta {
  /** Effective runtime visibility bit currently uploaded to the 8 KiB Layer UBO. */
  runtimeVisible: boolean;
}

export interface ViewerSceneSummary {
  head: XcfSceneHeadMeta;
  layouts: XcfLayoutMeta[];
  layers: ViewerLayerState[];
  viewports: XcfViewportMeta[];
  counts: {
    lines: number;
    tris: number;
    texts: number;
    entities: number;
    clipVerts: number;
  };
}

export interface WorldCoords {
  x: number;
  y: number;
}

export interface ScreenRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface RendererOptions {
  theme?: BackgroundTheme;
  showLineweight?: boolean;
  preserveDrawingBuffer?: boolean;
  fontFamily?: string;
}

export interface XCadViewerOptions extends RendererOptions {
  disableWorker?: boolean;
  onPointerMove?: (coords: WorldCoords) => void;
  onCameraChange?: (zoomPercent: number) => void;
  onWindowZoomChange?: (rect: ScreenRect | null) => void;
  onToolChange?: (tool: ViewerTool) => void;
  onSceneLoaded?: (summary: ViewerSceneSummary) => void;
}
