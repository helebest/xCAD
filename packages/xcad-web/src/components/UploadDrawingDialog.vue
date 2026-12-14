<script setup lang="ts">
import {
  RiCheckLine,
  RiCloseLine,
  RiErrorWarningLine,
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
  isDwfExtension,
  isSupportedCadExtension,
  partitionUploadFilesWithSniff,
} from '../file-grouping';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { Dialog } from './ui/dialog';

type UploadQueueStatus = 'queued' | 'invalid' | 'uploading' | 'done' | 'error';

interface UploadQueueEntry {
  id: string;
  file: File;
  kind: 'cad' | 'raster';
  status: UploadQueueStatus;
  invalidReason: 'size' | 'format' | 'duplicate' | null;
  errorText: string | null;
  detail: DrawingDetailDto | null;
}

export interface UploadFileOutcome {
  detail: DrawingDetailDto;
  failedCompanionFiles?: readonly File[];
  companionWarning?: string;
}

export type UploadFileHandlerResult = DrawingDetailDto | UploadFileOutcome;

const props = withDefaults(
  defineProps<{
    open: boolean;
    uploadFile: (file: File, companionRasters: File[]) => Promise<UploadFileHandlerResult>;
    initialFiles?: readonly File[];
    sourceView?: 'library' | 'workbench';
  }>(),
  {
    sourceView: 'library',
  },
);

const emit = defineEmits<{
  close: [];
  uploaded: [details: DrawingDetailDto[]];
  openUploaded: [detail: DrawingDetailDto];
  cancelUpload: [];
  consumedInitialFiles: [];
  goLibrary: [];
}>();

let entrySeq = 0;
let dialogSessionGen = 0;
let activeUploadRunSeq = 0;
let activeBatchCompleted: DrawingDetailDto[] = [];
const fileInputRef = ref<HTMLInputElement | null>(null);
const queue = ref<UploadQueueEntry[]>([]);
const isDragging = ref<boolean>(false);
const isUploading = ref<boolean>(false);
const pendingInspectCount = ref<number>(0);

const validCadEntries = computed(() =>
  queue.value.filter((item) => item.kind === 'cad' && item.status === 'queued'),
);

const uploadedDetails = computed<DrawingDetailDto[]>(() =>
  queue.value
    .filter((item) => item.kind === 'cad' && item.status === 'done' && item.detail !== null)
    .map((item) => item.detail as DrawingDetailDto),
);

const canStartUpload = computed(
  () => !isUploading.value && pendingInspectCount.value === 0 && validCadEntries.value.length > 0,
);

const doneCount = computed(() => uploadedDetails.value.length);

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen) {
      dialogSessionGen += 1;
      activeUploadRunSeq += 1;
      activeBatchCompleted = [];
      queue.value = [];
      isDragging.value = false;
      isUploading.value = false;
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
  dialogSessionGen += 1;
  activeUploadRunSeq += 1;
});

function normalizeRasterBasename(name: string): string {
  return name.replace(/^.*[/\\]/, '').normalize('NFC').trim().toLowerCase();
}

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

async function appendFiles(files: File[]): Promise<void> {
  if (files.length === 0 || !props.open) return;
  const gen = dialogSessionGen;
  pendingInspectCount.value += 1;
  try {
    const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);
    if (gen !== dialogSessionGen || !props.open) return;

    const nextEntries: UploadQueueEntry[] = [];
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
          invalidReason: 'format',
          errorText: isDwfExtension(file)
            ? 'DWF 格式待实现，请上传 DWG / DXF / DWS / DWT'
            : '不支持的文件格式',
          detail: null,
        });
        continue;
      }

      const oversized = file.size > MAX_CAD_UPLOAD_BYTES;
      nextEntries.push({
        id: `upload-${++entrySeq}`,
        file,
        kind: 'cad',
        status: oversized ? 'invalid' : 'queued',
        invalidReason: oversized ? 'size' : null,
        errorText: oversized ? '超过 100 MB 大小限制' : null,
        detail: null,
      });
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
          invalidReason: 'size',
          errorText: '超过 32 MB 配图大小限制',
          detail: null,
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
          invalidReason: 'duplicate',
          errorText: '存在同名配图冲突，请仅保留一份',
          detail: null,
        });
        continue;
      }
      existingQueuedBasenames.add(normName);
      nextEntries.push({
        id: `upload-${++entrySeq}`,
        file,
        kind: 'raster',
        status: 'queued',
        invalidReason: null,
        errorText: null,
        detail: null,
      });
    }

    queue.value = [...queue.value, ...nextEntries];
  } finally {
    if (gen === dialogSessionGen) {
      pendingInspectCount.value = Math.max(0, pendingInspectCount.value - 1);
    }
  }
}

function handleBrowseClick(): void {
  if (isUploading.value) return;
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
  if (!isUploading.value) {
    isDragging.value = true;
  }
}

function handleDropzoneDragLeave(event: DragEvent): void {
  event.stopPropagation();
  isDragging.value = false;
}

function handleDropzoneDrop(event: DragEvent): void {
  event.preventDefault();
  event.stopPropagation();
  isDragging.value = false;
  if (isUploading.value) return;
  const files = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
  if (files.length > 0) {
    void appendFiles(files);
  }
}

function removeEntry(id: string): void {
  if (isUploading.value) return;
  const removed = queue.value.find((item) => item.id === id);
  const remaining = queue.value.filter((item) => item.id !== id);
  if (removed && removed.kind === 'raster' && removed.status === 'queued') {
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
}

function handleCancelActiveUpload(): void {
  if (!isUploading.value) return;
  activeUploadRunSeq += 1;
  for (const entry of queue.value) {
    if (entry.status === 'uploading') {
      entry.status = 'error';
      entry.errorText = '已取消上传';
    }
  }
  if (activeBatchCompleted.length > 0) {
    const partial = [...activeBatchCompleted];
    activeBatchCompleted = [];
    emit('uploaded', partial);
  }
  isUploading.value = false;
  emit('cancelUpload');
}

async function handleStartUpload(): Promise<void> {
  if (!canStartUpload.value) return;
  const gen = dialogSessionGen;
  const runSeq = ++activeUploadRunSeq;
  isUploading.value = true;
  const submittedCadEntries = queue.value.filter(
    (item) => item.kind === 'cad' && item.status === 'queued',
  );
  // Only newly queued rasters belong to this submission; completed rasters from prior batches are never resubmitted.
  const submittedRasterEntries = queue.value.filter(
    (item) => item.kind === 'raster' && item.status === 'queued',
  );
  const submittedRasterIds = new Set(submittedRasterEntries.map((item) => item.id));
  const companions = submittedRasterEntries.map((item) => item.file);
  const completed: DrawingDetailDto[] = [];
  activeBatchCompleted = completed;
  const failedRasterReasons = new Map<File, string>();
  let anyCadFailed = false;

  try {
    for (const entry of submittedCadEntries) {
      if (gen !== dialogSessionGen || runSeq !== activeUploadRunSeq) break;
      entry.status = 'uploading';
      entry.errorText = null;
      try {
        const rawResult = await props.uploadFile(entry.file, companions);
        if (gen !== dialogSessionGen) break;
        const outcome: UploadFileOutcome =
          'detail' in rawResult ? rawResult : { detail: rawResult };
        entry.status = 'done';
        entry.detail = outcome.detail;
        entry.errorText = outcome.companionWarning ?? null;
        if (runSeq !== activeUploadRunSeq) {
          // Reconcile an already-committed server drawing without starting any remaining queued
          // entries. Only retire/error shared rasters when every CAD in this batch completed;
          // otherwise leave rasters queued so submitting remaining CADs still includes them.
          const allBatchCadDone = submittedCadEntries.every((c) => c.status === 'done');
          if (allBatchCadDone) {
            const skippedFiles = new Set<File>(outcome.failedCompanionFiles ?? []);
            const hasExplicitBindings = outcome.detail.rasterBindings !== undefined;
            const boundNames = new Set(
              Object.keys(outcome.detail.rasterBindings ?? {}).map((k) =>
                k.normalize('NFC').trim().toLowerCase(),
              ),
            );
            for (const qItem of queue.value) {
              if (!submittedRasterIds.has(qItem.id) || qItem.status !== 'queued') continue;
              if (skippedFiles.has(qItem.file)) {
                qItem.status = 'error';
                qItem.errorText = outcome.companionWarning ?? '关联配图上传已取消';
                continue;
              }
              const normName = normalizeRasterBasename(qItem.file.name);
              qItem.status = 'done';
              qItem.errorText =
                hasExplicitBindings && !boundNames.has(normName)
                  ? '未被当前图纸引用（服务端已忽略）'
                  : null;
            }
          }
          emit('uploaded', [outcome.detail]);
          break;
        }
        completed.push(outcome.detail);
        if (outcome.failedCompanionFiles && outcome.failedCompanionFiles.length > 0) {
          const reason = outcome.companionWarning ?? '关联配图上传失败，请稍后补传';
          for (const failedFile of outcome.failedCompanionFiles) {
            failedRasterReasons.set(failedFile, reason);
          }
        }
      } catch (err) {
        if (gen !== dialogSessionGen || runSeq !== activeUploadRunSeq) break;
        anyCadFailed = true;
        entry.status = 'error';
        entry.errorText = err instanceof Error ? err.message : String(err);
      }
    }

    if (gen === dialogSessionGen && runSeq === activeUploadRunSeq && completed.length > 0) {
      const hasExplicitRasterBindings =
        !anyCadFailed && completed.every((detail) => detail.rasterBindings !== undefined);
      const boundRasterBasenames = new Set<string>();
      if (hasExplicitRasterBindings) {
        for (const detail of completed) {
          for (const key of Object.keys(detail.rasterBindings ?? {})) {
            boundRasterBasenames.add(key.normalize('NFC').trim().toLowerCase());
          }
        }
      }

      for (const entry of queue.value) {
        if (!submittedRasterIds.has(entry.id) || entry.status !== 'queued') continue;
        const failReason = failedRasterReasons.get(entry.file);
        if (failReason) {
          entry.status = 'error';
          entry.errorText = failReason;
        } else if (!anyCadFailed) {
          // Only retire rasters as done when every CAD file in the batch succeeded;
          // if any CAD file failed, keep non-errored rasters queued for retry/replacement.
          const normName = normalizeRasterBasename(entry.file.name);
          entry.status = 'done';
          entry.errorText =
            hasExplicitRasterBindings && !boundRasterBasenames.has(normName)
              ? '未被当前图纸引用（服务端已忽略）'
              : null;
        }
      }
      activeBatchCompleted = [];
      emit('uploaded', completed);
    }
  } finally {
    if (gen === dialogSessionGen && runSeq === activeUploadRunSeq) {
      activeBatchCompleted = [];
      isUploading.value = false;
    }
  }
}

function handleRequestClose(): void {
  if (isUploading.value) return;
  emit('close');
}

function handleOpenFirstUploaded(): void {
  const first = uploadedDetails.value[0];
  if (!first) return;
  emit('openUploaded', first);
  emit('close');
}

function handleGoLibrary(): void {
  if (isUploading.value) return;
  emit('goLibrary');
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
    :close-disabled="isUploading"
    :closed-by="isUploading ? 'none' : 'any'"
    class="w-[min(560px,calc(100vw-24px))]"
    data-testid="upload-drawing-dialog"
    @close="handleRequestClose"
  >
    <div class="flex flex-col gap-4 p-4">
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
        class="flex flex-col items-center justify-center gap-2 px-4 py-6 border border-dashed rounded-md text-center transition-colors duration-150 ease-out cursor-pointer"
        :class="
          isDragging
            ? 'bg-focus-accent-surface border-focus-accent-border'
            : 'bg-surface-dim border-border hover:border-outline'
        "
        role="button"
        tabindex="0"
        aria-label="点击选择或拖入 CAD 图纸文件"
        data-testid="upload-dropzone"
        @click="handleBrowseClick"
        @keydown.enter.prevent="handleBrowseClick"
        @keydown.space.prevent="handleBrowseClick"
        @dragover="handleDropzoneDragOver"
        @dragleave="handleDropzoneDragLeave"
        @drop="handleDropzoneDrop"
      >
        <RiUploadCloud2Line class="w-7 h-7 text-text-secondary" aria-hidden="true" />
        <p class="m-0 text-body font-medium text-foreground">
          点击选择或将 CAD 图纸拖拽至此区域
        </p>
        <p class="m-0 text-meta text-text-secondary">
          支持 DWG、DXF、DWS、DWT（DWF 待实现）及关联光栅配图（PNG/JPG/BMP/GIF），单图纸上限 100 MB、单配图上限 32 MB
        </p>
      </div>

      <!-- Disabled unimplemented review workflow metadata fields -->
      <div class="grid grid-cols-2 gap-3 max-[480px]:grid-cols-1">
        <label class="flex flex-col gap-1">
          <span class="text-meta text-text-secondary">初始审核状态</span>
          <select
            disabled
            title="待实现：需后端审阅任务元数据接口支持"
            class="h-8 px-2.5 bg-surface-dim border border-border-subtle rounded-sm text-control text-text-muted opacity-60 cursor-not-allowed"
            data-testid="upload-initial-status-select"
          >
            <option value="">待实现</option>
          </select>
        </label>
        <label class="flex flex-col gap-1">
          <span class="text-meta text-text-secondary">指派审核人</span>
          <select
            disabled
            title="待实现：需后端审阅任务元数据接口支持"
            class="h-8 px-2.5 bg-surface-dim border border-border-subtle rounded-sm text-control text-text-muted opacity-60 cursor-not-allowed"
            data-testid="upload-assignee-select"
          >
            <option value="">待实现</option>
          </select>
        </label>
      </div>

      <!-- File queue -->
      <div
        v-if="queue.length > 0"
        class="flex flex-col border border-border rounded-md bg-surface overflow-hidden max-h-[220px] overflow-y-auto xcad-scroller divide-y divide-border-subtle"
        data-testid="upload-file-queue"
      >
        <div
          v-for="entry in queue"
          :key="entry.id"
          class="flex items-center justify-between gap-2 px-3 py-2"
        >
          <div class="flex items-center gap-2 min-w-0 flex-1">
            <RiImageAddLine
              v-if="entry.kind === 'raster'"
              class="w-4 h-4 text-text-secondary shrink-0"
              aria-hidden="true"
            />
            <RiFileTextLine
              v-else
              class="w-4 h-4 text-text-secondary shrink-0"
              aria-hidden="true"
            />
            <div class="flex flex-col min-w-0 flex-1">
              <span class="text-control text-foreground truncate" :title="entry.file.name">
                {{ entry.file.name }}
              </span>
              <span class="text-meta font-mono tabular-nums text-text-muted">
                {{ formatFileSize(entry.file.size) }}
                <template v-if="entry.kind === 'raster'"> · 关联配图</template>
                <template v-if="entry.errorText">
                  ·
                  <span
                    :class="entry.status === 'done' ? 'text-status-warning' : 'text-status-danger'"
                  >
                    {{ entry.errorText }}
                  </span>
                </template>
              </span>
            </div>
          </div>

          <div class="flex items-center gap-1.5 shrink-0">
            <Badge v-if="entry.status === 'queued'">待上传</Badge>
            <Badge v-else-if="entry.status === 'uploading'" variant="accent">上传中…</Badge>
            <span
              v-else-if="entry.status === 'done'"
              class="inline-flex items-center gap-1 text-meta text-status-success"
            >
              <RiCheckLine class="w-[14px] h-[14px]" aria-hidden="true" />
              <span>已完成</span>
            </span>
            <span
              v-else
              class="inline-flex items-center gap-1 text-meta text-status-danger"
            >
              <RiErrorWarningLine class="w-[14px] h-[14px]" aria-hidden="true" />
              <span>
                {{
                  entry.status === 'invalid'
                    ? entry.invalidReason === 'duplicate'
                      ? '冲突'
                      : entry.invalidReason === 'format'
                        ? '不支持'
                        : '超限'
                    : '失败'
                }}
              </span>
            </span>

            <IconButton
              v-if="!isUploading && entry.status !== 'done'"
              :label="`移除 ${entry.file.name}`"
              class="min-w-6 min-h-6"
              @click="removeEntry(entry.id)"
            >
              <RiCloseLine class="w-[14px] h-[14px]" aria-hidden="true" />
            </IconButton>
          </div>
        </div>
      </div>

      <!-- Footer actions -->
      <div class="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-border-subtle">
        <span class="text-meta text-text-secondary font-mono tabular-nums">
          <template v-if="pendingInspectCount > 0">正在校验文件格式…</template>
          <template v-else-if="validCadEntries.length > 0 && doneCount > 0">
            已完成 {{ doneCount }} 份，另有 {{ validCadEntries.length }} 份待上传
          </template>
          <template v-else-if="doneCount > 0">已完成 {{ doneCount }} 份图纸上传</template>
          <template v-else-if="validCadEntries.length > 0">
            已就绪 {{ validCadEntries.length }} 份图纸
          </template>
          <template v-else>请选择至少 1 份有效 CAD 图纸</template>
        </span>

        <div class="flex flex-wrap items-center gap-2">
          <template v-if="doneCount > 0 && !isUploading && validCadEntries.length === 0">
            <Button
              v-if="sourceView === 'workbench'"
              variant="outline"
              size="md"
              data-testid="btn-go-library"
              @click="handleGoLibrary"
            >
              前往图纸库
            </Button>
            <Button
              v-else
              variant="outline"
              size="md"
              data-testid="btn-stay-in-library"
              @click="handleRequestClose"
            >
              留在图纸库
            </Button>
            <Button
              variant="primary"
              size="md"
              data-testid="btn-open-first-uploaded"
              @click="handleOpenFirstUploaded"
            >
              {{ sourceView === 'workbench' ? '立即打开审阅' : '打开首张图纸进入审阅台' }}
            </Button>
          </template>
          <template v-else>
            <Button
              v-if="doneCount > 0 && !isUploading && sourceView === 'workbench'"
              variant="outline"
              size="md"
              data-testid="btn-go-library"
              @click="handleGoLibrary"
            >
              前往图纸库
            </Button>
            <Button
              v-else-if="doneCount > 0 && !isUploading"
              variant="outline"
              size="md"
              data-testid="btn-stay-in-library"
              @click="handleRequestClose"
            >
              留在图纸库
            </Button>
            <Button
              v-else
              variant="outline"
              size="md"
              data-testid="btn-cancel-upload"
              @click="isUploading ? handleCancelActiveUpload() : handleRequestClose()"
            >
              {{ isUploading ? '取消上传' : '取消' }}
            </Button>
            <Button
              variant="primary"
              size="md"
              :disabled="!canStartUpload"
              data-testid="btn-confirm-upload"
              @click="handleStartUpload"
            >
              {{ isUploading ? '上传解析中…' : '开始上传' }}
            </Button>
          </template>
        </div>
      </div>
    </div>
  </Dialog>
</template>
