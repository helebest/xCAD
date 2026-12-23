/** Strict `1..=17` parametric markup kinds matching `xcad_core::MarkupKind` 1:1. */
export type MarkupKind =
  | 'text'
  | 'leader-arrow'
  | 'leader-ortho'
  | 'rev-cloud-rect'
  | 'rev-cloud-poly'
  | 'rev-cloud-leader'
  | 'line'
  | 'arrow'
  | 'polyline'
  | 'rect'
  | 'circle'
  | 'ellipse'
  | 'polygon'
  | 'highlighter'
  | 'freehand'
  | 'stamp'
  | 'photo-pin';

export const MARKUP_KINDS: readonly MarkupKind[] = [
  'text',
  'leader-arrow',
  'leader-ortho',
  'rev-cloud-rect',
  'rev-cloud-poly',
  'rev-cloud-leader',
  'line',
  'arrow',
  'polyline',
  'rect',
  'circle',
  'ellipse',
  'polygon',
  'highlighter',
  'freehand',
  'stamp',
  'photo-pin',
] as const;

export const MARKUP_KIND_CODE: Readonly<Record<MarkupKind, number>> = {
  text: 1,
  'leader-arrow': 2,
  'leader-ortho': 3,
  'rev-cloud-rect': 4,
  'rev-cloud-poly': 5,
  'rev-cloud-leader': 6,
  line: 7,
  arrow: 8,
  polyline: 9,
  rect: 10,
  circle: 11,
  ellipse: 12,
  polygon: 13,
  highlighter: 14,
  freehand: 15,
  stamp: 16,
  'photo-pin': 17,
};

export const MARKUP_KIND_FROM_CODE: Readonly<Record<number, MarkupKind>> = {
  1: 'text',
  2: 'leader-arrow',
  3: 'leader-ortho',
  4: 'rev-cloud-rect',
  5: 'rev-cloud-poly',
  6: 'rev-cloud-leader',
  7: 'line',
  8: 'arrow',
  9: 'polyline',
  10: 'rect',
  11: 'circle',
  12: 'ellipse',
  13: 'polygon',
  14: 'highlighter',
  15: 'freehand',
  16: 'stamp',
  17: 'photo-pin',
};

/** Semantic markup palette keys mapped to `--color-markup-*` tokens in `foundation.css`. */
export type MarkupSemanticColor =
  | 'red'
  | 'amber'
  | 'yellow'
  | 'emerald'
  | 'cyan'
  | 'blue'
  | 'violet'
  | 'contrast';

export const MARKUP_SEMANTIC_COLORS: readonly MarkupSemanticColor[] = [
  'red',
  'amber',
  'yellow',
  'emerald',
  'cyan',
  'blue',
  'violet',
  'contrast',
] as const;

export const MARKUP_STROKE_WIDTHS = [1, 2, 3, 5] as const;
export type MarkupStrokeWidth = (typeof MARKUP_STROKE_WIDTHS)[number];

export type MarkupReviewRegionShape =
  | 'rect-cloud'
  | 'freehand-cloud'
  | 'rect'
  | 'ellipse'
  | 'circle';

export const MARKUP_REVIEW_REGION_SHAPES: readonly MarkupReviewRegionShape[] = [
  'rect-cloud',
  'freehand-cloud',
  'rect',
  'ellipse',
  'circle',
] as const;

export type MarkupTextBorderStyle = 'all-border' | 'bottom-border' | 'no-border';

export const MARKUP_TEXT_BORDER_STYLES: readonly MarkupTextBorderStyle[] = [
  'all-border',
  'bottom-border',
  'no-border',
] as const;

export type StampPresetId = 'approved' | 'revise' | 'urgent' | 'void' | 'countersign' | 'custom';

export interface StampPresetDescriptor {
  id: StampPresetId;
  code: number;
  label: string;
  defaultColor: MarkupSemanticColor;
}

export const STAMP_PRESETS: readonly StampPresetDescriptor[] = [
  { id: 'urgent', code: 2, label: '已审', defaultColor: 'red' },
  { id: 'approved', code: 0, label: '合格', defaultColor: 'emerald' },
  { id: 'revise', code: 1, label: '修改', defaultColor: 'amber' },
  { id: 'void', code: 3, label: '作废', defaultColor: 'violet' },
  { id: 'countersign', code: 4, label: '会签', defaultColor: 'blue' },
  { id: 'custom', code: 5, label: '旗帜', defaultColor: 'cyan' },
] as const;

export const STAMP_PRESET_CODE: Readonly<Record<StampPresetId, number>> = {
  approved: 0,
  revise: 1,
  urgent: 2,
  void: 3,
  countersign: 4,
  custom: 5,
};

export interface MarkupStyle {
  color: MarkupSemanticColor;
  lineWidthPx: number;
  opacity: number;
  fontSizePx: number;
  /** Unified `text` flag (`A-02`): `false` = plain text, `true` = bordered & tinted text box. */
  bordered: boolean;
  stampPreset?: StampPresetId;
  stampTitle?: string;
  stampAuthor?: string;
  stampDate?: string;
  /** Review (`rev-cloud-leader`) region boundary shape (`rect-cloud` default). */
  regionShape?: MarkupReviewRegionShape;
  /** Callout text box border presentation (`all-border` | `bottom-border` | `no-border`). */
  borderStyle?: MarkupTextBorderStyle;
  /** Dedicated callout text semantic color (defaults to polarity-adaptive `'contrast'`). */
  textColor?: MarkupSemanticColor;
  /** Freehand revision cloud open/closed state (`true` = closed loop, `false` = open outward chain). */
  closed?: boolean;
  /** Dynamic WCS text height (`targetPx / max(1e-6, camera.scale)`) locked at creation to prevent reload drift. */
  worldTextHeight?: number;
}

export const DEFAULT_MARKUP_STYLE: Readonly<MarkupStyle> = {
  color: 'red',
  lineWidthPx: 2,
  opacity: 1,
  fontSizePx: 14,
  bordered: false,
};

export type MarkupAnchorMode = 'entity' | 'manual_wcs';

export interface MarkupAnchor {
  mode: MarkupAnchorMode;
  /** 16-char lowercase hex DWG entity handle (`'0000000000000000'` when `manual_wcs`). */
  entityHandleHex: string;
  viewportId: number;
  entityGeomHash32: number;
  entityBboxWcs: [number, number, number, number] | null;
  anchorWcs: [number, number];
}

export interface MarkupGeometry {
  /** Flat Layout World double-precision parameter vector matching `xcad_core::markup`. */
  params: number[];
}

export type MarkupStatus = 'open' | 'replied' | 'resolved' | 'closed' | 'reopened';
export type MarkupSeverity = 'info' | 'minor' | 'major' | 'critical';

/** Orthogonal `8+1` atomic capabilities issued by enterprise IAM / `xcad-server`. */
export type XCadCapability =
  | 'drawing:read'
  | 'drawing:upload'
  | 'drawing:delete'
  | 'drawing:export'
  | 'bookmark:manage'
  | 'annotation:create'
  | 'annotation:reply'
  | 'annotation:manage'
  | 'system:admin';

/** All 8 business workbench capabilities (granted by default in `open` mode; excludes `system:admin`). */
export const ALL_WORKBENCH_CAPABILITIES: readonly XCadCapability[] = [
  'drawing:read',
  'drawing:upload',
  'drawing:delete',
  'drawing:export',
  'bookmark:manage',
  'annotation:create',
  'annotation:reply',
  'annotation:manage',
] as const;

/** All 9 capabilities including server-side `system:admin`. */
export const ALL_XCAD_CAPABILITIES: readonly XCadCapability[] = [
  ...ALL_WORKBENCH_CAPABILITIES,
  'system:admin',
] as const;

const XCAD_CAPABILITY_SET = new Set<string>(ALL_XCAD_CAPABILITIES);

export function isXCadCapability(value: unknown): value is XCadCapability {
  return typeof value === 'string' && XCAD_CAPABILITY_SET.has(value);
}

export type DriftState = 'manual_wcs' | 'missing_entity' | 'intact' | 'moved' | 'reshaped';

export interface AnnotationReplyItem {
  replyId: string;
  annotationId: string;
  authorSub: string;
  authorName: string;
  authorRole: string;
  body: string;
  statusTransition: MarkupStatus | null;
  createdAtMs: number;
}

export interface AnnotationDriftDiagnostic {
  state: DriftState;
  targetRevId: string;
  driftPending: boolean;
  suggestedDeltaWcs?: [number, number] | null;
  currentBboxWcs?: [number, number, number, number] | null;
  currentGeomHash32?: number | null;
}

export interface AnnotationAttachment {
  snapshotHashHex?: string;
  imageUrl?: string;
  caption?: string;
}

export interface AnnotationItem {
  annotationId: string;
  docId: string;
  createdRevId: string;
  anchoredRevId: string;
  layoutName: string;
  kind: MarkupKind;
  anchor: MarkupAnchor;
  geometry: MarkupGeometry;
  style: MarkupStyle;
  contentText: string;
  status: MarkupStatus;
  severity: MarkupSeverity;
  assignee: string;
  authorSub: string;
  authorName: string;
  authorRole: string;
  snapshotHashHex: string | null;
  attachments?: AnnotationAttachment[];
  itemRev: number;
  createdAtMs: number;
  updatedAtMs: number;
  replies?: AnnotationReplyItem[];
  drift?: AnnotationDriftDiagnostic | null;
}

export interface CreateAnnotationPayload {
  revId?: string;
  layoutId?: string;
  layoutName: string;
  kind: MarkupKind;
  anchor: MarkupAnchor;
  geometry: MarkupGeometry;
  style: MarkupStyle;
  contentText?: string;
  severity?: MarkupSeverity;
  assignee?: string;
  attachments?: AnnotationAttachment[];
}

export interface PatchAnnotationAnchor {
  anchorWcs: [number, number];
  entityBboxWcs?: [number, number, number, number] | null;
}

export interface PatchAnnotationPayload {
  baseRev: number;
  patch: {
    geometry?: MarkupGeometry;
    anchor?: PatchAnnotationAnchor;
    style?: MarkupStyle;
    contentText?: string;
    status?: MarkupStatus;
    severity?: MarkupSeverity;
    assignee?: string;
    snapshotHashHex?: string | null;
    attachments?: AnnotationAttachment[];
  };
}

export interface CreateReplyPayload {
  body: string;
  statusTransition?: MarkupStatus | null;
  baseRev?: number;
}

export interface ReplyCreatedDto {
  annotation: AnnotationItem;
  reply: AnnotationReplyItem;
}

export interface ReanchorAnnotationPayload {
  targetRevId: string;
  baseRev: number;
}

export interface ReanchorPendingDto {
  status: 'building';
  driftPending: true;
  message: string;
}

export interface AnnotationConflictPayload {
  error: string;
  message: string;
  latest: AnnotationItem;
  conflictingFields: string[];
  deleted: boolean;
}

export interface BookmarkItem {
  bookmarkId: string;
  docId: string;
  layoutName: string;
  title: string;
  bboxWcs: [number, number, number, number];
  authorName: string;
  createdAtMs: number;
}

export interface CreateBookmarkPayload {
  layoutName: string;
  title: string;
  bboxWcs: [number, number, number, number];
}

export interface SessionInfoDto {
  authMode: 'open' | 'bearer' | string;
  userSub: string;
  userName: string;
  roleLabel: string | null;
  capabilities: XCadCapability[];
  watermarkEnforced: boolean;
  docScope?: string | null;
  embedAllowedOrigins?: string[];
}

export type MarkupGripKind = 0 | 1 | 2 | 3 | 4 | 5;

export interface MarkupGripHandle {
  id: number;
  x: number;
  y: number;
  kind: MarkupGripKind;
}

export interface MarkupTessellationResult {
  lines: Float64Array;
  fills: Float64Array;
  grips: MarkupGripHandle[];
  bboxWcs: [number, number, number, number];
}

export interface MarkupHitTestResult {
  annotationId: string;
  hitType: 'grip' | 'body';
  gripId: number;
  dist: number;
}
