import type { MarkupKind, MarkupTextBorderStyle, StampPresetId } from '../markup/types.js';
import type { StandaloneXcfSource } from '../types.js';

export type XCadSdkLanguage = 'zh' | 'zh-tw' | 'en';

export type XCadBackgroundMode = 'dark' | 'light' | 'gray';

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
  /**
   * Automatically display the built-in frosted-glass progress card and load-error notice
   * during `sdk.render()` when the host has not manually opened `sdk.Tips.showProgress()`
   * (default `true`).
   */
  autoRenderTips?: boolean;
}

export interface XCadRenderOptions {
  fileId?: string;
  /** Fit camera to drawing extents on load (default `true`; pass `false` to preserve camera). */
  defaultViewport?: boolean;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  fetchImpl?: typeof fetch;
  /** Per-call override for `autoRenderTips` (default inherits `XCadSdkOptions.autoRenderTips ?? true`). */
  autoTips?: boolean;
  /** Custom label shown in the built-in progress card during `render()`. */
  progressLabel?: string;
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

export interface XCadAnnotationAttachment {
  snapshotHashHex?: string;
  imageUrl?: string;
  image?: string;
  caption?: string;
  [key: string]: unknown;
}

export interface XCadAnnotationContent {
  kind?: MarkupKind;
  params: number[];
  layoutName?: string;
  layoutGlobalName?: string;
  layoutHandle?: string;
  text?: string;
  color?: string;
  lineWidthPx?: number;
  opacity?: number;
  fontSizePx?: number;
  worldTextHeight?: number;
  textColor?: string;
  borderStyle?: MarkupTextBorderStyle;
  bordered?: boolean;
  stampPreset?: StampPresetId;
  stampTitle?: string;
  stampAuthor?: string;
  stampDate?: string;
  attachments?: XCadAnnotationAttachment[];
  photos?: XCadAnnotationAttachment[];
  screenshotDataUrl?: string;
  [key: string]: unknown;
}

export interface XCadAnnotationEnvelope {
  localId: string;
  fileId?: string;
  kind?: MarkupKind;
  layoutName?: string;
  layoutGlobalName?: string;
  layoutHandle?: string;
  content: XCadAnnotationContent;
  [key: string]: unknown;
}

export interface XCadTextHookContext {
  localId: string;
  kind: MarkupKind;
  worldPos: [number, number];
  screenPos: [number, number];
  defaultText: string;
  setText: (text: string) => void;
  cancel: () => void;
}

export interface XCadTextHooks {
  onInputText?: (ctx: XCadTextHookContext) => void;
  setText: (text: string) => void;
}

export interface XCadReviewHookContext extends XCadTextHookContext {
  screenshotDataUrl: string;
  bboxWcs: [number, number, number, number];
}

export interface XCadReviewHooks {
  onScreenshot?: (dataUrl: string, ctx: XCadReviewHookContext) => void;
  onInputText?: (ctx: XCadReviewHookContext) => void;
  setText: (text: string) => void;
}

export interface XCadStampCatalogItem {
  id: StampPresetId;
  label: string;
  color?: string;
  author?: string;
}

export interface XCadStampData {
  stampPreset?: StampPresetId;
  stampTitle?: string;
  stampAuthor?: string;
  stampDate?: string;
  color?: string;
}

export interface XCadStampHookContext {
  localId: string;
  worldPos: [number, number];
  screenPos: [number, number];
  setStampData: (data: XCadStampData) => void;
  cancel: () => void;
}

export interface XCadStampHooks {
  catalog?: XCadStampCatalogItem[];
  onStampPlaced?: (ctx: XCadStampHookContext) => void;
  setStampData: (data: XCadStampData) => void;
}

export interface XCadPhotoPinHookContext {
  localId: string;
  worldPos: [number, number];
  screenPos: [number, number];
  setPhotos: (attachments: XCadAnnotationAttachment[], caption?: string) => void;
  cancel: () => void;
}

export interface XCadPhotoPinHooks {
  onSelectPhotos?: (ctx: XCadPhotoPinHookContext) => void;
  onClickPhotoPin?: (item: XCadAnnotationEnvelope) => void;
}

export interface XCadAnnotationsController {
  readonly data: XCadAnnotationEnvelope[];
  show(list: readonly XCadAnnotationEnvelope[]): void;
  showIncrement(item: XCadAnnotationEnvelope): void;
  clear(): void;
  deleteAnnotation(localId: string): boolean;
  setVisible(visible: boolean): void;
  isVisible(): boolean;
  setActiveTool(kind: MarkupKind | null): void;
  getActiveTool(): MarkupKind | null;
  setColor(color: string): void;
  getColor(): string;
  setLineWidth(px: number): void;
  getLineWidth(): number;
  getSelectedId(): string | null;
  select(localId: string | null): boolean;
  canSelectAnnotation?: (item: XCadAnnotationEnvelope) => boolean;
  readonly textHooks: XCadTextHooks;
  readonly reviewHooks: XCadReviewHooks;
  readonly stampHooks: XCadStampHooks;
  readonly photoPinHooks: XCadPhotoPinHooks;
}

export interface XCadAnnotationChangeEvent {
  action: 'add' | 'modify' | 'delete';
  data: XCadAnnotationEnvelope;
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
