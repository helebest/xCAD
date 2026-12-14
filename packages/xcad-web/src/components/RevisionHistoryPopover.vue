<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiCheckLine,
  RiContrast2Line,
  RiHistoryLine,
  RiUpload2Line,
} from '@remixicon/vue';
import type { RevisionSummaryDto } from '@xcad/sdk';
import { computed } from 'vue';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Popover } from './ui/popover';

const props = defineProps<{
  open: boolean;
  revisions: readonly RevisionSummaryDto[];
  activeRevId: string | null;
  activeRevNo: number | null;
  canWrite: boolean;
  loading?: boolean;
  compact?: boolean;
}>();

const emit = defineEmits<{
  'update:open': [value: boolean];
  selectRevision: [rev: RevisionSummaryDto];
  uploadRevision: [];
  compareWithPrevious: [prevRev: RevisionSummaryDto];
}>();

const previousRevision = computed<RevisionSummaryDto | null>(() => {
  if (props.revisions.length < 2) return null;
  const sortedDesc = [...props.revisions].sort((a, b) => b.revNo - a.revNo);
  const currentIdx = sortedDesc.findIndex((r) => r.revId === props.activeRevId);
  if (currentIdx >= 0 && currentIdx + 1 < sortedDesc.length) {
    return sortedDesc[currentIdx + 1] ?? null;
  }
  // If currently viewing oldest V1, compare against latest revision
  if (currentIdx === sortedDesc.length - 1) {
    return sortedDesc[0] ?? null;
  }
  return sortedDesc[1] ?? null;
});

function formatRevTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  try {
    return new Date(ms).toLocaleTimeString('zh-CN', {
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
  } catch {
    return '';
  }
}
</script>

<template>
  <Popover
    :open="open"
    align="start"
    side="bottom"
    content-class="w-[256px] p-0"
    @update:open="emit('update:open', $event)"
  >
    <template #trigger>
      <Button
        :variant="compact ? 'ghost' : 'capsule'"
        :active-tone="compact ? 'neutral' : 'accent'"
        :size="compact ? 'sm' : 'md'"
        :aria-expanded="open"
        aria-label="图纸历史版本"
        :class="
          compact
            ? 'h-7 min-h-7 px-2 py-0 gap-1 rounded-sm border border-border bg-surface-container text-foreground hover:bg-surface-hover leading-none'
            : 'h-8 min-h-8 px-2.5 py-0 gap-1.5 leading-none'
        "
        data-testid="btn-revision-history"
      >
        <RiHistoryLine
          v-if="!compact"
          class="w-[15px] h-[15px] shrink-0"
          aria-hidden="true"
        />
        <Badge
          mono
          :class="compact ? 'text-control leading-none text-foreground' : 'leading-none'"
          data-testid="active-revision-badge"
        >
          V{{ activeRevNo ?? 1 }}
        </Badge>
        <RiArrowDownSLine
          v-if="compact"
          class="w-3 h-3 shrink-0 text-text-secondary"
          aria-hidden="true"
        />
      </Button>
    </template>

    <div class="flex flex-col divide-y divide-border" data-testid="revision-history-popover">
      <div class="px-3 py-2 flex items-center justify-between gap-2">
        <span class="text-section font-medium text-foreground">版本历史</span>
        <Badge mono>{{ revisions.length }} 版</Badge>
      </div>

      <div class="max-h-[220px] overflow-y-auto xcad-scroller divide-y divide-border">
        <div
          v-if="loading && revisions.length === 0"
          class="px-3 py-4 text-center text-meta text-text-secondary"
        >
          加载版本列表中...
        </div>
        <button
          v-for="rev in revisions"
          :key="rev.revId"
          type="button"
          class="w-full flex items-center justify-between gap-2 px-3 py-2 border-0 text-left cursor-pointer transition-colors duration-150 ease-out"
          :class="
            rev.revId === activeRevId
              ? 'bg-surface-hover text-foreground font-medium'
              : 'bg-transparent text-foreground hover:bg-surface-hover'
          "
          :data-testid="`revision-item-v${rev.revNo}`"
          @click="
            emit('selectRevision', rev);
            emit('update:open', false);
          "
        >
          <span class="flex items-center gap-2 min-w-0">
            <Badge mono>V{{ rev.revNo }}</Badge>
            <span class="text-meta text-text-secondary font-mono truncate">
              {{ rev.sourceFormat }} · {{ formatRevTime(rev.createdAtMs) }}
            </span>
          </span>
          <RiCheckLine
            v-if="rev.revId === activeRevId"
            class="w-3.5 h-3.5 text-foreground shrink-0"
            aria-hidden="true"
          />
        </button>
      </div>

      <div class="px-3 py-2 flex flex-col gap-1.5">
        <Button
          v-if="previousRevision"
          variant="primary"
          size="sm"
          class="w-full justify-center gap-1.5"
          data-testid="btn-compare-prev-revision"
          @click="
            emit('compareWithPrevious', previousRevision);
            emit('update:open', false);
          "
        >
          <RiContrast2Line class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span>与 V{{ previousRevision.revNo }} 对比</span>
        </Button>

        <Button
          v-if="canWrite"
          variant="outline"
          size="sm"
          class="w-full justify-center gap-1.5"
          data-testid="btn-popover-upload-revision"
          @click="
            emit('update:open', false);
            emit('uploadRevision');
          "
        >
          <RiUpload2Line class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span>上传新版本 (V{{ (revisions[0]?.revNo ?? activeRevNo ?? 1) + 1 }}+)</span>
        </Button>
      </div>
    </div>
  </Popover>
</template>
