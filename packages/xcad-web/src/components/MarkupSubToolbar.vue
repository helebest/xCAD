<script setup lang="ts">
import {
  RiArrowGoBackLine,
  RiArrowGoForwardLine,
  RiArrowRightLine,
  RiArrowRightUpLine,
  RiAwardLine,
  RiCameraLine,
  RiChat3Line,
  RiChatQuoteLine,
  RiCheckboxBlankCircleLine,
  RiCloseLine,
  RiCloudLine,
  RiCloudyLine,
  RiCornerDownRightLine,
  RiDeleteBin6Line,
  RiDeleteBinLine,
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
  type MarkupKind,
  type MarkupSemanticColor,
  type ReviewerRole,
  type StampPresetId,
} from '@xcad/sdk';
import { computed, type Component } from 'vue';
import { MARKUP_COLOR_LABELS, MARKUP_KIND_LABELS } from '../markup-overlay';
import StampPickerPopover from './StampPickerPopover.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

interface ToolDef {
  id: MarkupKind;
  icon: Component;
  group: 'text' | 'cloud' | 'shape' | 'draw' | 'stamp';
}

const TOOL_GROUPS: readonly (readonly ToolDef[])[] = [
  [
    { id: 'text', icon: RiText, group: 'text' },
    { id: 'leader-arrow', icon: RiArrowRightUpLine, group: 'text' },
    { id: 'leader-ortho', icon: RiCornerDownRightLine, group: 'text' },
  ],
  [
    { id: 'rev-cloud-rect', icon: RiCloudLine, group: 'cloud' },
    { id: 'rev-cloud-poly', icon: RiCloudyLine, group: 'cloud' },
    { id: 'rev-cloud-leader', icon: RiChatQuoteLine, group: 'cloud' },
  ],
  [
    { id: 'line', icon: RiSubtractLine, group: 'shape' },
    { id: 'arrow', icon: RiArrowRightLine, group: 'shape' },
    { id: 'polyline', icon: RiRouteLine, group: 'shape' },
    { id: 'rect', icon: RiRectangleLine, group: 'shape' },
    { id: 'circle', icon: RiCheckboxBlankCircleLine, group: 'shape' },
    { id: 'ellipse', icon: RiShape2Line, group: 'shape' },
    { id: 'polygon', icon: RiPentagonLine, group: 'shape' },
  ],
  [
    { id: 'highlighter', icon: RiMarkPenLine, group: 'draw' },
    { id: 'freehand', icon: RiPencilLine, group: 'draw' },
    { id: 'stamp', icon: RiAwardLine, group: 'stamp' },
    { id: 'photo-pin', icon: RiCameraLine, group: 'stamp' },
  ],
];

const COLOR_SWATCH_CLASS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: 'bg-markup-red',
  amber: 'bg-markup-amber',
  emerald: 'bg-markup-emerald',
  cyan: 'bg-markup-cyan',
  blue: 'bg-markup-blue',
  violet: 'bg-markup-violet',
};

const props = defineProps<{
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
  canDeleteSelected?: boolean;
  canUndo: boolean;
  canRedo: boolean;
  markupCount: number;
  reviewerRole: ReviewerRole;
  listOpen?: boolean;
  rightPanelOpen?: boolean;
  hintText?: string | null;
}>();

const emit = defineEmits<{
  'update:activeKind': [kind: MarkupKind];
  'update:activeColor': [color: MarkupSemanticColor];
  'update:textBordered': [value: boolean];
  'update:stampPickerOpen': [value: boolean];
  'update:stampPreset': [preset: StampPresetId];
  'update:stampCustomTitle': [value: string];
  'update:stampCustomAuthor': [value: string];
  'update:stampCustomDate': [value: string];
  toggleVisible: [];
  toggleList: [];
  undo: [];
  redo: [];
  deleteSelected: [];
  requestClearAll: [];
  exit: [];
}>();

const canWrite = computed(() => props.reviewerRole !== 'viewer');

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
  <div
    class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[24] flex flex-col items-center gap-1.5 w-max max-w-[calc(100vw-24px)] pointer-events-none transition-[left] duration-150 ease-out"
    :class="rightPanelOpen ? 'lg:left-[calc(50%-156px)] lg:max-w-[calc(100vw-340px)]' : ''"
    data-testid="markup-sub-toolbar-wrapper"
  >
    <FloatingToolbar
      label="批注工具子栏"
      class="flex-nowrap overflow-x-auto max-w-full xcad-rail-scroller"
      data-testid="markup-sub-toolbar"
    >
      <template v-for="(group, groupIdx) in TOOL_GROUPS" :key="groupIdx">
        <ToolbarSeparator v-if="groupIdx > 0" />
        <div role="group" class="inline-flex items-center gap-0.5 shrink-0">
          <Button
            v-for="tool in group"
            :key="tool.id"
            variant="ghost"
            size="sm"
            :pressed="activeKind === tool.id"
            :aria-label="MARKUP_KIND_LABELS[tool.id]"
            :title="MARKUP_KIND_LABELS[tool.id]"
            class="min-w-6 min-h-6 px-1 py-0.5 whitespace-nowrap shrink-0"
            :data-testid="`markup-tool-${tool.id}`"
            @click="handleSelectTool(tool.id)"
          >
            <component :is="tool.icon" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          </Button>
        </div>
      </template>

      <template v-if="activeKind === 'text'">
        <ToolbarSeparator />
        <Button
          variant="ghost"
          size="sm"
          :pressed="textBordered"
          class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
          data-testid="markup-text-bordered"
          @click="emit('update:textBordered', !textBordered)"
        >
          <RiSquareLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>带框</span>
        </Button>
      </template>

      <ToolbarSeparator />

      <div role="group" aria-label="批注语义颜色" class="inline-flex items-center gap-1 px-1 shrink-0">
        <button
          v-for="colorKey in MARKUP_SEMANTIC_COLORS"
          :key="colorKey"
          type="button"
          :aria-label="MARKUP_COLOR_LABELS[colorKey]"
          :title="MARKUP_COLOR_LABELS[colorKey]"
          :aria-pressed="activeColor === colorKey"
          class="inline-flex items-center justify-center min-w-6 min-h-6 rounded-sm border bg-transparent cursor-pointer transition-colors duration-150 ease-out"
          :class="activeColor === colorKey ? 'border-foreground bg-surface-hover' : 'border-transparent hover:border-border'"
          :data-testid="`markup-color-${colorKey}`"
          @click="emit('update:activeColor', colorKey)"
        >
          <span class="w-3 h-3 rounded-sm block" :class="COLOR_SWATCH_CLASS[colorKey]" aria-hidden="true"></span>
        </button>
      </div>

      <ToolbarSeparator />

      <IconButton
        label="撤销批注操作 (Ctrl+Z)"
        :disabled="!canUndo || !canWrite"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-markup-undo"
        @click="emit('undo')"
      >
        <RiArrowGoBackLine class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>

      <IconButton
        label="重做批注操作 (Ctrl+Shift+Z)"
        :disabled="!canRedo || !canWrite"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-markup-redo"
        @click="emit('redo')"
      >
        <RiArrowGoForwardLine class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>

      <Button
        variant="ghost"
        size="sm"
        :pressed="!markupsVisible"
        class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
        :aria-label="markupsVisible ? '隐藏全部批注' : '显示全部批注'"
        data-testid="btn-markup-toggle-visible"
        @click="emit('toggleVisible')"
      >
        <RiEyeLine v-if="markupsVisible" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <RiEyeOffLine v-else class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
      </Button>

      <Button
        variant="ghost"
        size="sm"
        :pressed="Boolean(listOpen)"
        :aria-expanded="Boolean(listOpen)"
        aria-label="批注列表"
        class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
        data-testid="btn-markup-list"
        @click="emit('toggleList')"
      >
        <RiChat3Line class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span class="max-[640px]:hidden">批注列表</span>
        <Badge mono>{{ markupCount }}</Badge>
      </Button>

      <IconButton
        label="删除选中批注"
        :disabled="canDeleteSelected !== undefined ? !canDeleteSelected : (!hasSelection || !canWrite)"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-markup-delete-selected"
        @click="emit('deleteSelected')"
      >
        <RiDeleteBinLine class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>

      <IconButton
        label="清空当前布局全部批注"
        :disabled="markupCount === 0"
        class="min-w-7 min-h-7 shrink-0 text-status-danger"
        data-testid="btn-markup-clear-all"
        @click="emit('requestClearAll')"
      >
        <RiDeleteBin6Line class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>

      <ToolbarSeparator />

      <IconButton
        label="退出批注模式"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-markup-exit"
        @click="emit('exit')"
      >
        <RiCloseLine class="w-[15px] h-[15px]" aria-hidden="true" />
      </IconButton>
    </FloatingToolbar>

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

    <div
      v-if="hintText"
      class="pointer-events-none px-2.5 py-1 rounded-sm bg-surface-elevated border border-border shadow-capsule text-meta text-text-secondary whitespace-nowrap"
      data-testid="markup-hint-pill"
    >
      {{ hintText }}
    </div>
  </div>
</template>
