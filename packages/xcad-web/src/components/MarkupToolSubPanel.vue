<script setup lang="ts">
import {
  RiArrowGoBackLine,
  RiArrowGoForwardLine,
  RiArrowLeftSLine,
  RiArrowRightUpLine,
  RiAwardLine,
  RiCheckLine,
  RiCheckboxBlankCircleLine,
  RiCloudLine,
  RiCloudWindyLine,
  RiCornerUpLeftLine,
  RiEdit2Line,
  RiEyeLine,
  RiEyeOffLine,
  RiImageLine,
  RiInformationLine,
  RiListCheck2,
  RiMessage2Line,
  RiPencilLine,
  RiRecordCircleLine,
  RiSquareLine,
  RiSubtractLine,
  RiText,
} from '@remixicon/vue';
import {
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  type MarkupKind,
  type MarkupReviewRegionShape,
  type MarkupSemanticColor,
  type MarkupStrokeWidth,
  type MarkupTextBorderStyle,
  type ReviewerRole,
  type StampPresetId,
} from '@xcad/sdk';
import { computed, watch, type Component } from 'vue';
import { MARKUP_COLOR_LABELS } from '../markup-overlay';
import StampPickerPopover from './StampPickerPopover.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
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

interface ReviewShapeOption {
  id: MarkupReviewRegionShape;
  label: string;
  icon: Component;
  iconClass?: string;
}

const REVIEW_SHAPE_OPTIONS: readonly ReviewShapeOption[] = [
  { id: 'rect-cloud', label: '矩形云', icon: RiCloudLine },
  { id: 'freehand-cloud', label: '自由云', icon: RiCloudWindyLine },
  { id: 'rect', label: '矩形', icon: RiSquareLine },
  { id: 'ellipse', label: '椭圆', icon: RiCheckboxBlankCircleLine, iconClass: 'scale-x-125' },
  { id: 'circle', label: '圆', icon: RiRecordCircleLine },
];

const REVIEW_BORDER_OPTIONS: readonly { id: MarkupTextBorderStyle; label: string }[] = [
  { id: 'all-border', label: '全边框' },
  { id: 'bottom-border', label: '下划线' },
  { id: 'no-border', label: '无边框' },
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
    reviewShape?: MarkupReviewRegionShape;
    reviewBorderStyle?: MarkupTextBorderStyle;
    reviewStage?: 1 | 2 | 3;
    leaderStage?: 1 | 2 | 3;
    cloudHasDraft?: boolean;
    textEditing?: boolean;
    transientHint?: string | null;
  }>(),
  {
    activeLineWidth: 2,
    reviewShape: 'rect-cloud',
    reviewBorderStyle: 'all-border',
    reviewStage: 1,
    leaderStage: 1,
    cloudHasDraft: false,
    textEditing: false,
    transientHint: null,
  },
);

const emit = defineEmits<{
  collapse: [];
  'update:activeKind': [kind: MarkupKind];
  'update:activeColor': [color: MarkupSemanticColor];
  'update:activeLineWidth': [width: MarkupStrokeWidth];
  'update:ledgerOpen': [open: boolean];
  'update:reviewShape': [shape: MarkupReviewRegionShape];
  'update:reviewBorderStyle': [style: MarkupTextBorderStyle];
  toggleVisible: [];
  undo: [];
  redo: [];
  done: [];
  'update:stampPickerOpen': [open: boolean];
  'update:stampPreset': [preset: StampPresetId];
  'update:stampCustomTitle': [value: string];
  'update:stampCustomAuthor': [value: string];
  'update:stampCustomDate': [value: string];
}>();

const canWrite = computed(() => props.reviewerRole !== 'viewer');

const effectiveStepHint = computed<string>(() => {
  if (!canWrite.value) {
    return '当前为只读权限，仅可查看批注与台账';
  }
  if (props.transientHint && props.transientHint.trim().length > 0) {
    return props.transientHint;
  }
  switch (props.activeKind) {
    case 'rev-cloud-poly':
      return props.cloudHasDraft
        ? '依次点击云线顶点，双击或点击「完成批注」结束'
        : '按住拖动绘制云线（回起点闭合），或依次点击顶点';
    case 'leader-arrow':
      if (props.leaderStage === 3) {
        return '输入引线说明（Enter 确认 · Shift+Enter 换行）';
      }
      if (props.leaderStage === 2) {
        return '点击确定引线文字位置（Esc 重选起点）';
      }
      return '点击确定引线箭头起点';
    case 'rev-cloud-leader':
      if (props.reviewStage === 3) {
        return '输入审图意见（Enter 确认 · Shift+Enter 换行 · Esc 退回定位）';
      }
      if (props.reviewStage === 2) {
        return '点击确定意见框位置（Esc 重绘区域）';
      }
      return '按下拖动框选审图区域';
    case 'stamp':
      return '选择审图章样式后，点击画布放置图章';
    case 'text':
      return props.textEditing
        ? '输入批注文字（Enter 确认 · Shift+Enter 换行 · Esc 取消）'
        : '点击画布输入文字（Enter 确认 · Shift+Enter 换行）';
    case 'freehand':
      return '按住拖动自由绘制手绘线';
    case 'arrow':
      return '按住拖动或点击两点绘制箭头';
    case 'line':
      return '按住拖动或点击两点绘制直线';
    case 'rect':
      return '按住拖动或点击两点绘制矩形';
    case 'ellipse':
      return '按住拖动或点击两点绘制椭圆';
    case 'photo-pin':
      return '点击画布定位现场照片图钉';
    default:
      return '在画布上点击或拖动以绘制批注';
  }
});

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen && props.stampPickerOpen) {
      emit('update:stampPickerOpen', false);
    }
  },
);

function handleSelectTool(kind: MarkupKind): void {
  if (!canWrite.value) return;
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
    class="fixed left-[90px] top-[max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,calc(50dvh-218px)))] z-[26] w-[228px] max-h-[calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px)] flex flex-col overflow-hidden bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window max-[640px]:left-[78px] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-[640px]:w-[min(228px,calc(100vw-90px))] max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-76px)]"
    data-testid="markup-tool-subpanel"
  >
    <!-- Header -->
    <div class="flex items-center justify-between gap-1.5 px-3 py-2 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <RiEdit2Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <h2 class="m-0 text-section font-medium text-foreground truncate">批注</h2>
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
          label="收起批注子面板（保持连续批注）"
          class="min-w-6 min-h-6"
          data-testid="btn-markup-subpanel-collapse"
          @click="emit('collapse')"
        >
          <RiArrowLeftSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
    </div>

    <div class="flex-1 min-h-0 flex flex-col gap-2.5 p-2.5 overflow-y-auto xcad-scroller">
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
            :disabled="!canWrite"
            :aria-checked="activeColor === colorKey ? 'true' : 'false'"
            :aria-label="MARKUP_COLOR_LABELS[colorKey]"
            class="inline-flex items-center justify-center w-6 h-6 rounded-sm border bg-transparent cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border disabled:opacity-45 disabled:cursor-not-allowed"
            :class="
              activeColor === colorKey
                ? 'border-focus-accent-border bg-focus-accent-surface'
                : 'border-transparent hover:border-outline'
            "
            :data-testid="`markup-color-${colorKey}`"
            @click="canWrite && emit('update:activeColor', colorKey)"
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
            :disabled="!canWrite"
            :aria-checked="activeLineWidth === w ? 'true' : 'false'"
            :data-testid="`markup-width-${w}`"
            class="rounded-sm border py-1 font-mono text-meta tabular-nums transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border disabled:opacity-45 disabled:cursor-not-allowed"
            :class="
              activeLineWidth === w
                ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
                : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
            "
            @click="canWrite && emit('update:activeLineWidth', w)"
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
          :disabled="!canWrite"
          :aria-checked="activeKind === tool.id ? 'true' : 'false'"
          :aria-label="tool.label"
          :data-testid="`markup-tool-${tool.id}`"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border disabled:opacity-45 disabled:cursor-not-allowed"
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

        <!-- 12th slot: Hide / Show All Markups (always enabled for viewer) -->
        <button
          type="button"
          :aria-pressed="!markupsVisible ? 'true' : 'false'"
          :aria-label="markupsVisible ? '隐藏全部批注' : '显示全部批注'"
          data-testid="btn-markup-toggle-visible"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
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

      <!-- 3. Inline 审图 Secondary Parameters (persistent across Stage 1, Stage 2, and Stage 3!) -->
      <div
        v-if="activeKind === 'rev-cloud-leader'"
        class="flex flex-col gap-2 border-t border-border pt-2"
        data-testid="markup-review-options"
      >
        <div class="flex flex-col gap-1">
          <span class="text-meta text-text-secondary">区域框型</span>
          <div class="grid grid-cols-3 gap-1" role="radiogroup" aria-label="审图区域框型">
            <button
              v-for="opt in REVIEW_SHAPE_OPTIONS"
              :key="opt.id"
              type="button"
              role="radio"
              :disabled="!canWrite"
              :aria-checked="reviewShape === opt.id ? 'true' : 'false'"
              :data-testid="`review-shape-${opt.id}`"
              class="inline-flex items-center justify-center gap-1 rounded-sm border px-1 py-1 text-meta whitespace-nowrap cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border disabled:opacity-45 disabled:cursor-not-allowed"
              :class="
                reviewShape === opt.id
                  ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
                  : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
              "
              @click="canWrite && emit('update:reviewShape', opt.id)"
            >
              <component
                :is="opt.icon"
                class="w-[13px] h-[13px] shrink-0"
                :class="opt.iconClass"
                aria-hidden="true"
              />
              <span>{{ opt.label }}</span>
            </button>
          </div>
        </div>

        <div class="flex flex-col gap-1">
          <span class="text-meta text-text-secondary">文字边框</span>
          <div class="grid grid-cols-3 gap-1" role="radiogroup" aria-label="审图文本框边框样式">
            <button
              v-for="opt in REVIEW_BORDER_OPTIONS"
              :key="opt.id"
              type="button"
              role="radio"
              :disabled="!canWrite"
              :aria-checked="reviewBorderStyle === opt.id ? 'true' : 'false'"
              :data-testid="`review-border-${opt.id}`"
              class="rounded-sm border px-1 py-1 text-meta whitespace-nowrap cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border disabled:opacity-45 disabled:cursor-not-allowed"
              :class="
                reviewBorderStyle === opt.id
                  ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
                  : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
              "
              @click="canWrite && emit('update:reviewBorderStyle', opt.id)"
            >
              {{ opt.label }}
            </button>
          </div>
        </div>
      </div>

      <!-- 4. Dynamic Amber Operation Hint Strip (All 11 Tools + Read-Only + Collinear Guidance) -->
      <div class="flex items-start gap-1.5 rounded-sm bg-surface-dim px-2 py-1.5">
        <RiInformationLine
          class="w-[13px] h-[13px] text-focus-accent shrink-0 mt-0.5"
          aria-hidden="true"
        />
        <p
          class="m-0 text-meta leading-relaxed text-text-secondary"
          data-testid="markup-step-hint"
        >
          {{ effectiveStepHint }}
        </p>
      </div>
    </div>

    <!-- 5. Sticky Footer: Explicit Done Exit + Markup Ledger Switch (always visible above fold) -->
    <div class="shrink-0 flex flex-col gap-2 border-t border-border px-2.5 py-2">
      <Button
        variant="outline"
        size="sm"
        class="w-full min-h-7 justify-center gap-1 text-status-success"
        data-testid="btn-markup-done"
        @click="emit('done')"
      >
        <RiCheckLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span>完成批注</span>
      </Button>

      <div class="flex items-center justify-between gap-2">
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
    :open="open && stampPickerOpen && canWrite"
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
