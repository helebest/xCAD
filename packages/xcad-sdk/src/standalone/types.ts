import type { StandaloneXcfSource } from '../types.js';

export type XCadSdkLanguage = 'zh' | 'zh-tw' | 'en';

export type XCadBackgroundMode = 'dark' | 'light' | 'monochrome';

export type XCadToolbarGroupKey =
  | 'viewport'
  | 'save'
  | 'measures'
  | 'annotations'
  | 'tools'
  | 'layer'
  | 'layout';

export type XCadToolbarHideItems = Partial<Record<XCadToolbarGroupKey, readonly string[]>>;

export type XCadMeasureToolKind =
  | 'length'
  | 'area'
  | 'coordinate'
  | 'arc'
  | 'angle'
  | 'setProportion';

export interface XCadSdkOptions {
  /** Target container HTMLElement or DOM element ID. */
  container?: HTMLElement | string;
  /** Alias for `container` element ID. */
  wrapId?: string;
  /** UI language (`'zh' | 'zh-tw' | 'en'`, default `'zh'`). */
  language?: XCadSdkLanguage;
  /** Optional API host prefix; empty string (`""`, default) guarantees 0 external HTTP requests. */
  apiHost?: string;
  /** Optional custom HTTP headers forwarded on URL `render(url)` requests. */
  apiHeader?: Record<string, string>;
  /**
   * Fine-grained toolbar visibility control:
   * - Empty array `[]` hides the entire group (0 DOM nodes).
   * - Non-empty array hides the listed child commands within that group.
   */
  toolbarHideItems?: XCadToolbarHideItems;
  /** When `true`, hides the entire `'tools'` group (search / bookmarks). */
  isHideMarks?: boolean;
  /** When `true`, hides all HUD toolbars and capsules (pure headless canvas). */
  isHideToolbar?: boolean;
  /** Controls whether existing annotations can be grip-dragged/modified (default `false`). */
  allowAnnotationModify?: boolean;
  /** When `true`, `render()` requires a non-empty token supplied via `setAccessToken()`. */
  requireAuth?: boolean;
  /** Disable spawning a Web Worker (primarily for Node/Vitest unit tests). */
  disableWorker?: boolean;
}

export interface XCadRenderOptions {
  fileId?: string;
  /** Fit camera to drawing extents on load (default `true`; pass `false` to preserve camera). */
  defaultViewport?: boolean;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  fetchImpl?: typeof fetch;
}

export interface XCadLayoutInfo {
  id: number;
  handle: string;
  globalName: string;
  nickName: string;
  isModel: boolean;
  isActive: boolean;
  encoderVersion?: number;
}

export interface XCadLayerInfo {
  id: number;
  name: string;
  color: [number, number, number, number];
  status: boolean;
  frozen: boolean;
  locked: boolean;
  plottable: boolean;
}

export interface XCadMeasuresController {
  accuracy: number;
  readonly proportion: number;
  setProportion(value: number): number;
}

export interface XCadTipsApi {
  showProgress(message?: string, percent?: number): void;
  hide(): void;
  closeProgress(): void;
  showToast(message: string, durationMs?: number): void;
}

export interface XCadChangeLayoutEvent {
  id: number;
  nickName: string;
  globalName: string;
  handle: string;
}

export interface XCadSwitchLayerEvent {
  layerId?: number;
  name?: string;
  all?: boolean;
  status: boolean;
}

export interface XCadMeasureResultEvent {
  kind: 'length' | 'area' | 'coordinate' | 'arc' | 'angle';
  value: number;
  formatted: string;
  unit: string;
  detail: Record<string, unknown>;
}

export interface XCadZoomEvent {
  zoom: number;
}

export interface XCadCommandTriggerEvent {
  group: XCadToolbarGroupKey;
  command: string;
}

export interface XCadAnnotationChangeEvent {
  action: 'add' | 'update' | 'delete';
  annotation: Record<string, unknown>;
}

export interface XCadSdkEventMap {
  annotationChange: XCadAnnotationChangeEvent;
  changeLayout: XCadChangeLayoutEvent;
  switchLayer: XCadSwitchLayerEvent;
  measureResult: XCadMeasureResultEvent;
  zoom: XCadZoomEvent;
  commandTrigger: XCadCommandTriggerEvent;
}

export type XCadSdkEventName = keyof XCadSdkEventMap;
export type XCadSdkEventListener<K extends XCadSdkEventName = XCadSdkEventName> = (
  payload: XCadSdkEventMap[K],
) => void;

export type XCadRenderSource = StandaloneXcfSource;
