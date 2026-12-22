<script setup lang="ts">
import {
  RiAddLine,
  RiCloseLine,
  RiFileTextLine,
  RiImageAddLine,
  RiUploadCloud2Line,
} from '@remixicon/vue';
import type { DrawingDetailDto } from '@xcad/sdk';
import { computed, onUnmounted, ref, watch } from 'vue';
import {
  MAX_CAD_UPLOAD_BYTES,
  MAX_COMPANION_RASTER_BYTES,
  hasCadMagicSignature,
  isSupportedCadExtension,
  partitionUploadFilesWithSniff,
} from '../file-grouping';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Dialog } from './ui/dialog';

type UploadQueueStatus =
  | 'queued'
  | 'uploading'
  | 'parsing'
  | 'thumbnail'
  | 'done'
  | 'invalid'
  | 'error';

interface UploadQueueEntry {
  id: string;
  file: File;
  kind: 'cad' | 'raster';
  status: UploadQueueStatus;
  progress: number;
  invalidReason: 'size' | 'format' | 'duplicate' | null;
  errorText: string | null;
  detail: DrawingDetailDto | null;
  thumbnailDataUrl: string | null;
  batchId: number;
  isRevisionUpdate?: boolean;
}

interface CadBatchTracker {
  batchId: number;
  cadIds: Set<string>;
  settledCadIds: Set<string>;
  rasterIds: Set<string>;
  rasterFiles: File[];
  anyCadFailed: boolean;
  completedDetails: DrawingDetailDto[];
  failedRasterReasons: Map<File, string>;
}

export interface UploadFileProgressOptions {
  signal: AbortSignal;
  onUploadProgress: (loadedBytes: number, totalBytes: number) => void;
}

export interface UploadFileOutcome {
  detail: DrawingDetailDto;
  failedCompanionFiles?: readonly File[];
  companionWarning?: string;
}

export type UploadFileHandlerResult = DrawingDetailDto | UploadFileOutcome;

export interface ConfirmedUploadedDrawing {
  detail: DrawingDetailDto;
  thumbnailDataUrl: string | null;
}

export interface UpdateVersionTargetDrawing {
  docId: string;
  title: string;
  revNo: number | null;
}

const props = withDefaults(
  defineProps<{
    open: boolean;
    uploadFile: (
      file: File,
      companionRasters: File[],
      options?: UploadFileProgressOptions,
    ) => Promise<UploadFileHandlerResult>;
    uploadCompanionImages?: (
      docId: string,
      companionRasters: File[],
      revId?: string,
      signal?: AbortSignal,
    ) => Promise<UploadFileHandlerResult>;
    generateThumbnail?: (
      detail: DrawingDetailDto,
      signal: AbortSignal,
      onProgress?: (percent: number) => void,
    ) => Promise<string | null>;
    discardStagedDrawing?: (docId: string) => Promise<void>;
    discardStagedRevision?: (docId: string, revId: string) => Promise<void>;
    targetDrawing?: UpdateVersionTargetDrawing | null;
    initialFiles?: readonly File[];
    sourceView?: 'library' | 'workbench';
  }>(),
  {
    targetDrawing: null,
    sourceView: 'library',
  },
);

const emit = defineEmits<{
  close: [];
  confirm: [outcomes: ConfirmedUploadedDrawing[]];
  consumedInitialFiles: [];
}>();

const MAX_CONCURRENT_UPLOADS = 2;
const MAX_UPDATE_COMPANION_RASTERS = 64;

let entrySeq = 0;
let batchSeq = 0;
let dialogSessionGen = 0;
let sessionClosedHandled = false;
let activeUploadWorkers = 0;
let isPumpingCompanionAttachments = false;

const fileInputRef = ref<HTMLInputElement | null>(null);
const queue = ref<UploadQueueEntry[]>([]);
const isDragging = ref<boolean>(false);
const pendingInspectCount = ref<number>(0);
const pendingAttachmentVersion = ref<number>(0);

const entryControllers = new Map<string, AbortController>();
const stagedDocIds = new Set<string>();
const pendingRollbackDocIds = new Set<string>();
const discardedDocIds = new Set<string>();
const retryDiscardRequestedDocIds = new Set<string>();
const inFlightDiscardByDocId = new Map<string, Promise<void>>();
const stagedRevisions = new Map<string, { docId: string; revId: string }>();
const pendingRollbackRevisions = new Map<string, { docId: string; revId: string }>();
const discardedRevisionKeys = new Set<string>();
const retryDiscardRequestedRevKeys = new Set<string>();
const inFlightDiscardByRevKey = new Map<string, Promise<void>>();
const batchTrackers = new Map<number, CadBatchTracker>();
const pendingCadWorkIds: string[] = [];
const pendingTargetCadIdsByRasterId = new Map<string, Set<string>>();
const rasterAttachedCadCountById = new Map<string, number>();
const rasterExplicitBindingById = new Map<
  string,
  { allExplicit: boolean; boundBasenames: Set<string> }
>();
const rasterFailedReasonById = new Map<string, string>();

const isUpdateMode = computed(() => Boolean(props.targetDrawing));
const dialogTitle = computed(() => (isUpdateMode.value ? '更新图纸版本' : '添加图纸'));
const dialogCloseLabel = computed(() =>
  isUpdateMode.value ? '关闭更新图纸版本对话框' : '关闭添加图纸对话框',
);
const confirmButtonLabel = computed(() => (isUpdateMode.value ? '确认更新' : '确认'));
const dropzoneTitleText = computed(() =>
  isUpdateMode.value ? '拖拽新版本图纸到此处，或点击上传' : '拖拽图纸到此处，或点击上传',
);
const dropzoneSubtitleText = computed(() =>
  isUpdateMode.value
    ? '支持 DWG / DXF，最大 100 MB，单次更新 1 份主图纸（可附带配图）'
    : '支持 DWG / DXF，最大 100 MB',
);
const cadQueueCount = computed(() => queue.value.filter((item) => item.kind === 'cad').length);
const queueHeadingText = computed(() =>
  isUpdateMode.value ? `待更新版本：${cadQueueCount.value}` : `待添加图纸：${cadQueueCount.value}`,
);

const doneCadEntries = computed(() =>
  queue.value.filter((item) => item.kind === 'cad' && item.status === 'done' && item.detail !== null),
);

const inFlightCount = computed(() => {
  void pendingAttachmentVersion.value;
  return queue.value.filter(
    (item) =>
      (item.kind === 'cad' &&
        (item.status === 'queued' ||
          item.status === 'uploading' ||
          item.status === 'parsing' ||
          item.status === 'thumbnail')) ||
      (item.kind === 'raster' &&
        (item.status === 'uploading' ||
          item.status === 'parsing' ||
          item.status === 'thumbnail' ||
          pendingTargetCadIdsByRasterId.has(item.id))),
  ).length;
});

const canConfirm = computed(
  () =>
    doneCadEntries.value.length >= 1 &&
    inFlightCount.value === 0 &&
    pendingInspectCount.value === 0,
);

function normalizeRasterBasename(name: string): string {
  return name.replace(/^.*[/\\]/, '').normalize('NFC').trim().toLowerCase();
}

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError';
}

function isEntryInProgress(entry: UploadQueueEntry): boolean {
  if (entry.kind === 'raster' && entry.status === 'queued') {
    return false;
  }
  return (
    entry.status === 'queued' ||
    entry.status === 'uploading' ||
    entry.status === 'parsing' ||
    entry.status === 'thumbnail'
  );
}

function formatProgressLabel(entry: UploadQueueEntry): string {
  if (entry.kind === 'raster') {
    if (entry.status === 'queued') return '关联配图 · 待随图纸上传';
    if (entry.status === 'uploading') return `正在上传配图... ${entry.progress}%`;
    if (entry.status === 'parsing') return `正在绑定配图... ${entry.progress}%`;
    if (entry.status === 'thumbnail') return `正在刷新缩略图... ${entry.progress}%`;
  }
  if (entry.status === 'queued') return '正在上传图纸... 0%';
  if (entry.status === 'uploading') return `正在上传图纸... ${entry.progress}%`;
  if (entry.status === 'parsing') return `正在解析图纸... ${entry.progress}%`;
  if (entry.status === 'thumbnail') return `正在生成缩略图... ${entry.progress}%`;
  return '';
}

function findEntry(id: string): UploadQueueEntry | undefined {
  return queue.value.find((item) => item.id === id);
}

function bumpPendingAttachmentVersion(): void {
  pendingAttachmentVersion.value += 1;
}

function clearPendingCompanionAttachmentState(): void {
  pendingTargetCadIdsByRasterId.clear();
  rasterAttachedCadCountById.clear();
  rasterExplicitBindingById.clear();
  rasterFailedReasonById.clear();
  bumpPendingAttachmentVersion();
}

function finalizePendingRasterEntry(rasterEntry: UploadQueueEntry): void {
  const rasterId = rasterEntry.id;
  const failReason = rasterFailedReasonById.get(rasterId);
  const attachedCount = rasterAttachedCadCountById.get(rasterId) ?? 0;
  const bindingState = rasterExplicitBindingById.get(rasterId);

  pendingTargetCadIdsByRasterId.delete(rasterId);
  rasterAttachedCadCountById.delete(rasterId);
  rasterExplicitBindingById.delete(rasterId);
  rasterFailedReasonById.delete(rasterId);
  bumpPendingAttachmentVersion();

  if (failReason) {
    rasterEntry.status = 'error';
    rasterEntry.progress = 0;
    rasterEntry.errorText = failReason;
  } else if (attachedCount > 0) {
    const normName = normalizeRasterBasename(rasterEntry.file.name);
    rasterEntry.status = 'done';
    rasterEntry.progress = 100;
    rasterEntry.errorText =
      bindingState?.allExplicit && !bindingState.boundBasenames.has(normName)
        ? '未被当前图纸引用（服务端已忽略）'
        : null;
  } else {
    rasterEntry.status = 'queued';
    rasterEntry.progress = 0;
    rasterEntry.errorText = null;
  }
}

function dropCadFromPendingRasters(cadId: string): void {
  let mutated = false;
  for (const [rasterId, targetCads] of [...pendingTargetCadIdsByRasterId.entries()]) {
    if (!targetCads.delete(cadId)) continue;
    mutated = true;
    if (targetCads.size === 0) {
      const liveR = findEntry(rasterId);
      if (liveR) {
        finalizePendingRasterEntry(liveR);
      } else {
        pendingTargetCadIdsByRasterId.delete(rasterId);
        rasterAttachedCadCountById.delete(rasterId);
        rasterExplicitBindingById.delete(rasterId);
        rasterFailedReasonById.delete(rasterId);
      }
    }
  }
  if (mutated) {
    bumpPendingAttachmentVersion();
  }
}

function discardStagedDocId(docId: string): Promise<void> {
  if (!docId || discardedDocIds.has(docId)) {
    return Promise.resolve();
  }
  const existing = inFlightDiscardByDocId.get(docId);
  if (existing) {
    retryDiscardRequestedDocIds.add(docId);
    return existing;
  }
  pendingRollbackDocIds.add(docId);
  if (!props.discardStagedDrawing) {
    stagedDocIds.delete(docId);
    pendingRollbackDocIds.delete(docId);
    discardedDocIds.add(docId);
    return Promise.resolve();
  }
  let rawPromise: Promise<void>;
  try {
    rawPromise = Promise.resolve(props.discardStagedDrawing(docId));
  } catch (syncErr) {
    rawPromise = Promise.reject(syncErr);
  }
  const task: Promise<void> = rawPromise.then(
    () => {
      if (inFlightDiscardByDocId.get(docId) === task) {
        inFlightDiscardByDocId.delete(docId);
      }
      retryDiscardRequestedDocIds.delete(docId);
      stagedDocIds.delete(docId);
      pendingRollbackDocIds.delete(docId);
      discardedDocIds.add(docId);
    },
    () => {
      if (inFlightDiscardByDocId.get(docId) === task) {
        inFlightDiscardByDocId.delete(docId);
      }
      // Keep docId in pendingRollbackDocIds (and out of discardedDocIds) so subsequent
      // cancel / session close retries DELETE instead of dropping rollback ownership.
      if (retryDiscardRequestedDocIds.delete(docId)) {
        return discardStagedDocId(docId);
      }
      return undefined;
    },
  );
  inFlightDiscardByDocId.set(docId, task);
  return task;
}

function makeStagedRevisionKey(docId: string, revId: string): string {
  return `${docId}\u0000${revId}`;
}

function discardStagedRev(docId: string, revId: string): Promise<void> {
  if (!docId || !revId) {
    return Promise.resolve();
  }
  const key = makeStagedRevisionKey(docId, revId);
  if (discardedRevisionKeys.has(key)) {
    return Promise.resolve();
  }
  const existing = inFlightDiscardByRevKey.get(key);
  if (existing) {
    retryDiscardRequestedRevKeys.add(key);
    return existing;
  }
  pendingRollbackRevisions.set(key, { docId, revId });
  if (!props.discardStagedRevision) {
    stagedRevisions.delete(key);
    pendingRollbackRevisions.delete(key);
    discardedRevisionKeys.add(key);
    return Promise.resolve();
  }
  let rawPromise: Promise<void>;
  try {
    rawPromise = Promise.resolve(props.discardStagedRevision(docId, revId));
  } catch (syncErr) {
    rawPromise = Promise.reject(syncErr);
  }
  const task: Promise<void> = rawPromise.then(
    () => {
      if (inFlightDiscardByRevKey.get(key) === task) {
        inFlightDiscardByRevKey.delete(key);
      }
      retryDiscardRequestedRevKeys.delete(key);
      stagedRevisions.delete(key);
      pendingRollbackRevisions.delete(key);
      discardedRevisionKeys.add(key);
    },
    () => {
      if (inFlightDiscardByRevKey.get(key) === task) {
        inFlightDiscardByRevKey.delete(key);
      }
      if (retryDiscardRequestedRevKeys.delete(key)) {
        return discardStagedRev(docId, revId);
      }
      return undefined;
    },
  );
  inFlightDiscardByRevKey.set(key, task);
  return task;
}

function retryPendingRollbacks(): void {
  for (const docId of [...pendingRollbackDocIds]) {
    void discardStagedDocId(docId);
  }
  for (const { docId, revId } of [...pendingRollbackRevisions.values()]) {
    void discardStagedRev(docId, revId);
  }
}

function abortAndRollbackSession(): void {
  dialogSessionGen += 1;
  pendingCadWorkIds.length = 0;
  for (const controller of entryControllers.values()) {
    controller.abort();
  }
  entryControllers.clear();

  const docsToDiscard = new Set<string>([...stagedDocIds, ...pendingRollbackDocIds]);
  const revsToDiscard = new Map<string, { docId: string; revId: string }>([
    ...stagedRevisions.entries(),
    ...pendingRollbackRevisions.entries(),
  ]);
  for (const entry of queue.value) {
    if (!entry.detail?.docId) continue;
    if (entry.isRevisionUpdate) {
      if (entry.detail.revId) {
        revsToDiscard.set(makeStagedRevisionKey(entry.detail.docId, entry.detail.revId), {
          docId: entry.detail.docId,
          revId: entry.detail.revId,
        });
      }
    } else {
      docsToDiscard.add(entry.detail.docId);
    }
  }
  for (const docId of docsToDiscard) {
    void discardStagedDocId(docId);
  }
  for (const { docId, revId } of revsToDiscard.values()) {
    void discardStagedRev(docId, revId);
  }
  batchTrackers.clear();
  clearPendingCompanionAttachmentState();
  queue.value = [];
  isDragging.value = false;
  pendingInspectCount.value = 0;
  if (fileInputRef.value) {
    fileInputRef.value.value = '';
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      sessionClosedHandled = false;
      discardedDocIds.clear();
      discardedRevisionKeys.clear();
      retryPendingRollbacks();
      return;
    }
    if (!sessionClosedHandled) {
      sessionClosedHandled = true;
      abortAndRollbackSession();
    } else {
      dialogSessionGen += 1;
      pendingCadWorkIds.length = 0;
      for (const controller of entryControllers.values()) {
        controller.abort();
      }
      entryControllers.clear();
      retryPendingRollbacks();
      batchTrackers.clear();
      clearPendingCompanionAttachmentState();
      queue.value = [];
      isDragging.value = false;
      pendingInspectCount.value = 0;
      if (fileInputRef.value) {
        fileInputRef.value.value = '';
      }
    }
  },
);

watch(
  () => [props.open, props.initialFiles] as const,
  ([isOpen, initial]) => {
    if (!isOpen || !initial || initial.length === 0) return;
    const batch = [...initial];
    emit('consumedInitialFiles');
    void appendFiles(batch);
  },
  { immediate: true },
);

onUnmounted(() => {
  if (props.open && !sessionClosedHandled) {
    sessionClosedHandled = true;
    abortAndRollbackSession();
  } else {
    dialogSessionGen += 1;
    for (const controller of entryControllers.values()) {
      controller.abort();
    }
    entryControllers.clear();
  }
});

function finalizeBatchIfReady(batchId: number, gen: number): void {
  if (gen !== dialogSessionGen) return;
  const tracker = batchTrackers.get(batchId);
  if (!tracker) return;
  if (tracker.settledCadIds.size < tracker.cadIds.size) return;

  batchTrackers.delete(batchId);
  if (tracker.rasterIds.size === 0) return;

  const hasExplicitBindings =
    !tracker.anyCadFailed &&
    tracker.completedDetails.length > 0 &&
    tracker.completedDetails.every((detail) => detail.rasterBindings !== undefined);
  const boundRasterBasenames = new Set<string>();
  if (hasExplicitBindings) {
    for (const detail of tracker.completedDetails) {
      for (const key of Object.keys(detail.rasterBindings ?? {})) {
        boundRasterBasenames.add(key.normalize('NFC').trim().toLowerCase());
      }
    }
  }

  for (const rasterId of tracker.rasterIds) {
    const rasterEntry = findEntry(rasterId);
    if (!rasterEntry) continue;
    const failReason = tracker.failedRasterReasons.get(rasterEntry.file);
    if (failReason) {
      rasterEntry.status = 'error';
      rasterEntry.progress = 0;
      rasterEntry.errorText = failReason;
    } else if (!tracker.anyCadFailed && tracker.completedDetails.length > 0) {
      const normName = normalizeRasterBasename(rasterEntry.file.name);
      rasterEntry.status = 'done';
      rasterEntry.progress = 100;
      rasterEntry.errorText =
        hasExplicitBindings && !boundRasterBasenames.has(normName)
          ? '未被当前图纸引用（服务端已忽略）'
          : null;
    } else {
      // Keep non-errored rasters queued when any CAD in the batch failed so retry/replacement still includes them
      rasterEntry.status = 'queued';
      rasterEntry.progress = 0;
      rasterEntry.errorText = null;
    }
  }
}

async function processSingleCadEntry(entryId: string, gen: number): Promise<void> {
  const entry = findEntry(entryId);
  if (!entry || entry.kind !== 'cad' || entry.status !== 'queued' || gen !== dialogSessionGen) {
    return;
  }

  const tracker = batchTrackers.get(entry.batchId);
  const companions = tracker ? [...tracker.rasterFiles] : [];
  const controller = new AbortController();
  entryControllers.set(entry.id, controller);

  entry.status = 'uploading';
  entry.progress = 5;
  entry.errorText = null;

  const isRevUpdate = entry.isRevisionUpdate === true;
  let committedDocId: string | null = null;
  let committedRevId: string | null = null;
  const discardCommitted = (): void => {
    if (isRevUpdate) {
      if (committedDocId && committedRevId) {
        void discardStagedRev(committedDocId, committedRevId);
      }
    } else if (committedDocId) {
      void discardStagedDocId(committedDocId);
    }
  };

  try {
    const rawResult = await props.uploadFile(entry.file, companions, {
      signal: controller.signal,
      onUploadProgress: (loadedBytes, totalBytes) => {
        if (controller.signal.aborted || gen !== dialogSessionGen) return;
        const live = findEntry(entryId);
        if (!live) return;
        if (totalBytes > 0) {
          const ratio = Math.max(0, Math.min(1, loadedBytes / totalBytes));
          if (ratio >= 1) {
            live.status = 'parsing';
            live.progress = Math.max(live.progress, 72);
          } else {
            const pct = Math.round(5 + ratio * 60);
            live.status = 'uploading';
            live.progress = Math.max(live.progress, pct);
          }
        }
      },
    });

    const outcome: UploadFileOutcome =
      'detail' in rawResult ? rawResult : { detail: rawResult };
    committedDocId = outcome.detail.docId;
    committedRevId = outcome.detail.revId ?? null;

    const liveAfterUpload = findEntry(entryId);
    if (controller.signal.aborted || gen !== dialogSessionGen || !liveAfterUpload) {
      // Guard abort race: server already created this staged doc/rev -> roll it back immediately!
      discardCommitted();
      return;
    }

    if (isRevUpdate) {
      if (committedDocId && committedRevId) {
        stagedRevisions.set(makeStagedRevisionKey(committedDocId, committedRevId), {
          docId: committedDocId,
          revId: committedRevId,
        });
      }
    } else {
      stagedDocIds.add(committedDocId);
    }
    liveAfterUpload.detail = outcome.detail;
    liveAfterUpload.errorText = outcome.companionWarning ?? null;

    if (tracker && outcome.failedCompanionFiles && outcome.failedCompanionFiles.length > 0) {
      const reason = outcome.companionWarning ?? '关联配图上传失败，请稍后补传';
      for (const failedFile of outcome.failedCompanionFiles) {
        tracker.failedRasterReasons.set(failedFile, reason);
      }
    }

    // Stage C: Thumbnail generation & server persistence (75..99%)
    let thumbnailDataUrl: string | null = null;
    if (props.generateThumbnail) {
      liveAfterUpload.status = 'thumbnail';
      liveAfterUpload.progress = Math.max(liveAfterUpload.progress, 78);
      try {
        thumbnailDataUrl = await props.generateThumbnail(
          outcome.detail,
          controller.signal,
          (stepPercent) => {
            if (controller.signal.aborted || gen !== dialogSessionGen) return;
            const liveThumb = findEntry(entryId);
            if (!liveThumb || liveThumb.status !== 'thumbnail') return;
            const clamped = Math.max(0, Math.min(100, stepPercent));
            const mapped = Math.round(75 + (clamped / 100) * 24);
            liveThumb.progress = Math.max(liveThumb.progress, Math.min(99, mapped));
          },
        );
      } catch (thumbErr) {
        if (controller.signal.aborted || gen !== dialogSessionGen || isAbortError(thumbErr)) {
          discardCommitted();
          return;
        }
        // Degrade gracefully without failing the upload when WebGL/bitmap encoding is unavailable
        thumbnailDataUrl = null;
      }
    }

    const liveAfterThumb = findEntry(entryId);
    if (controller.signal.aborted || gen !== dialogSessionGen || !liveAfterThumb) {
      discardCommitted();
      return;
    }

    liveAfterThumb.thumbnailDataUrl = thumbnailDataUrl;
    liveAfterThumb.status = 'done';
    liveAfterThumb.progress = 100;
    tracker?.completedDetails.push(outcome.detail);
  } catch (err) {
    if (committedDocId && (controller.signal.aborted || gen !== dialogSessionGen || !findEntry(entryId))) {
      discardCommitted();
    }
    if (controller.signal.aborted || gen !== dialogSessionGen || isAbortError(err)) {
      return;
    }
    const live = findEntry(entryId);
    if (!live) return;
    if (tracker) {
      tracker.anyCadFailed = true;
    }
    live.status = 'error';
    live.progress = 0;
    live.errorText = err instanceof Error ? err.message : String(err);
    dropCadFromPendingRasters(entryId);
  } finally {
    if (entryControllers.get(entryId) === controller) {
      entryControllers.delete(entryId);
    }
    if (tracker) {
      tracker.settledCadIds.add(entryId);
      finalizeBatchIfReady(tracker.batchId, gen);
    }
    if (gen === dialogSessionGen && props.open) {
      void pumpCompanionAttachments(gen);
    }
  }
}

function pumpUploadQueue(gen: number): void {
  if (gen !== dialogSessionGen || !props.open) return;
  while (activeUploadWorkers < MAX_CONCURRENT_UPLOADS && pendingCadWorkIds.length > 0) {
    const nextId = pendingCadWorkIds.shift()!;
    const entry = findEntry(nextId);
    if (!entry || entry.status !== 'queued') continue;
    activeUploadWorkers += 1;
    void processSingleCadEntry(nextId, gen).finally(() => {
      activeUploadWorkers = Math.max(0, activeUploadWorkers - 1);
      pumpUploadQueue(dialogSessionGen);
    });
  }
}

async function pumpCompanionAttachments(gen: number): Promise<void> {
  if (isPumpingCompanionAttachments || !props.uploadCompanionImages || gen !== dialogSessionGen || !props.open) {
    return;
  }
  isPumpingCompanionAttachments = true;
  try {
    while (gen === dialogSessionGen && props.open && props.uploadCompanionImages) {
      let nextCad: UploadQueueEntry | undefined;
      let activeRasters: UploadQueueEntry[] = [];
      for (const cad of doneCadEntries.value) {
        const waiting = queue.value.filter(
          (item) =>
            item.kind === 'raster' &&
            pendingTargetCadIdsByRasterId.get(item.id)?.has(cad.id) === true,
        );
        if (waiting.length > 0) {
          nextCad = cad;
          activeRasters = waiting;
          break;
        }
      }
      if (!nextCad || !nextCad.detail || activeRasters.length === 0) {
        break;
      }

      const groupController = new AbortController();
      const itemControllers = new Map<string, AbortController>();
      for (const r of activeRasters) {
        const itemController = new AbortController();
        itemController.signal.addEventListener(
          'abort',
          () => {
            groupController.abort();
          },
          { once: true },
        );
        itemControllers.set(r.id, itemController);
        entryControllers.set(r.id, itemController);
        r.status = 'uploading';
        r.progress = 35;
        r.errorText = null;
      }

      const files = activeRasters.map((r) => r.file);
      let updatedDetail: DrawingDetailDto | null = null;
      const failedReasonsByFile = new Map<File, string>();
      let abortedGroup = false;

      try {
        const raw = await props.uploadCompanionImages(
          nextCad.detail.docId,
          files,
          nextCad.detail.revId ?? undefined,
          groupController.signal,
        );
        if (groupController.signal.aborted || gen !== dialogSessionGen) {
          abortedGroup = true;
        } else {
          const outcome: UploadFileOutcome = 'detail' in raw ? raw : { detail: raw };
          nextCad.detail = outcome.detail;
          updatedDetail = outcome.detail;
          if (outcome.failedCompanionFiles && outcome.failedCompanionFiles.length > 0) {
            const reason = outcome.companionWarning ?? '关联配图上传失败，请稍后补传';
            for (const f of outcome.failedCompanionFiles) {
              failedReasonsByFile.set(f, reason);
            }
          }
          if (props.generateThumbnail) {
            for (const r of activeRasters) {
              const liveR = findEntry(r.id);
              if (liveR) {
                liveR.status = 'thumbnail';
                liveR.progress = 85;
              }
            }
            try {
              const nextThumb = await props.generateThumbnail(outcome.detail, groupController.signal);
              if (!groupController.signal.aborted && gen === dialogSessionGen && nextThumb) {
                nextCad.thumbnailDataUrl = nextThumb;
              }
            } catch {
              // Keep prior thumbnail on failure
            }
            if (groupController.signal.aborted || gen !== dialogSessionGen) {
              abortedGroup = true;
            }
          }
        }
      } catch (err) {
        if (groupController.signal.aborted || gen !== dialogSessionGen || isAbortError(err)) {
          abortedGroup = true;
        } else {
          const reason = err instanceof Error ? err.message : String(err);
          for (const f of files) {
            failedReasonsByFile.set(f, reason);
          }
        }
      } finally {
        for (const [rId, itemController] of itemControllers.entries()) {
          if (entryControllers.get(rId) === itemController) {
            entryControllers.delete(rId);
          }
        }
      }

      if (gen !== dialogSessionGen || !props.open) {
        break;
      }

      if (abortedGroup) {
        // An individual raster row (or target CAD) was removed mid-flight: reset surviving rows
        // back to queued/uploading so the next loop iteration immediately reschedules them!
        for (const r of activeRasters) {
          const liveR = findEntry(r.id);
          if (!liveR) continue;
          const remainingTargets = pendingTargetCadIdsByRasterId.get(liveR.id);
          if (!remainingTargets || remainingTargets.size === 0) {
            finalizePendingRasterEntry(liveR);
          } else {
            liveR.status = 'queued';
            liveR.progress = 0;
            liveR.errorText = null;
          }
        }
        bumpPendingAttachmentVersion();
        continue;
      }

      const detailHasExplicitBindings =
        updatedDetail !== null && updatedDetail.rasterBindings !== undefined;
      const detailBoundNames = new Set<string>();
      if (detailHasExplicitBindings && updatedDetail) {
        for (const key of Object.keys(updatedDetail.rasterBindings ?? {})) {
          detailBoundNames.add(key.normalize('NFC').trim().toLowerCase());
        }
      }

      for (const r of activeRasters) {
        const liveR = findEntry(r.id);
        if (!liveR) {
          pendingTargetCadIdsByRasterId.delete(r.id);
          continue;
        }
        const failReason = failedReasonsByFile.get(liveR.file);
        if (failReason) {
          rasterFailedReasonById.set(liveR.id, failReason);
        } else if (updatedDetail) {
          rasterAttachedCadCountById.set(
            liveR.id,
            (rasterAttachedCadCountById.get(liveR.id) ?? 0) + 1,
          );
          const prevBinding = rasterExplicitBindingById.get(liveR.id) ?? {
            allExplicit: true,
            boundBasenames: new Set<string>(),
          };
          prevBinding.allExplicit = prevBinding.allExplicit && detailHasExplicitBindings;
          for (const bn of detailBoundNames) {
            prevBinding.boundBasenames.add(bn);
          }
          rasterExplicitBindingById.set(liveR.id, prevBinding);
        }

        const targets = pendingTargetCadIdsByRasterId.get(liveR.id);
        targets?.delete(nextCad.id);
        if (!targets || targets.size === 0) {
          finalizePendingRasterEntry(liveR);
        } else {
          // Still waiting on another in-flight CAD in the queue
          liveR.status = 'queued';
          liveR.progress = 0;
          bumpPendingAttachmentVersion();
        }
      }
    }
  } finally {
    isPumpingCompanionAttachments = false;
  }
}

async function appendFiles(files: File[]): Promise<void> {
  if (files.length === 0 || !props.open) return;
  const gen = dialogSessionGen;
  pendingInspectCount.value += 1;
  try {
    const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);
    if (gen !== dialogSessionGen || !props.open) return;

    const isRevUpdate = Boolean(props.targetDrawing);
    const currentBatchId = ++batchSeq;
    const nextEntries: UploadQueueEntry[] = [];
    const newValidCadEntries: UploadQueueEntry[] = [];
    const newValidRasterEntries: UploadQueueEntry[] = [];

    for (const file of cadFiles) {
      let supportedCad = isSupportedCadExtension(file);
      if (!supportedCad) {
        try {
          const probe = new Uint8Array(await file.slice(0, 4096).arrayBuffer());
          supportedCad = hasCadMagicSignature(probe);
        } catch {
          supportedCad = false;
        }
        if (gen !== dialogSessionGen || !props.open) return;
      }

      if (!supportedCad) {
        nextEntries.push({
          id: `upload-${++entrySeq}`,
          file,
          kind: 'cad',
          status: 'invalid',
          progress: 0,
          invalidReason: 'format',
          errorText: '不支持的文件格式',
          detail: null,
          thumbnailDataUrl: null,
          batchId: currentBatchId,
          isRevisionUpdate: isRevUpdate,
        });
        continue;
      }

      const oversized = file.size > MAX_CAD_UPLOAD_BYTES;
      const entry: UploadQueueEntry = {
        id: `upload-${++entrySeq}`,
        file,
        kind: 'cad',
        status: oversized ? 'invalid' : 'queued',
        progress: 0,
        invalidReason: oversized ? 'size' : null,
        errorText: oversized ? '超过 100 MB 大小限制' : null,
        detail: null,
        thumbnailDataUrl: null,
        batchId: currentBatchId,
        isRevisionUpdate: isRevUpdate,
      };
      nextEntries.push(entry);
      if (!oversized) {
        newValidCadEntries.push(entry);
      }
    }

    if (isRevUpdate && newValidCadEntries.length > 1) {
      for (const extraEntry of newValidCadEntries.slice(1)) {
        extraEntry.status = 'invalid';
        extraEntry.invalidReason = 'format';
        extraEntry.errorText = '单次更新仅支持 1 份主 CAD 图纸';
      }
      newValidCadEntries.splice(1);
    }

    if (isRevUpdate && newValidCadEntries.length > 0) {
      // Single-CAD update mode: remove and rollback any previously staged or in-flight main CAD file first
      const priorCadIds = queue.value.filter((item) => item.kind === 'cad').map((item) => item.id);
      for (const priorId of priorCadIds) {
        removeEntry(priorId);
      }
      const priorConsumedRasterIds = queue.value
        .filter((item) => item.kind === 'raster' && item.status !== 'queued')
        .map((item) => item.id);
      for (const rasterId of priorConsumedRasterIds) {
        removeEntry(rasterId);
      }
    }

    const existingValidRasterCount = queue.value.filter(
      (item) => item.kind === 'raster' && item.status !== 'invalid',
    ).length;
    const existingQueuedBasenames = new Set(
      queue.value
        .filter((item) => item.kind === 'raster' && item.status === 'queued')
        .map((item) => normalizeRasterBasename(item.file.name)),
    );
    for (const file of rasterFiles) {
      const oversized = file.size > MAX_COMPANION_RASTER_BYTES;
      if (oversized) {
        nextEntries.push({
          id: `upload-${++entrySeq}`,
          file,
          kind: 'raster',
          status: 'invalid',
          progress: 0,
          invalidReason: 'size',
          errorText: '超过 32 MB 配图大小限制',
          detail: null,
          thumbnailDataUrl: null,
          batchId: currentBatchId,
        });
        continue;
      }
      if (isRevUpdate && existingValidRasterCount + newValidRasterEntries.length >= MAX_UPDATE_COMPANION_RASTERS) {
        nextEntries.push({
          id: `upload-${++entrySeq}`,
          file,
          kind: 'raster',
          status: 'invalid',
          progress: 0,
          invalidReason: 'size',
          errorText: `单次最多附带 ${MAX_UPDATE_COMPANION_RASTERS} 张配图`,
          detail: null,
          thumbnailDataUrl: null,
          batchId: currentBatchId,
        });
        continue;
      }
      const normName = normalizeRasterBasename(file.name);
      if (existingQueuedBasenames.has(normName)) {
        nextEntries.push({
          id: `upload-${++entrySeq}`,
          file,
          kind: 'raster',
          status: 'invalid',
          progress: 0,
          invalidReason: 'duplicate',
          errorText: '存在同名配图冲突，请仅保留一份',
          detail: null,
          thumbnailDataUrl: null,
          batchId: currentBatchId,
        });
        continue;
      }
      existingQueuedBasenames.add(normName);
      const entry: UploadQueueEntry = {
        id: `upload-${++entrySeq}`,
        file,
        kind: 'raster',
        status: 'queued',
        progress: 0,
        invalidReason: null,
        errorText: null,
        detail: null,
        thumbnailDataUrl: null,
        batchId: currentBatchId,
      };
      nextEntries.push(entry);
      newValidRasterEntries.push(entry);
    }

    // Snapshot any previously queued (unconsumed) rasters BEFORE appending if we have new valid CADs
    const priorQueuedRasters =
      newValidCadEntries.length > 0
        ? queue.value.filter(
            (item) =>
              item.kind === 'raster' &&
              item.status === 'queued' &&
              !pendingTargetCadIdsByRasterId.has(item.id),
          )
        : [];

    const existingActiveOrDoneCads =
      newValidCadEntries.length === 0
        ? queue.value.filter(
            (item) => item.kind === 'cad' && item.status !== 'invalid' && item.status !== 'error',
          )
        : [];

    queue.value = [...queue.value, ...nextEntries];

    if (newValidCadEntries.length > 0) {
      const batchRasters = [...priorQueuedRasters, ...newValidRasterEntries];
      const tracker: CadBatchTracker = {
        batchId: currentBatchId,
        cadIds: new Set(newValidCadEntries.map((e) => e.id)),
        settledCadIds: new Set(),
        rasterIds: new Set(batchRasters.map((r) => r.id)),
        rasterFiles: batchRasters.map((r) => r.file),
        anyCadFailed: false,
        completedDetails: [],
        failedRasterReasons: new Map(),
      };
      batchTrackers.set(currentBatchId, tracker);
      for (const r of batchRasters) {
        r.status = 'uploading';
        r.progress = 15;
      }
      for (const cad of newValidCadEntries) {
        pendingCadWorkIds.push(cad.id);
      }
      pumpUploadQueue(gen);
    } else if (
      newValidRasterEntries.length > 0 &&
      existingActiveOrDoneCads.length > 0 &&
      props.uploadCompanionImages
    ) {
      const targetCadIds = existingActiveOrDoneCads.map((c) => c.id);
      for (const r of newValidRasterEntries) {
        pendingTargetCadIdsByRasterId.set(r.id, new Set(targetCadIds));
      }
      bumpPendingAttachmentVersion();
      void pumpCompanionAttachments(gen);
    }
  } finally {
    if (gen === dialogSessionGen) {
      pendingInspectCount.value = Math.max(0, pendingInspectCount.value - 1);
    }
  }
}

function handleBrowseClick(): void {
  fileInputRef.value?.click();
}

function handleFileInputChange(event: Event): void {
  const input = event.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  if (files.length > 0) {
    void appendFiles(files);
  }
  input.value = '';
}

function handleDropzoneDragOver(event: DragEvent): void {
  event.preventDefault();
  event.stopPropagation();
  isDragging.value = true;
}

function handleDropzoneDragLeave(event: DragEvent): void {
  event.stopPropagation();
  isDragging.value = false;
}

function handleDropzoneDrop(event: DragEvent): void {
  event.preventDefault();
  event.stopPropagation();
  isDragging.value = false;
  const files = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
  if (files.length > 0) {
    void appendFiles(files);
  }
}

function removeEntry(id: string): void {
  const removed = findEntry(id);
  if (!removed) return;

  const controller = entryControllers.get(id);
  if (controller) {
    controller.abort();
    entryControllers.delete(id);
  }

  const pendingIdx = pendingCadWorkIds.indexOf(id);
  if (pendingIdx >= 0) {
    pendingCadWorkIds.splice(pendingIdx, 1);
  }

  if (removed.detail?.docId) {
    if (removed.isRevisionUpdate) {
      if (removed.detail.revId) {
        void discardStagedRev(removed.detail.docId, removed.detail.revId);
      }
    } else {
      void discardStagedDocId(removed.detail.docId);
    }
  }

  const remaining = queue.value.filter((item) => item.id !== id);
  if (removed.kind === 'raster') {
    pendingTargetCadIdsByRasterId.delete(id);
    rasterAttachedCadCountById.delete(id);
    rasterExplicitBindingById.delete(id);
    rasterFailedReasonById.delete(id);
    bumpPendingAttachmentVersion();
  }
  if (removed.kind === 'raster' && removed.status === 'queued') {
    const removedNorm = normalizeRasterBasename(removed.file.name);
    const nextCandidate = remaining.find(
      (item) =>
        item.kind === 'raster' &&
        item.status === 'invalid' &&
        item.invalidReason === 'duplicate' &&
        normalizeRasterBasename(item.file.name) === removedNorm,
    );
    if (nextCandidate) {
      nextCandidate.status = 'queued';
      nextCandidate.invalidReason = null;
      nextCandidate.errorText = null;
    }
  }
  queue.value = remaining;

  if (removed.kind === 'cad') {
    dropCadFromPendingRasters(id);
  }

  const tracker = batchTrackers.get(removed.batchId);
  if (tracker) {
    if (removed.kind === 'cad') {
      tracker.settledCadIds.add(id);
      finalizeBatchIfReady(removed.batchId, dialogSessionGen);
    } else {
      tracker.rasterIds.delete(id);
    }
  }
}

function handleCancelDialog(): void {
  if (sessionClosedHandled) return;
  sessionClosedHandled = true;
  abortAndRollbackSession();
  emit('close');
}

function handleConfirmUpload(): void {
  if (!canConfirm.value) return;
  sessionClosedHandled = true;
  const confirmedEntries = doneCadEntries.value;
  const outcomes: ConfirmedUploadedDrawing[] = confirmedEntries.map((entry) => ({
    detail: entry.detail as DrawingDetailDto,
    thumbnailDataUrl: entry.thumbnailDataUrl,
  }));
  for (const entry of confirmedEntries) {
    if (!entry.detail?.docId) continue;
    if (entry.isRevisionUpdate) {
      if (entry.detail.revId) {
        stagedRevisions.delete(makeStagedRevisionKey(entry.detail.docId, entry.detail.revId));
      }
    } else {
      stagedDocIds.delete(entry.detail.docId);
    }
  }
  retryPendingRollbacks();
  dialogSessionGen += 1;
  pendingCadWorkIds.length = 0;
  for (const controller of entryControllers.values()) {
    controller.abort();
  }
  entryControllers.clear();
  batchTrackers.clear();
  clearPendingCompanionAttachmentState();
  queue.value = [];
  isDragging.value = false;
  pendingInspectCount.value = 0;
  if (fileInputRef.value) {
    fileInputRef.value.value = '';
  }
  emit('confirm', outcomes);
  emit('close');
}
</script>

<template>
  <Dialog
    :open="open"
    :title="dialogTitle"
    title-id="upload-drawing-dialog-title"
    :close-label="dialogCloseLabel"
    close-test-id="btn-close-upload-dialog"
    :close-disabled="false"
    closed-by="any"
    header-class="px-5 py-4"
    class="w-[min(576px,calc(100vw-24px))] max-h-[calc(100dvh-28px)] overflow-hidden"
    data-testid="upload-drawing-dialog"
    @close="handleCancelDialog"
  >
    <template #title-icon>
      <RiUploadCloud2Line
        v-if="isUpdateMode"
        class="w-5 h-5 text-foreground shrink-0"
        aria-hidden="true"
      />
      <RiAddLine v-else class="w-5 h-5 text-foreground shrink-0" aria-hidden="true" />
    </template>

    <div
      class="p-5 flex flex-col gap-4 overflow-y-auto min-h-0 flex-1 xcad-scroller"
      data-testid="upload-dialog-body"
    >
      <!-- Target drawing context banner (update-version mode) -->
      <div
        v-if="targetDrawing"
        class="flex items-center justify-between gap-2 rounded-md border border-border bg-surface-dim px-3 py-2"
        data-testid="upload-target-drawing-info"
      >
        <div class="flex items-center gap-1.5 min-w-0 flex-1 text-control">
          <span class="text-text-secondary shrink-0">目标图纸：</span>
          <span class="font-medium text-foreground truncate" :title="targetDrawing.title">
            {{ targetDrawing.title }}
          </span>
        </div>
        <Badge v-if="targetDrawing.revNo !== null" mono class="shrink-0">
          当前 V{{ targetDrawing.revNo }}
        </Badge>
      </div>

      <!-- Hidden file picker (matches server-supported CAD + companion raster formats) -->
      <input
        ref="fileInputRef"
        type="file"
        multiple
        accept=".dwg,.dxf,.dws,.dwt,.xcf,.png,.jpg,.jpeg,.bmp,.gif"
        class="hidden"
        data-testid="upload-dialog-file-input"
        @change="handleFileInputChange"
      />

      <!-- Drag & drop upload zone -->
      <div
        class="flex flex-col items-center justify-center gap-2 rounded-md border-2 border-dashed px-6 py-8 text-center transition-colors duration-150 ease-out cursor-pointer"
        :class="
          isDragging
            ? 'border-focus-accent-border bg-focus-accent-surface'
            : 'border-border bg-surface-dim hover:border-focus-accent-border'
        "
        role="button"
        tabindex="0"
        :aria-label="dropzoneTitleText"
        data-testid="upload-dropzone"
        @click="handleBrowseClick"
        @keydown.enter.prevent="handleBrowseClick"
        @keydown.space.prevent="handleBrowseClick"
        @dragover="handleDropzoneDragOver"
        @dragleave="handleDropzoneDragLeave"
        @drop="handleDropzoneDrop"
      >
        <div
          class="flex h-11 w-11 items-center justify-center rounded-full bg-surface-container text-focus-accent"
        >
          <RiUploadCloud2Line class="w-6 h-6" aria-hidden="true" />
        </div>
        <p class="m-0 text-body font-medium text-foreground">{{ dropzoneTitleText }}</p>
        <p class="m-0 text-control text-text-secondary">{{ dropzoneSubtitleText }}</p>
      </div>

      <!-- Auto-upload & segmented progress queue -->
      <div
        v-if="queue.length > 0"
        class="flex flex-col gap-2.5"
        data-testid="upload-file-queue"
      >
        <span
          class="text-control font-medium text-text-secondary tabular-nums"
          data-testid="upload-queue-heading"
        >
          {{ queueHeadingText }}
        </span>

        <div class="flex flex-col gap-2.5 max-h-[240px] overflow-y-auto xcad-scroller">
          <div
            v-for="entry in queue"
            :key="entry.id"
            class="flex flex-col gap-2 rounded-md border border-border bg-surface-dim px-3.5 py-2.5"
            :data-testid="`upload-queue-item-${entry.id}`"
            :data-upload-status="entry.status"
          >
            <div class="flex items-center justify-between gap-3">
              <div class="flex items-center gap-3 min-w-0 flex-1">
                <RiImageAddLine
                  v-if="entry.kind === 'raster'"
                  class="w-5 h-5 text-focus-accent shrink-0"
                  aria-hidden="true"
                />
                <RiFileTextLine
                  v-else
                  class="w-5 h-5 text-focus-accent shrink-0"
                  aria-hidden="true"
                />
                <div class="min-w-0 flex-1">
                  <p
                    class="m-0 text-body font-medium text-foreground truncate"
                    :title="entry.file.name"
                  >
                    {{ entry.file.name }}
                  </p>
                  <div
                    class="flex items-center gap-1.5 text-control text-text-secondary tabular-nums min-w-0"
                  >
                    <span class="shrink-0">{{ formatFileSize(entry.file.size) }}</span>
                    <span class="shrink-0" aria-hidden="true">·</span>
                    <template v-if="entry.status === 'done'">
                      <span class="text-status-success shrink-0">解析完成</span>
                      <span
                        v-if="entry.errorText"
                        class="text-status-warning truncate"
                        :title="entry.errorText"
                      >
                        · {{ entry.errorText }}
                      </span>
                    </template>
                    <span
                      v-else-if="isEntryInProgress(entry) || (entry.kind === 'raster' && entry.status === 'queued')"
                      class="text-focus-accent truncate"
                    >
                      {{ formatProgressLabel(entry) }}
                    </span>
                    <span
                      v-else
                      class="text-status-danger truncate"
                      :title="entry.errorText || '上传失败'"
                    >
                      {{ entry.errorText || '上传失败' }}
                    </span>
                  </div>
                </div>
              </div>

              <button
                type="button"
                class="inline-flex items-center justify-center rounded-sm p-1 text-text-muted cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-container hover:text-status-danger shrink-0"
                :aria-label="`移除 ${entry.file.name}`"
                :data-testid="`upload-remove-${entry.id}`"
                @click="removeEntry(entry.id)"
              >
                <RiCloseLine class="w-4 h-4" aria-hidden="true" />
              </button>
            </div>

            <div
              v-if="isEntryInProgress(entry)"
              class="h-1.5 w-full overflow-hidden rounded-full bg-surface-container"
              role="progressbar"
              :aria-valuenow="entry.progress"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-label="`${entry.file.name} 处理进度`"
            >
              <div
                class="h-full rounded-full bg-accent transition-[width] duration-150 ease-out"
                :style="{ width: `${entry.progress}%` }"
              />
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Modal footer -->
    <div
      class="flex items-center justify-end gap-2.5 border-t border-border bg-surface-dim px-5 py-3.5 shrink-0"
      data-testid="upload-dialog-footer"
    >
      <Button
        variant="outline"
        size="md"
        class="border border-border bg-surface-container px-3.5 py-1.5 text-foreground hover:bg-surface"
        data-testid="btn-cancel-upload"
        @click="handleCancelDialog"
      >
        取消
      </Button>
      <Button
        variant="primary"
        size="md"
        class="px-4 py-1.5"
        :disabled="!canConfirm"
        data-testid="btn-confirm-upload"
        @click="handleConfirmUpload"
      >
        {{ confirmButtonLabel }}
      </Button>
    </div>
  </Dialog>
</template>
