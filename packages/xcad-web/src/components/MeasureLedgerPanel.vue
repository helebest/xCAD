<script setup lang="ts">
import {
  RiCheckLine,
  RiDeleteBinLine,
  RiDownload2Line,
  RiFileCopyLine,
  RiRulerLine,
} from '@remixicon/vue';
import type { EvaluatedMeasurement } from '@xcad/sdk';
import { onUnmounted, ref } from 'vue';
import {
  MEASURE_TOOL_LABELS,
  formatEvaluatedPrimary,
  formatEvaluatedSecondary,
  formatMeasureSpaceBadge,
} from '../measure-overlay';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';

defineProps<{
  open: boolean;
  items: readonly EvaluatedMeasurement[];
  selectedId: string | null;
}>();

const emit = defineEmits<{
  close: [];
  focus: [item: EvaluatedMeasurement];
  copy: [item: EvaluatedMeasurement];
  remove: [id: string];
  clear: [];
  exportCsv: [];
}>();

const copiedId = ref<string | null>(null);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

async function handleCopy(item: EvaluatedMeasurement): Promise<void> {
  emit('copy', item);
  if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) {
    return;
  }
  try {
    await navigator.clipboard.writeText(formatEvaluatedPrimary(item));
    copiedId.value = item.record.id;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedId.value = null;
      copiedTimer = null;
    }, 1200);
  } catch {
    copiedId.value = null;
  }
}

onUnmounted(() => {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});
</script>

<template>
  <FloatingPanel
    :open="open"
    title="测量台账"
    title-id="measure-ledger-title"
    close-label="关闭测量台账"
    close-test-id="measure-ledger-close"
    placement="top-right"
    data-testid="measure-ledger-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiRulerLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono data-testid="measure-ledger-count">
        {{ items.length }}
      </Badge>
    </template>

    <template #actions>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6 gap-1"
        :disabled="items.length === 0"
        aria-label="导出测量台账 CSV"
        data-testid="btn-measure-export-csv"
        @click="emit('exportCsv')"
      >
        <RiDownload2Line class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
        <span>CSV</span>
      </Button>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        :disabled="items.length === 0"
        data-testid="btn-measure-clear-all"
        @click="emit('clear')"
      >
        清空
      </Button>
    </template>

    <div
      v-if="items.length === 0"
      class="px-3 py-6 text-center text-body text-text-secondary"
      data-testid="measure-ledger-empty"
    >
      暂无测量记录，请在画布拾取特征点或闭合区域
    </div>

    <ScrollArea v-else class="flex-1">
      <ul class="m-0 p-0 list-none divide-y divide-border" role="list">
        <li
          v-for="(item, index) in items"
          :key="item.record.id"
          class="flex flex-col gap-1 px-3 py-2 cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover"
          :class="item.record.id === selectedId ? 'bg-surface-hover' : ''"
          :data-testid="`measure-ledger-item-${item.record.id}`"
          @click="emit('focus', item)"
        >
          <div class="flex items-center justify-between gap-1.5">
            <div class="flex items-center gap-1.5 min-w-0">
              <span class="font-mono text-meta text-text-secondary tabular-nums shrink-0">
                {{ index + 1 }}.
              </span>
              <Badge>{{ MEASURE_TOOL_LABELS[item.record.kind] }}</Badge>
              <span class="text-meta text-text-secondary truncate">
                {{ formatMeasureSpaceBadge(item.record.space) }}
              </span>
            </div>

            <div class="flex items-center gap-0.5 shrink-0">
              <IconButton
                :label="copiedId === item.record.id ? '已复制读数' : '复制测量读数'"
                variant="subtle"
                class="min-w-[24px] min-h-[24px]"
                :data-testid="`btn-measure-copy-${item.record.id}`"
                @click.stop="handleCopy(item)"
              >
                <RiCheckLine
                  v-if="copiedId === item.record.id"
                  class="w-[14px] h-[14px] text-status-success shrink-0"
                  aria-hidden="true"
                />
                <RiFileCopyLine
                  v-else
                  class="w-[14px] h-[14px] shrink-0"
                  aria-hidden="true"
                />
              </IconButton>
              <IconButton
                label="删除该条测量记录"
                variant="subtle"
                class="min-w-[24px] min-h-[24px]"
                :data-testid="`btn-measure-delete-${item.record.id}`"
                @click.stop="emit('remove', item.record.id)"
              >
                <RiDeleteBinLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
              </IconButton>
            </div>
          </div>

          <div class="font-mono text-body font-medium text-foreground tabular-nums break-all">
            {{ formatEvaluatedPrimary(item) }}
          </div>

          <div
            v-if="formatEvaluatedSecondary(item)"
            class="font-mono text-meta text-text-secondary tabular-nums break-all"
          >
            {{ formatEvaluatedSecondary(item) }}
          </div>

          <div
            v-if="
              item.isTilted3dProjection ||
              (item.record.kind === 'area' && item.record.isSelfIntersecting)
            "
            class="flex flex-wrap items-center gap-1 pt-0.5"
          >
            <span
              v-if="item.isTilted3dProjection"
              class="px-1 py-0 rounded-sm bg-background border border-border text-meta text-status-warning"
            >
              三维斜视口（投影尺寸）
            </span>
            <span
              v-if="item.record.kind === 'area' && item.record.isSelfIntersecting"
              class="px-1 py-0 rounded-sm bg-background border border-border text-meta text-status-warning"
            >
              自交净面积
            </span>
          </div>
        </li>
      </ul>
    </ScrollArea>
  </FloatingPanel>
</template>
