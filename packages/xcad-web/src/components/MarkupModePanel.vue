<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiArrowGoBackLine,
  RiArrowGoForwardLine,
  RiArrowRightLine,
  RiArrowRightUpLine,
  RiArrowUpSLine,
  RiAwardLine,
  RiCameraLine,
  RiChatQuoteLine,
  RiCheckboxBlankCircleLine,
  RiCloudLine,
  RiCloudyLine,
  RiCornerDownRightLine,
  RiDeleteBin6Line,
  RiDeleteBinLine,
  RiEdit2Line,
  RiEyeLine,
  RiEyeOffLine,
  RiMarkPenLine,
  RiPencilLine,
  RiPentagonLine,
  RiRectangleLine,
  RiRouteLine,
  RiShape2Line,
  RiSquareLine,
  RiSubtractLine,
  RiText,
} from '@remixicon/vue';
import {
  MARKUP_SEMANTIC_COLORS,
  type AnnotationItem,
  type MarkupKind,
  type MarkupSemanticColor,
  type MarkupStatus,
  type ReviewerRole,
  type StampPresetId,
  type XCadClient,
} from '@xcad/sdk';
import { computed, ref, watch, type Component } from 'vue';
import { MARKUP_COLOR_LABELS, MARKUP_KIND_LABELS } from '../markup-overlay';
import type { SnapshotBlobLruCache } from '../snapshot-blob-cache';
import MarkupListPanel, { type MarkupListFilterState } from './MarkupListPanel.vue';
import StampPickerPopover from './StampPickerPopover.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';

interface ToolDef {
  id: MarkupKind;
  shortLabel: string;
  icon: Component;
}

const PRIMARY_TOOLS: readonly ToolDef[] = [
  { id: 'text', shortLabel: '文字', icon: RiText },
  { id: 'leader-arrow', shortLabel: '引线', icon: RiArrowRightUpLine },
  { id: 'rev-cloud-rect', shortLabel: '云线', icon: RiCloudLine },
  { id: 'line', shortLabel: '画线', icon: RiSubtractLine },
  { id: 'rect', shortLabel: '矩形', icon: RiRectangleLine },
  { id: 'freehand', shortLabel: '手绘', icon: RiPencilLine },
];

const EXTRA_TOOLS: readonly ToolDef[] = [
  { id: 'circle', shortLabel: '圆', icon: RiCheckboxBlankCircleLine },
  { id: 'ellipse', shortLabel: '椭圆', icon: RiShape2Line },
  { id: 'polygon', shortLabel: '多边形', icon: RiPentagonLine },
  { id: 'arrow', shortLabel: '箭头', icon: RiArrowRightLine },
  { id: 'polyline', shortLabel: '折线', icon: RiRouteLine },
  { id: 'leader-ortho', shortLabel: '正交引线', icon: RiCornerDownRightLine },
  { id: 'rev-cloud-poly', shortLabel: '多边云线', icon: RiCloudyLine },
  { id: 'rev-cloud-leader', shortLabel: '云线引注', icon: RiChatQuoteLine },
  { id: 'highlighter', shortLabel: '荧光笔', icon: RiMarkPenLine },
  { id: 'stamp', shortLabel: '图章', icon: RiAwardLine },
  { id: 'photo-pin', shortLabel: '现场照片', icon: RiCameraLine },
];

const COLOR_SWATCH_CLASS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: 'bg-markup-red',
  amber: 'bg-markup-amber',
  emerald: 'bg-markup-emerald',
  cyan: 'bg-markup-cyan',
  blue: 'bg-markup-blue',
  violet: 'bg-markup-violet',
};

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeKind: MarkupKind;
    activeColor: MarkupSemanticColor;
    textBordered: boolean;
    stampPickerOpen: boolean;
    stampPreset: StampPresetId;
    stampCustomTitle: string;
    stampCustomAuthor: string;
    stampCustomDate: string;
    markupsVisible: boolean;
    hasSelection: boolean;
    canDeleteSelected?: boolean | undefined;
    canUndo: boolean;
    canRedo: boolean;
    items: readonly AnnotationItem[];
    selectedId: string | null;
    reviewerRole: ReviewerRole;
    reviewerSub?: string;
    submittingReplyIds?: readonly string[];
    quickFilter?: 'all' | 'open' | 'resolved' | undefined;
    listFilters?: MarkupListFilterState | undefined;
    replyDrafts?: Record<string, string> | undefined;
    client: XCadClient;
    snapshotCache: SnapshotBlobLruCache;
    activeDocId: string | null;
    activeRevNo: number | null;
    hintText?: string | null;
    preserveCollapsedOnOpen?: boolean;
  }>(),
  {
    reviewerSub: '',
    submittingReplyIds: () => [],
    hintText: null,
    preserveCollapsedOnOpen: false,
  },
);

const emit = defineEmits<{
  close: [];
  'update:activeKind': [kind: MarkupKind];
  'update:activeColor': [color: MarkupSemanticColor];
  'update:textBordered': [value: boolean];
  'update:stampPickerOpen': [value: boolean];
  'update:stampPreset': [preset: StampPresetId];
  'update:stampCustomTitle': [value: string];
  'update:stampCustomAuthor': [value: string];
  'update:stampCustomDate': [value: string];
  toggleVisible: [];
  undo: [];
  redo: [];
  deleteSelected: [];
  requestClearAll: [];
  focus: [item: AnnotationItem];
  select: [annotationId: string];
  'update:quickFilter': [group: 'all' | 'open' | 'resolved'];
  'update:listFilters': [next: MarkupListFilterState];
  'update:replyDraft': [payload: { annotationId: string; value: string }];
  addReply: [
    payload: {
      annotationId: string;
      body: string;
      statusTransition?: MarkupStatus | null;
      onSuccess?: () => void;
      onSettled?: () => void;
    },
  ];
  transitionStatus: [payload: { annotationId: string; status: MarkupStatus }];
  reanchorSingle: [annotationId: string];
  reanchorBatchMoved: [];
  openPhotoLightbox: [payload: { item: AnnotationItem; index: number }];
}>();

const canWrite = computed(() => props.reviewerRole !== 'viewer');
const collapsed = ref(false);
const showMoreShapes = ref(EXTRA_TOOLS.some((tool) => tool.id === props.activeKind));
const localQuickFilter = ref<'all' | 'open' | 'resolved'>('all');

const quickFilter = computed<'all' | 'open' | 'resolved'>({
  get: () => props.quickFilter ?? localQuickFilter.value,
  set: (group) => {
    if (props.quickFilter !== undefined) {
      emit('update:quickFilter', group);
    } else {
      localQuickFilter.value = group;
    }
  },
});

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      if (!props.preserveCollapsedOnOpen) {
        collapsed.value = false;
      }
    } else if (props.stampPickerOpen) {
      emit('update:stampPickerOpen', false);
    }
  },
);

watch(collapsed, (isCollapsed) => {
  if (isCollapsed && props.stampPickerOpen) {
    emit('update:stampPickerOpen', false);
  }
});

watch(
  () => props.activeKind,
  (nextKind) => {
    if (EXTRA_TOOLS.some((tool) => tool.id === nextKind)) {
      showMoreShapes.value = true;
    }
  },
);

function handleSelectTool(kind: MarkupKind): void {
  emit('update:activeKind', kind);
  if (kind === 'stamp') {
    emit('update:stampPickerOpen', props.activeKind === 'stamp' ? !props.stampPickerOpen : true);
  } else if (props.stampPickerOpen) {
    emit('update:stampPickerOpen', false);
  }
}
</script>

<template>
  <FloatingPanel
    :open="open"
    title="批注模式"
    title-id="markup-mode-panel-title"
    close-label="退出批注模式"
    close-test-id="btn-markup-exit"
    placement="top-right"
    class="max-w-[348px] w-[min(348px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(348px,calc(100vw-88px))] max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-168px))] min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-222px))] min-[640px]:max-[860px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-190px)] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-198px)] max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-64px)]"
    data-testid="markup-mode-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiEdit2Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono>{{ items.length }}</Badge>
    </template>

    <template #actions>
      <IconButton
        :label="collapsed ? '展开批注面板' : '折叠批注面板'"
        :aria-expanded="!collapsed"
        data-testid="btn-markup-collapse"
        @click="collapsed = !collapsed"
      >
        <RiArrowDownSLine v-if="collapsed" class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        <RiArrowUpSLine v-else class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </template>

    <ScrollArea v-show="!collapsed" class="flex-1 flex flex-col">
    <!-- Upper Section: Drawing Tools, 6 Semantic Swatches & Utility Actions -->
    <div
      class="flex flex-col gap-2 px-3 py-2.5 border-b border-border shrink-0"
      data-testid="markup-sub-toolbar"
    >
      <!-- 6 Primary Tool Buttons -->
      <div class="grid grid-cols-3 gap-1" role="group" aria-label="主要批注工具">
        <Button
          v-for="tool in PRIMARY_TOOLS"
          :key="tool.id"
          variant="ghost"
          active-tone="focus"
          size="sm"
          :pressed="activeKind === tool.id"
          :aria-label="MARKUP_KIND_LABELS[tool.id]"
          :title="MARKUP_KIND_LABELS[tool.id]"
          class="min-h-7 px-1.5 py-0.5 gap-1 justify-center whitespace-nowrap"
          :data-testid="`markup-tool-${tool.id}`"
          @click="handleSelectTool(tool.id)"
        >
          <component :is="tool.icon" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>{{ tool.shortLabel }}</span>
        </Button>
      </div>

      <!-- Expandable Secondary CAD Shapes / Clouds / Stamp -->
      <div class="flex flex-col gap-1.5">
        <div class="flex items-center justify-between gap-2">
          <Button
            variant="subtle"
            size="sm"
            class="min-h-6 px-1.5 text-meta"
            :pressed="showMoreShapes"
            data-testid="btn-markup-more-tools"
            @click="showMoreShapes = !showMoreShapes"
          >
            {{ showMoreShapes ? '收起扩展图形与图章' : '更多图形 / 云线 / 图章' }}
          </Button>

          <Button
            v-if="activeKind === 'text'"
            variant="outline"
            size="sm"
            :pressed="textBordered"
            class="min-h-6 px-1.5 gap-1 text-meta"
            data-testid="markup-text-bordered"
            @click="emit('update:textBordered', !textBordered)"
          >
            <RiSquareLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
            <span>带框</span>
          </Button>
        </div>

        <div
          v-show="showMoreShapes"
          class="grid grid-cols-5 gap-1"
          role="group"
          aria-label="扩展批注工具"
        >
          <Button
            v-for="tool in EXTRA_TOOLS"
            :key="tool.id"
            variant="ghost"
            active-tone="focus"
            size="sm"
            :pressed="activeKind === tool.id"
            :aria-label="MARKUP_KIND_LABELS[tool.id]"
            :title="MARKUP_KIND_LABELS[tool.id]"
            class="min-w-6 min-h-7 px-1 py-0.5 justify-center"
            :data-testid="`markup-tool-${tool.id}`"
            @click="handleSelectTool(tool.id)"
          >
            <component :is="tool.icon" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          </Button>
        </div>
      </div>

      <StampPickerPopover
        :open="stampPickerOpen"
        :selected-preset="stampPreset"
        :custom-title="stampCustomTitle"
        :custom-author="stampCustomAuthor"
        :custom-date="stampCustomDate"
        @update:selected-preset="emit('update:stampPreset', $event)"
        @update:custom-title="emit('update:stampCustomTitle', $event)"
        @update:custom-author="emit('update:stampCustomAuthor', $event)"
        @update:custom-date="emit('update:stampCustomDate', $event)"
        @close="emit('update:stampPickerOpen', false)"
      />

      <!-- 6 Semantic Swatches (>= 24x24px) & Undo/Redo/Hide/Delete/Clear -->
      <div class="flex flex-wrap items-center justify-between gap-1.5 pt-1 border-t border-border-subtle">
        <div role="group" aria-label="批注语义颜色" class="inline-flex items-center gap-1">
          <button
            v-for="colorKey in MARKUP_SEMANTIC_COLORS"
            :key="colorKey"
            type="button"
            :aria-label="MARKUP_COLOR_LABELS[colorKey]"
            :title="MARKUP_COLOR_LABELS[colorKey]"
            :aria-pressed="activeColor === colorKey"
            class="inline-flex items-center justify-center min-w-6 min-h-6 rounded-sm border bg-transparent cursor-pointer transition-colors duration-150 ease-out"
            :class="
              activeColor === colorKey
                ? 'border-foreground bg-surface-hover'
                : 'border-transparent hover:border-border'
            "
            :data-testid="`markup-color-${colorKey}`"
            @click="emit('update:activeColor', colorKey)"
          >
            <span
              class="w-3.5 h-3.5 rounded-sm block"
              :class="COLOR_SWATCH_CLASS[colorKey]"
              aria-hidden="true"
            ></span>
          </button>
        </div>

        <div class="inline-flex items-center gap-0.5">
          <IconButton
            label="撤销批注操作 (Ctrl+Z)"
            :disabled="!canUndo || !canWrite"
            class="min-w-7 min-h-7"
            data-testid="btn-markup-undo"
            @click="emit('undo')"
          >
            <RiArrowGoBackLine class="w-[14px] h-[14px]" aria-hidden="true" />
          </IconButton>
          <IconButton
            label="重做批注操作 (Ctrl+Shift+Z)"
            :disabled="!canRedo || !canWrite"
            class="min-w-7 min-h-7"
            data-testid="btn-markup-redo"
            @click="emit('redo')"
          >
            <RiArrowGoForwardLine class="w-[14px] h-[14px]" aria-hidden="true" />
          </IconButton>
          <IconButton
            :label="markupsVisible ? '隐藏全部批注' : '显示全部批注'"
            :pressed="!markupsVisible"
            class="min-w-7 min-h-7"
            data-testid="btn-markup-toggle-visible"
            @click="emit('toggleVisible')"
          >
            <RiEyeLine v-if="markupsVisible" class="w-[14px] h-[14px]" aria-hidden="true" />
            <RiEyeOffLine v-else class="w-[14px] h-[14px]" aria-hidden="true" />
          </IconButton>
          <IconButton
            label="删除选中批注"
            :disabled="canDeleteSelected !== undefined ? !canDeleteSelected : (!hasSelection || !canWrite)"
            class="min-w-7 min-h-7"
            data-testid="btn-markup-delete-selected"
            @click="emit('deleteSelected')"
          >
            <RiDeleteBinLine class="w-[14px] h-[14px]" aria-hidden="true" />
          </IconButton>
          <IconButton
            label="清空当前布局全部批注"
            :disabled="items.length === 0 || !canWrite"
            class="min-w-7 min-h-7 text-status-danger"
            data-testid="btn-markup-clear-all"
            @click="emit('requestClearAll')"
          >
            <RiDeleteBin6Line class="w-[14px] h-[14px]" aria-hidden="true" />
          </IconButton>
        </div>
      </div>

      <div
        v-if="hintText"
        class="px-2 py-1 rounded-sm bg-surface-dim border border-border-subtle text-meta text-text-secondary"
        data-testid="markup-hint-pill"
      >
        {{ hintText }}
      </div>
    </div>

    <!-- Quick Workflow Filter Pills (全部 / 待处理 / 已解决) -->
    <div
      class="flex items-center gap-1 px-3 py-1.5 border-b border-border-subtle bg-surface-dim shrink-0"
      role="group"
      aria-label="批注快捷状态筛选"
    >
      <button
        type="button"
        class="flex-1 min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
        :class="
          quickFilter === 'all'
            ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
            : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
        "
        :aria-pressed="quickFilter === 'all'"
        data-testid="markup-quick-filter-all"
        @click="quickFilter = 'all'"
      >
        全部
      </button>
      <button
        type="button"
        class="flex-1 min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
        :class="
          quickFilter === 'open'
            ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
            : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
        "
        :aria-pressed="quickFilter === 'open'"
        data-testid="markup-quick-filter-open"
        @click="quickFilter = 'open'"
      >
        待处理
      </button>
      <button
        type="button"
        class="flex-1 min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
        :class="
          quickFilter === 'resolved'
            ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
            : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
        "
        :aria-pressed="quickFilter === 'resolved'"
        data-testid="markup-quick-filter-resolved"
        @click="quickFilter = 'resolved'"
      >
        已解决
      </button>
    </div>

    <!-- Lower Section: Full Collaborative Workflow List (Embedded MarkupListPanel) -->
    <MarkupListPanel
      embedded
      :open="open"
      :quick-status-group="quickFilter"
      :filters="listFilters"
      :reply-drafts="replyDrafts"
      :items="items"
      :selected-id="selectedId"
      :reviewer-role="reviewerRole"
      :reviewer-sub="reviewerSub ?? ''"
      :submitting-reply-ids="submittingReplyIds ?? []"
      :client="client"
      :snapshot-cache="snapshotCache"
      :active-doc-id="activeDocId"
      :active-rev-no="activeRevNo"
      @close="emit('close')"
      @update:quick-status-group="quickFilter = $event"
      @update:filters="emit('update:listFilters', $event)"
      @update:reply-draft="emit('update:replyDraft', $event)"
      @focus="emit('focus', $event)"
      @select="emit('select', $event)"
      @add-reply="emit('addReply', $event)"
      @transition-status="emit('transitionStatus', $event)"
      @reanchor-single="emit('reanchorSingle', $event)"
      @reanchor-batch-moved="emit('reanchorBatchMoved')"
      @open-photo-lightbox="emit('openPhotoLightbox', $event)"
    />
    </ScrollArea>
  </FloatingPanel>
</template>
