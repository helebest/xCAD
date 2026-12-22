import type { DrawingDetailDto, DrawingSummaryDto, LayoutDto } from '@xcad/sdk';

export type DrawingSummaryWithSize = DrawingSummaryDto & {
  fileSizeBytes?: number | null;
};

export type DrawingDetailWithSize = DrawingDetailDto & {
  fileSizeBytes?: number | null;
};

export type LibraryViewMode = 'grid' | 'list';

export const LIBRARY_STORAGE_VIEW_KEY = 'xcad-library-view';
export const LIBRARY_STORAGE_PAGE_SIZE_KEY = 'xcad-library-page-size';

export const DEFAULT_GRID_PAGE_SIZE = 12;
export const DEFAULT_LIST_PAGE_SIZE = 20;
export const LIBRARY_PAGE_SIZE_OPTIONS = [12, 20, 50, 100] as const;

export type LibraryPageSize = (typeof LIBRARY_PAGE_SIZE_OPTIONS)[number];

export interface LibraryDrawingItem {
  docId: string;
  title: string;
  latestRevId: string;
  revNo: number | null;
  createdAtMs: number;
  updatedAtMs: number;
  fileSizeBytes: number | null;
  layoutCount: number | null;
  thumbnailDataUrl: string | null;
  annotationCount: number | null;
  missingImages: string[];
  isInSession: boolean;
  isActive: boolean;
}

export interface MergeLibraryDrawingsInput {
  serverSummaries: readonly DrawingSummaryWithSize[];
  sessionDrawings: readonly DrawingDetailWithSize[];
  activeDocId: string | null;
  getThumbnail?: (docId: string, sessionDoc: DrawingDetailWithSize | null) => string | null;
  getAnnotationCount?: (docId: string) => number | null;
  getFileSizeBytes?: (docId: string, sessionDoc: DrawingDetailWithSize | null) => number | null;
}

export interface PaginatedLibraryResult {
  items: LibraryDrawingItem[];
  totalItems: number;
  totalPages: number;
  currentPage: number;
  pageSize: number;
  startIndex: number;
  endIndex: number;
}

function isValidPageSize(value: number): value is LibraryPageSize {
  return (LIBRARY_PAGE_SIZE_OPTIONS as readonly number[]).includes(value);
}

export function readSavedLibraryViewMode(): LibraryViewMode {
  try {
    const raw = localStorage.getItem(LIBRARY_STORAGE_VIEW_KEY);
    if (raw === 'grid' || raw === 'list') {
      return raw;
    }
  } catch {
    // Ignore storage unavailability (private mode / SSR)
  }
  return 'grid';
}

export function saveLibraryViewMode(mode: LibraryViewMode): void {
  try {
    localStorage.setItem(LIBRARY_STORAGE_VIEW_KEY, mode);
  } catch {
    // Ignore storage write failure
  }
}

export function readSavedLibraryPageSize(viewMode: LibraryViewMode): LibraryPageSize {
  try {
    const raw = localStorage.getItem(LIBRARY_STORAGE_PAGE_SIZE_KEY);
    if (raw !== null) {
      const parsed = Number(raw);
      if (Number.isFinite(parsed) && isValidPageSize(parsed)) {
        return parsed;
      }
    }
  } catch {
    // Ignore storage read failure
  }
  return viewMode === 'list' ? DEFAULT_LIST_PAGE_SIZE : DEFAULT_GRID_PAGE_SIZE;
}

export function saveLibraryPageSize(pageSize: LibraryPageSize): void {
  try {
    localStorage.setItem(LIBRARY_STORAGE_PAGE_SIZE_KEY, String(pageSize));
  } catch {
    // Ignore storage write failure
  }
}

function normalizeFileSizeBytes(value: number | null | undefined): number | null {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) {
    return null;
  }
  return Math.floor(value);
}

export function formatDrawingFileSize(bytes: number | null | undefined): string {
  if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes <= 0) {
    return '—';
  }
  if (bytes < 1024) {
    return `${Math.round(bytes)} B`;
  }
  const kb = bytes / 1024;
  if (bytes < 1024 * 1024) {
    return `${bytes < 10 * 1024 ? kb.toFixed(1) : Math.round(kb)} KB`;
  }
  const mb = bytes / (1024 * 1024);
  if (bytes < 1024 ** 3) {
    return `${bytes < 10 * 1024 * 1024 ? mb.toFixed(2) : mb.toFixed(1)} MB`;
  }
  const gb = bytes / 1024 ** 3;
  return `${gb.toFixed(2)} GB`;
}

export function mergeLibraryDrawings(input: MergeLibraryDrawingsInput): LibraryDrawingItem[] {
  const sessionById = new Map<string, DrawingDetailWithSize>();
  for (const doc of input.sessionDrawings) {
    sessionById.set(doc.docId, doc);
  }

  const mergedById = new Map<string, LibraryDrawingItem>();

  for (const summary of input.serverSummaries) {
    const sessionDoc = sessionById.get(summary.docId) ?? null;
    const revNo = sessionDoc ? (sessionDoc.revNo ?? 1) : null;
    const layoutCount = sessionDoc ? sessionDoc.layouts.length : null;
    const missingImages = sessionDoc?.missingImages ? [...sessionDoc.missingImages] : [];
    const createdAtMs = sessionDoc?.createdAtMs ?? summary.createdAtMs;
    const updatedAtMs = Math.max(summary.updatedAtMs, sessionDoc?.createdAtMs ?? 0);
    const matchesSummaryRev =
      !sessionDoc ||
      !sessionDoc.revId ||
      !summary.latestRevId ||
      sessionDoc.revId === summary.latestRevId;
    const fileSizeBytes = matchesSummaryRev
      ? (normalizeFileSizeBytes(sessionDoc?.fileSizeBytes) ??
          normalizeFileSizeBytes(summary.fileSizeBytes) ??
          normalizeFileSizeBytes(input.getFileSizeBytes?.(summary.docId, sessionDoc)))
      : (normalizeFileSizeBytes(sessionDoc.fileSizeBytes) ?? null);

    mergedById.set(summary.docId, {
      docId: summary.docId,
      title: sessionDoc?.title || summary.title,
      latestRevId: sessionDoc?.revId || summary.latestRevId || '',
      revNo,
      createdAtMs,
      updatedAtMs,
      fileSizeBytes,
      layoutCount,
      thumbnailDataUrl: input.getThumbnail?.(summary.docId, sessionDoc) ?? null,
      annotationCount: input.getAnnotationCount?.(summary.docId) ?? null,
      missingImages,
      isInSession: sessionDoc !== null,
      isActive: input.activeDocId === summary.docId,
    });
  }

  // Include any in-session drawings not yet present in serverSummaries (e.g. offline/mock API or fresh upload)
  for (const sessionDoc of input.sessionDrawings) {
    if (mergedById.has(sessionDoc.docId)) continue;
    const fileSizeBytes =
      normalizeFileSizeBytes(sessionDoc.fileSizeBytes) ??
      normalizeFileSizeBytes(input.getFileSizeBytes?.(sessionDoc.docId, sessionDoc));
    mergedById.set(sessionDoc.docId, {
      docId: sessionDoc.docId,
      title: sessionDoc.title,
      latestRevId: sessionDoc.revId ?? '',
      revNo: sessionDoc.revNo ?? 1,
      createdAtMs: sessionDoc.createdAtMs,
      updatedAtMs: sessionDoc.createdAtMs,
      fileSizeBytes,
      layoutCount: sessionDoc.layouts.length,
      thumbnailDataUrl: input.getThumbnail?.(sessionDoc.docId, sessionDoc) ?? null,
      annotationCount: input.getAnnotationCount?.(sessionDoc.docId) ?? null,
      missingImages: sessionDoc.missingImages ? [...sessionDoc.missingImages] : [],
      isInSession: true,
      isActive: input.activeDocId === sessionDoc.docId,
    });
  }

  return Array.from(mergedById.values()).sort((a, b) => {
    if (b.updatedAtMs !== a.updatedAtMs) {
      return b.updatedAtMs - a.updatedAtMs;
    }
    return a.title.localeCompare(b.title);
  });
}

export function filterLibraryDrawings(
  items: readonly LibraryDrawingItem[],
  keyword: string,
): LibraryDrawingItem[] {
  const trimmed = keyword.trim().toLowerCase();
  if (!trimmed) {
    return [...items];
  }
  return items.filter(
    (item) =>
      item.title.toLowerCase().includes(trimmed) ||
      item.docId.toLowerCase().includes(trimmed),
  );
}

export function paginateLibraryDrawings(
  items: readonly LibraryDrawingItem[],
  page: number,
  pageSize: number,
): PaginatedLibraryResult {
  const safePageSize = Math.max(1, Math.floor(pageSize));
  const totalItems = items.length;
  const totalPages = Math.max(1, Math.ceil(totalItems / safePageSize));
  const currentPage = Math.min(Math.max(1, Math.floor(page)), totalPages);
  const startIndex = (currentPage - 1) * safePageSize;
  const endIndex = Math.min(startIndex + safePageSize, totalItems);
  return {
    items: items.slice(startIndex, endIndex),
    totalItems,
    totalPages,
    currentPage,
    pageSize: safePageSize,
    startIndex,
    endIndex,
  };
}

export function pickPreferredThumbnailLayout(layouts: readonly LayoutDto[]): LayoutDto | null {
  if (!layouts || layouts.length === 0) return null;
  return (
    layouts.find((l) => !l.isPaper && l.name.toLowerCase() === 'model') ??
    layouts.find((l) => !l.isPaper) ??
    layouts[0] ??
    null
  );
}

export function resolveLibraryThumbnailSrc(
  docId: string,
  sessionThumbnail: string | null,
  persistedThumbnails: Readonly<Record<string, string>>,
): string | null {
  return sessionThumbnail ?? persistedThumbnails[docId] ?? null;
}

export function formatRelativeTimeZh(timestampMs: number, nowMs = Date.now()): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) {
    return '--';
  }
  const diffMs = nowMs - timestampMs;
  if (diffMs < 60_000) {
    return '刚刚';
  }
  const diffMinutes = Math.floor(diffMs / 60_000);
  if (diffMinutes < 60) {
    return `${diffMinutes} 分钟前`;
  }
  const diffHours = Math.floor(diffMinutes / 60);
  if (diffHours < 24) {
    return `${diffHours} 小时前`;
  }
  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 30) {
    return `${diffDays} 天前`;
  }
  const date = new Date(timestampMs);
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}
