<script setup lang="ts">
import {
  RiArrowGoBackLine,
  RiArrowGoForwardLine,
  RiArrowRightUpLine,
  RiAwardLine,
  RiCheckboxBlankCircleLine,
  RiCloseLine,
  RiCloudLine,
  RiCornerUpLeftLine,
  RiEdit2Line,
  RiEyeLine,
  RiEyeOffLine,
  RiImageLine,
  RiListCheck2,
  RiMessage2Line,
  RiPencilLine,
  RiSquareLine,
  RiSubtractLine,
  RiText,
} from '@remixicon/vue';
import {
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  type MarkupKind,
  type MarkupSemanticColor,
  type MarkupStrokeWidth,
  type ReviewerRole,
  type StampPresetId,
} from '@xcad/sdk';
import { computed, watch, type Component } from 'vue';
import { MARKUP_COLOR_LABELS, MARKUP_KIND_LABELS } from '../markup-overlay';
import StampPickerPopover from './StampPickerPopover.vue';
import { Badge } from './ui/badge';
import { IconButton } from './ui/button';
import { Switch } from './ui/switch';

interface GridToolItem {
  id: MarkupKind;
  label: string;
  icon: Component;
  iconClass?: string;
}

/** Exact Stitch 3x4 order (11 drawing tools + 12th slot Hide/Show toggle). */
const GRID_TOOLS: readonly GridToolItem[] = [
  { id: 'freehand', label: '手绘线', icon: RiPencilLine },
  { id: 'arrow', label: '箭头', icon: RiArrowRightUpLine },
  { id: 'text', label: '文字', icon: RiText },
  { id: 'rev-cloud-poly', label: '云线', icon: RiCloudLine },
  { id: 'photo-pin', label: '图片', icon: RiImageLine },
  { id: 'leader-arrow', label: '引线', icon: RiCornerUpLeftLine },
  { id: 'line', label: '直线', icon: RiSubtractLine, iconClass: '-rotate-45' },
  { id: 'rect', label: '矩形', icon: RiSquareLine },
  { id: 'ellipse', label: '椭圆', icon: RiCheckboxBlankCircleLine },
  { id: 'rev-cloud-leader', label: '审图', icon: RiMessage2Line },
  { id: 'stamp', label: '图章', icon: RiAwardLine },
];

const COLOR_SWATCH_CLASS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: 'bg-markup-red',
  amber: 'bg-markup-amber',
  yellow: 'bg-markup-yellow',
  emerald: 'bg-markup-emerald',
  cyan: 'bg-markup-cyan',
  blue: 'bg-markup-blue',
  violet: 'bg-markup-violet',
  contrast: 'bg-markup-contrast border border-border',
};

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeKind: MarkupKind;
    activeColor: MarkupSemanticColor;
    activeLineWidth: MarkupStrokeWidth;
    markupsVisible: boolean;
    ledgerOpen: boolean;
    itemCount: number;
    canUndo: boolean;
    canRedo: boolean;
    reviewerRole: ReviewerRole;
    stampPickerOpen: boolean;
    stampPreset: StampPresetId;
    stampCustomTitle: string;
    stampCustomAuthor: string;
    stampCustomDate: string;
    contextBottomBarOpen?: boolean;
  }>(),
  {
    activeLineWidth: 2,
    contextBottomBarOpen: false,
  },
);

const emit = defineEmits<{
  collapse: [];
  'update:activeKind': [kind: MarkupKind];
  'update:activeColor': [color: MarkupSemanticColor];
  'update:activeLineWidth': [width: MarkupStrokeWidth];
  'update:ledgerOpen': [open: boolean];
  toggleVisible: [];
  undo: [];
  redo: [];
  'update:stampPickerOpen': [open: boolean];
  'update:stampPreset': [preset: StampPresetId];
  'update:stampCustomTitle': [value: string];
  'update:stampCustomAuthor': [value: string];
  'update:stampCustomDate': [value: string];
}>();

const canWrite = computed(() => props.reviewerRole !== 'viewer');

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen && props.stampPickerOpen) {
      emit('update:stampPickerOpen', false);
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
  <aside
    v-if="open"
    aria-label="批注工具子面板"
    class="fixed left-[84px] top-[max(calc(var(--xcad-topbar-offset,60px)+16px),calc(50%-248px))] z-[26] w-[228px] max-h-[calc(100dvh-var(--xcad-topbar-offset,60px)-148px)] flex flex-col overflow-hidden bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window max-[640px]:left-[72px] max-[640px]:top-[var(--xcad-topbar-offset,60px)] max-[640px]:w-[min(228px,calc(100vw-84px))]"
    :class="
      contextBottomBarOpen
        ? 'max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-220px)] max-[640px]:[@media(pointer:coarse)]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-228px)]'
        : 'max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,104px)-76px)]'
    "
    data-testid="markup-tool-subpanel"
  >
    <!-- Header -->
    <div class="flex items-center justify-between gap-1.5 px-3 py-2 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <RiEdit2Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <span class="text-section font-medium text-foreground truncate">批注</span>
      </div>
      <div class="inline-flex items-center gap-0.5 shrink-0">
        <IconButton
          label="撤销批注操作 (Ctrl+Z)"
          :disabled="!canUndo || !canWrite"
          class="min-w-6 min-h-6"
          data-testid="btn-markup-undo"
          @click="emit('undo')"
        >
          <RiArrowGoBackLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        </IconButton>
        <IconButton
          label="重做批注操作 (Ctrl+Shift+Z)"
          :disabled="!canRedo || !canWrite"
          class="min-w-6 min-h-6"
          data-testid="btn-markup-redo"
          @click="emit('redo')"
        >
          <RiArrowGoForwardLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        </IconButton>
        <IconButton
          label="收起批注子面板"
          class="min-w-6 min-h-6"
          data-testid="btn-markup-subpanel-collapse"
          @click="emit('collapse')"
        >
          <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
    </div>

    <div class="flex flex-col gap-2.5 p-2.5 overflow-y-auto xcad-scroller">
      <!-- 1. 8-Color Palette + 4 Stroke Widths -->
      <div class="flex flex-col gap-2 border-b border-border pb-2.5">
        <div
          class="flex items-center justify-between gap-1"
          role="radiogroup"
          aria-label="批注颜色"
        >
          <button
            v-for="colorKey in MARKUP_SEMANTIC_COLORS"
            :key="colorKey"
            type="button"
            role="radio"
            :aria-checked="activeColor === colorKey ? 'true' : 'false'"
            :aria-label="MARKUP_COLOR_LABELS[colorKey]"
            :title="MARKUP_COLOR_LABELS[colorKey]"
            class="inline-flex items-center justify-center w-6 h-6 rounded-sm border bg-transparent cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
            :class="
              activeColor === colorKey
                ? 'border-focus-accent-border bg-focus-accent-surface'
                : 'border-transparent hover:border-outline'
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

        <div class="grid grid-cols-4 gap-1.5" role="radiogroup" aria-label="批注线宽">
          <button
            v-for="w in MARKUP_STROKE_WIDTHS"
            :key="w"
            type="button"
            role="radio"
            :aria-checked="activeLineWidth === w ? 'true' : 'false'"
            :data-testid="`markup-width-${w}`"
            class="rounded-sm border py-1 font-mono text-meta tabular-nums transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
            :class="
              activeLineWidth === w
                ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
                : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
            "
            @click="emit('update:activeLineWidth', w)"
          >
            {{ w }}px
          </button>
        </div>
      </div>

      <!-- 2. 3x4 12-Item Stitch Markup Grid -->
      <div class="grid grid-cols-3 gap-1.5" role="radiogroup" aria-label="批注类型选择">
        <button
          v-for="tool in GRID_TOOLS"
          :key="tool.id"
          type="button"
          role="radio"
          :aria-checked="activeKind === tool.id ? 'true' : 'false'"
          :aria-label="tool.label"
          :title="MARKUP_KIND_LABELS[tool.id]"
          :data-testid="`markup-tool-${tool.id}`"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
          :class="
            activeKind === tool.id
              ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
              : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
          "
          @click="handleSelectTool(tool.id)"
        >
          <component
            :is="tool.icon"
            class="w-[16px] h-[16px] shrink-0"
            :class="tool.iconClass"
            aria-hidden="true"
          />
          <span class="whitespace-nowrap leading-tight text-meta">{{ tool.label }}</span>
        </button>

        <!-- 12th slot: Hide / Show All Markups -->
        <button
          type="button"
          :aria-pressed="!markupsVisible ? 'true' : 'false'"
          :aria-label="markupsVisible ? '隐藏全部批注' : '显示全部批注'"
          data-testid="btn-markup-toggle-visible"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
          :class="
            !markupsVisible
              ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
              : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
          "
          @click="emit('toggleVisible')"
        >
          <RiEyeOffLine v-if="markupsVisible" class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
          <RiEyeLine v-else class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
          <span class="whitespace-nowrap leading-tight text-meta">
            {{ markupsVisible ? '隐藏' : '显示' }}
          </span>
        </button>
      </div>

      <!-- 3. Bottom Markup Ledger Switch Row -->
      <div class="flex items-center justify-between gap-2 border-t border-border pt-2">
        <div class="flex items-center gap-1.5 min-w-0">
          <RiListCheck2 class="w-[14px] h-[14px] text-text-secondary shrink-0" aria-hidden="true" />
          <span class="text-control text-foreground whitespace-nowrap">批注台账</span>
          <Badge mono data-testid="markup-subpanel-ledger-count">{{ itemCount }}</Badge>
        </div>
        <Switch
          :model-value="ledgerOpen"
          tone="focus"
          aria-label="显示或隐藏批注台账"
          data-testid="toggle-markup-ledger"
          @update:model-value="emit('update:ledgerOpen', $event)"
        />
      </div>
    </div>
  </aside>

  <!-- Anchored 3x2 Engineering Stamp Picker Popover (sibling outside backdrop-blur containing block) -->
  <StampPickerPopover
    :open="open && stampPickerOpen"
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
</template>
