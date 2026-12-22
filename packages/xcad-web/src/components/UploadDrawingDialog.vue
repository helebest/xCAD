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
    initialFiles?: readonly File[];
    sourceView?: 'library' | 'workbench';
  }>(),
  {
    sourceView: 'library',
  },
);

const emit = defineEmits<{
  close: [];
  confirm: [outcomes: ConfirmedUploadedDrawing[]];
  consumedInitialFiles: [];
}>();

const MAX_CONCURRENT_UPLOADS = 2;

let entrySeq = 0;
let batchSeq = 0;
let dialogSessionGen = 0;
let sessionClosedHandled = false;
let activeUploadWorkers = 0;

const fileInputRef = ref<HTMLInputElement | null>(null);
const queue = ref<UploadQueueEntry[]>([]);
const isDragging = ref<boolean>(false);
const pendingInspectCount = ref<number>(0);

const entryControllers = new Map<string, AbortController>();
const stagedDocIds = new Set<string>();
const discardedDocIds = new Set<string>();
const batchTrackers = new Map<number, CadBatchTracker>();
const pendingCadWorkIds: string[] = [];

const cadQueueCount = computed(() => queue.value.filter((item) => item.kind === 'cad').length);

const doneCadEntries = computed(() =>
  queue.value.filter((item) => item.kind === 'cad' && item.status === 'done' && item.detail !== null),
);

const inFlightCount = computed(
  () =>
    queue.value.filter(
      (item) =>
        (item.kind === 'cad' &&
          (item.status === 'queued' ||
            item.status === 'uploading' ||
            item.status === 'parsing' ||
            item.status === 'thumbnail')) ||
        (item.kind === 'raster' &&
          (item.status === 'uploading' ||
            item.status === 'parsing' ||
            item.status === 'thumbnail')),
    ).length,
);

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

function discardStagedDocId(docId: string): void {
  if (!docId) return;
  stagedDocIds.delete(docId);
  if (discardedDocIds.has(docId)) return;
  discardedDocIds.add(docId);
  if (props.discardStagedDrawing) {
    void Promise.resolve(props.discardStagedDrawing(docId)).catch(() => {
      // Best-effort rollback cleanup; never crash dialog dismissal
    });
  }
}

function abortAndRollbackSession(): void {
  dialogSessionGen += 1;
  pendingCadWorkIds.length = 0;
  for (const controller of entryControllers.values()) {
    controller.abort();
  }
  entryControllers.clear();

  const docsToDiscard = new Set<string>(stagedDocIds);
  for (const entry of queue.value) {
    if (entry.detail?.docId) {
      docsToDiscard.add(entry.detail.docId);
    }
  }
  for (const docId of docsToDiscard) {
    discardStagedDocId(docId);
  }
  stagedDocIds.clear();
  batchTrackers.clear();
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
      stagedDocIds.clear();
      batchTrackers.clear();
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

  let committedDocId: string | null = null;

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

    const liveAfterUpload = findEntry(entryId);
    if (controller.signal.aborted || gen !== dialogSessionGen || !liveAfterUpload) {
      // Guard abort race: server already created this staged doc -> roll it back immediately!
      discardStagedDocId(committedDocId);
      return;
    }

    stagedDocIds.add(committedDocId);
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
          discardStagedDocId(committedDocId);
          return;
        }
        // Degrade gracefully without failing the upload when WebGL/bitmap encoding is unavailable
        thumbnailDataUrl = null;
      }
    }

    const liveAfterThumb = findEntry(entryId);
    if (controller.signal.aborted || gen !== dialogSessionGen || !liveAfterThumb) {
      discardStagedDocId(committedDocId);
      return;
    }

    liveAfterThumb.thumbnailDataUrl = thumbnailDataUrl;
    liveAfterThumb.status = 'done';
    liveAfterThumb.progress = 100;
    tracker?.completedDetails.push(outcome.detail);
  } catch (err) {
    if (committedDocId && (controller.signal.aborted || gen !== dialogSessionGen || !findEntry(entryId))) {
      discardStagedDocId(committedDocId);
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
  } finally {
    if (entryControllers.get(entryId) === controller) {
      entryControllers.delete(entryId);
    }
    if (tracker) {
      tracker.settledCadIds.add(entryId);
      finalizeBatchIfReady(tracker.batchId, gen);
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

async function attachCompanionRastersToStagedCads(
  rasterEntries: UploadQueueEntry[],
  gen: number,
): Promise<void> {
  if (!props.uploadCompanionImages || rasterEntries.length === 0) return;
  const targetCads = doneCadEntries.value.slice();
  if (targetCads.length === 0) return;

  const controller = new AbortController();
  for (const r of rasterEntries) {
    entryControllers.set(r.id, controller);
    r.status = 'uploading';
    r.progress = 35;
    r.errorText = null;
  }

  const files = rasterEntries.map((r) => r.file);
  const failedReasons = new Map<File, string>();
  const updatedDetails: DrawingDetailDto[] = [];

  try {
    for (const cadEntry of targetCads) {
      if (controller.signal.aborted || gen !== dialogSessionGen || !cadEntry.detail) break;
      try {
        const raw = await props.uploadCompanionImages(
          cadEntry.detail.docId,
          files,
          cadEntry.detail.revId ?? undefined,
          controller.signal,
        );
        if (controller.signal.aborted || gen !== dialogSessionGen) break;
        const outcome: UploadFileOutcome = 'detail' in raw ? raw : { detail: raw };
        cadEntry.detail = outcome.detail;
        updatedDetails.push(outcome.detail);
        if (outcome.failedCompanionFiles && outcome.failedCompanionFiles.length > 0) {
          const reason = outcome.companionWarning ?? '关联配图上传失败，请稍后补传';
          for (const f of outcome.failedCompanionFiles) {
            failedReasons.set(f, reason);
          }
        }
        // Refresh staged CAD thumbnail so newly attached rasters appear in preview
        if (props.generateThumbnail) {
          for (const r of rasterEntries) {
            const liveR = findEntry(r.id);
            if (liveR) {
              liveR.status = 'thumbnail';
              liveR.progress = 85;
            }
          }
          try {
            const nextThumb = await props.generateThumbnail(outcome.detail, controller.signal);
            if (!controller.signal.aborted && gen === dialogSessionGen && nextThumb) {
              cadEntry.thumbnailDataUrl = nextThumb;
            }
          } catch {
            // Keep prior thumbnail on failure
          }
        }
      } catch (err) {
        if (controller.signal.aborted || gen !== dialogSessionGen || isAbortError(err)) break;
        const reason = err instanceof Error ? err.message : String(err);
        for (const f of files) {
          failedReasons.set(f, reason);
        }
      }
    }

    if (controller.signal.aborted || gen !== dialogSessionGen) return;

    const hasExplicitBindings =
      updatedDetails.length > 0 &&
      updatedDetails.every((detail) => detail.rasterBindings !== undefined);
    const boundNames = new Set<string>();
    if (hasExplicitBindings) {
      for (const detail of updatedDetails) {
        for (const key of Object.keys(detail.rasterBindings ?? {})) {
          boundNames.add(key.normalize('NFC').trim().toLowerCase());
        }
      }
    }

    for (const r of rasterEntries) {
      const liveR = findEntry(r.id);
      if (!liveR) continue;
      const failReason = failedReasons.get(liveR.file);
      if (failReason) {
        liveR.status = 'error';
        liveR.progress = 0;
        liveR.errorText = failReason;
      } else {
        const normName = normalizeRasterBasename(liveR.file.name);
        liveR.status = 'done';
        liveR.progress = 100;
        liveR.errorText =
          hasExplicitBindings && !boundNames.has(normName)
            ? '未被当前图纸引用（服务端已忽略）'
            : null;
      }
    }
  } finally {
    for (const r of rasterEntries) {
      if (entryControllers.get(r.id) === controller) {
        entryControllers.delete(r.id);
      }
    }
  }
}

async function appendFiles(files: File[]): Promise<void> {
  if (files.length === 0 || !props.open) return;
  const gen = dialogSessionGen;
  pendingInspectCount.value += 1;
  try {
    const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);
    if (gen !== dialogSessionGen || !props.open) return;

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
      };
      nextEntries.push(entry);
      if (!oversized) {
        newValidCadEntries.push(entry);
      }
    }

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
        ? queue.value.filter((item) => item.kind === 'raster' && item.status === 'queued')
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
      doneCadEntries.value.length > 0 &&
      props.uploadCompanionImages
    ) {
      void attachCompanionRastersToStagedCads(newValidRasterEntries, gen);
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
    discardStagedDocId(removed.detail.docId);
  }

  const remaining = queue.value.filter((item) => item.id !== id);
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
  const outcomes: ConfirmedUploadedDrawing[] = doneCadEntries.value.map((entry) => ({
    detail: entry.detail as DrawingDetailDto,
    thumbnailDataUrl: entry.thumbnailDataUrl,
  }));
  stagedDocIds.clear();
  dialogSessionGen += 1;
  pendingCadWorkIds.length = 0;
  for (const controller of entryControllers.values()) {
    controller.abort();
  }
  entryControllers.clear();
  batchTrackers.clear();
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
    title="添加图纸"
    title-id="upload-drawing-dialog-title"
    close-label="关闭添加图纸对话框"
    close-test-id="btn-close-upload-dialog"
    :close-disabled="false"
    closed-by="any"
    header-class="px-5 py-4"
    class="w-[min(576px,calc(100vw-24px))] max-h-[calc(100dvh-28px)] overflow-hidden"
    data-testid="upload-drawing-dialog"
    @close="handleCancelDialog"
  >
    <template #title-icon>
      <RiAddLine class="w-5 h-5 text-foreground shrink-0" aria-hidden="true" />
    </template>

    <div
      class="p-5 flex flex-col gap-4 overflow-y-auto min-h-0 flex-1 xcad-scroller"
      data-testid="upload-dialog-body"
    >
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
        aria-label="拖拽图纸到此处，或点击上传"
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
        <p class="m-0 text-body font-medium text-foreground">拖拽图纸到此处，或点击上传</p>
        <p class="m-0 text-control text-text-secondary">支持 DWG / DXF，最大 100 MB</p>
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
          待添加图纸：{{ cadQueueCount }}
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
        确认
      </Button>
    </div>
  </Dialog>
</template>
