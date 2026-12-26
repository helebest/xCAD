<script setup lang="ts">
import type { CadCamera, EvaluatedMeasurement, MeasureDisplayUnit } from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import {
  MEASURE_TOOL_LABELS,
  computeMeasurementAnchorRte,
  drawMeasurementOverlay,
  formatEvaluatedPrimary,
  formatEvaluatedSecondary,
  rteToScreen,
  type MeasureDraftOverlayState,
  type TwoPointScalePopoverState,
} from '../measure-overlay';
import { Button } from './ui/button';
import { Select, type SelectOption } from './ui/select';

const UNIT_SELECT_OPTIONS: readonly SelectOption[] = [
  { value: 'mm', label: 'mm' },
  { value: 'cm', label: 'cm' },
  { value: 'm', label: 'm' },
  { value: 'in', label: 'in' },
  { value: 'ft', label: 'ft' },
];

const FALLBACK_CALLOUT_HALF_W = 88;
const FALLBACK_CALLOUT_HALF_H = 28;

const props = withDefaults(
  defineProps<{
    camera: CadCamera | null;
    cameraVersion: number;
    measureVersion?: number;
    items: readonly EvaluatedMeasurement[];
    selectedId: string | null;
    draft: MeasureDraftOverlayState | null;
    twoPointPopover?: TwoPointScalePopoverState | null;
    getViewportClipPolygon?: ((viewportId: number) => readonly [number, number][] | null) | undefined;
  }>(),
  {
    measureVersion: 0,
    twoPointPopover: null,
  },
);

const emit = defineEmits<{
  select: [id: string];
  remove: [id: string];
  'update:calloutOffset': [id: string, offsetPx: [number, number]];
  confirmTwoPointScale: [realLength: number, unit: MeasureDisplayUnit];
  cancelTwoPointScale: [];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
const draftReadoutRef = ref<HTMLElement | null>(null);
const draftMeasuredSize = ref<{ width: number; height: number }>({ width: 0, height: 0 });
let draftResizeObserver: ResizeObserver | null = null;
const calloutMeasuredHalfSizes = ref<Record<string, { halfW: number; halfH: number }>>({});
const calloutEls = new Map<string, HTMLElement>();
let calloutResizeObserver: ResizeObserver | null = null;

const twoPointInputRef = ref<HTMLInputElement | null>(null);
const twoPointLengthText = ref<string>('');
const twoPointUnit = ref<MeasureDisplayUnit>('mm');

function measureCalloutElement(id: string, el: HTMLElement): void {
  const rect = el.getBoundingClientRect();
  const w = Math.ceil(rect.width || el.offsetWidth || 0);
  const h = Math.ceil(rect.height || el.offsetHeight || 0);
  if (w <= 0 || h <= 0) return;
  const halfW = Math.ceil(w * 0.5);
  const halfH = Math.ceil(h * 0.5);
  const prev = calloutMeasuredHalfSizes.value[id];
  if (!prev || prev.halfW !== halfW || prev.halfH !== halfH) {
    calloutMeasuredHalfSizes.value = {
      ...calloutMeasuredHalfSizes.value,
      [id]: { halfW, halfH },
    };
  }
}

function setCalloutElRef(id: string, el: unknown): void {
  const prev = calloutEls.get(id);
  if (prev && prev !== el) {
    calloutResizeObserver?.unobserve(prev);
    calloutEls.delete(id);
  }
  if (el instanceof HTMLElement) {
    calloutEls.set(id, el);
    measureCalloutElement(id, el);
    if (typeof ResizeObserver !== 'undefined') {
      if (!calloutResizeObserver) {
        calloutResizeObserver = new ResizeObserver((entries) => {
          for (const entry of entries) {
            const target = entry.target as HTMLElement;
            const targetId = target.dataset.calloutId;
            if (targetId) {
              measureCalloutElement(targetId, target);
            }
          }
        });
      }
      calloutResizeObserver.observe(el);
    }
  }
}

watch(
  () => props.items,
  (nextItems) => {
    const validIds = new Set(nextItems.map((it) => it.record.id));
    let changed = false;
    const nextSizes: Record<string, { halfW: number; halfH: number }> = {};
    for (const [id, size] of Object.entries(calloutMeasuredHalfSizes.value)) {
      if (validIds.has(id)) {
        nextSizes[id] = size;
      } else {
        changed = true;
      }
    }
    if (changed) {
      calloutMeasuredHalfSizes.value = nextSizes;
    }
  },
);

watch(
  () => props.twoPointPopover?.referenceId ?? null,
  async (refId) => {
    if (refId === null || !props.twoPointPopover) return;
    twoPointLengthText.value = '';
    twoPointUnit.value = props.twoPointPopover.defaultUnit;
    await nextTick();
    twoPointInputRef.value?.focus();
  },
  { immediate: true },
);

function resolveTopbarOffsetPx(): number {
  if (typeof document === 'undefined') return 60;
  const inlineRaw = document.documentElement.style.getPropertyValue('--xcad-topbar-offset').trim();
  const raw =
    inlineRaw ||
    (typeof window !== 'undefined'
      ? window.getComputedStyle(document.documentElement).getPropertyValue('--xcad-topbar-offset').trim()
      : '');
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed > 0 ? Math.ceil(parsed) : 60;
}

const twoPointPopoverPos = computed<{ leftPx: number; topPx: number } | null>(() => {
  void props.cameraVersion;
  const cam = props.camera;
  const pop = props.twoPointPopover;
  if (!cam || !pop) return null;
  const [sx, sy] = rteToScreen(cam, pop.anchorRte);
  const popW = 280;
  const popH = 148;
  const minTop = resolveTopbarOffsetPx();
  const maxLeft = Math.max(12, cam.viewportWidth - popW - 12);
  const maxTop = Math.max(minTop, cam.viewportHeight - popH - 64);
  return {
    leftPx: Math.min(Math.max(12, Math.round(sx + 14)), maxLeft),
    topPx: Math.min(Math.max(minTop, Math.round(sy - 20)), maxTop),
  };
});

function handleTwoPointUnitUpdate(val: string): void {
  if (val === 'mm' || val === 'cm' || val === 'm' || val === 'in' || val === 'ft') {
    twoPointUnit.value = val;
  }
}

function handleConfirmTwoPointScale(): void {
  const val = Number(twoPointLengthText.value.trim());
  if (Number.isFinite(val) && val > 0) {
    emit('confirmTwoPointScale', val, twoPointUnit.value);
  }
}

function handleTwoPointKeydown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    emit('cancelTwoPointScale');
  } else if (ev.key === 'Enter' && ev.target === twoPointInputRef.value) {
    ev.preventDefault();
    ev.stopPropagation();
    handleConfirmTwoPointScale();
  }
}

interface PositionedCallout {
  item: EvaluatedMeasurement;
  index1Based: number;
  kindLabel: string;
  primaryText: string;
  secondaryText: string;
  isSelfIntersecting: boolean;
  leftPx: number;
  topPx: number;
  isSelected: boolean;
}

const positionedCallouts = computed<PositionedCallout[]>(() => {
  void props.cameraVersion;
  void props.measureVersion;
  const cam = props.camera;
  if (!cam) return [];
  const maxW = Math.max(80, cam.viewportWidth);
  const maxH = Math.max(80, cam.viewportHeight);
  const measuredMap = calloutMeasuredHalfSizes.value;
  return props.items.map((item, idx) => {
    const anchor = rteToScreen(cam, computeMeasurementAnchorRte(item.record));
    const [dx, dy] = item.record.calloutOffsetPx;
    const rawX = anchor[0] + dx;
    const rawY = anchor[1] + dy;
    const measured = measuredMap[item.record.id];
    const halfW = Math.min(measured?.halfW ?? FALLBACK_CALLOUT_HALF_W, Math.max(16, maxW * 0.5 - 12));
    const halfH = Math.min(measured?.halfH ?? FALLBACK_CALLOUT_HALF_H, Math.max(16, maxH * 0.5 - 12));
    const minX = Math.min(maxW * 0.5, halfW + 12);
    const maxX = Math.max(minX, maxW - halfW - 12);
    const minY = Math.min(maxH * 0.5, Math.max(60, halfH + 12));
    const maxY = Math.max(minY, maxH - Math.max(60, halfH + 12));
    const leftPx = Math.min(Math.max(minX, rawX), maxX);
    const topPx = Math.min(Math.max(minY, rawY), maxY);
    return {
      item,
      index1Based: idx + 1,
      kindLabel: MEASURE_TOOL_LABELS[item.record.kind],
      primaryText: formatEvaluatedPrimary(item),
      secondaryText: formatEvaluatedSecondary(item),
      isSelfIntersecting: item.record.kind === 'area' && item.record.isSelfIntersecting,
      leftPx,
      topPx,
      isSelected: item.record.id === props.selectedId,
    };
  });
});

function estimateTextPx(str: string, charPx: number): number {
  let cols = 0;
  for (const ch of str) {
    cols += ch.charCodeAt(0) > 0x7f ? 1.85 : 1;
  }
  return Math.ceil(cols * charPx);
}

function syncDraftMeasuredSize(): void {
  const el = draftReadoutRef.value;
  if (!el) return;
  const rect = el.getBoundingClientRect();
  const w = Math.ceil(rect.width || el.offsetWidth || 0);
  const h = Math.ceil(rect.height || el.offsetHeight || 0);
  if (
    w > 0 &&
    h > 0 &&
    (w !== draftMeasuredSize.value.width || h !== draftMeasuredSize.value.height)
  ) {
    draftMeasuredSize.value = { width: w, height: h };
  }
}

watch(
  draftReadoutRef,
  (el) => {
    draftResizeObserver?.disconnect();
    draftResizeObserver = null;
    if (!el) {
      draftMeasuredSize.value = { width: 0, height: 0 };
      return;
    }
    syncDraftMeasuredSize();
    if (typeof ResizeObserver !== 'undefined') {
      draftResizeObserver = new ResizeObserver(() => syncDraftMeasuredSize());
      draftResizeObserver.observe(el);
    }
  },
  { flush: 'post' },
);

const draftReadoutPosition = computed<{
  leftPx: number;
  topPx: number;
  text: string;
  secondaryText: string | null;
} | null>(() => {
  void props.cameraVersion;
  const cam = props.camera;
  const draft = props.draft;
  if (!cam || !draft) return null;

  const clampReadoutBox = (
    rawLeft: number,
    rawTop: number,
    text: string,
    secondaryText: string | null,
  ) => {
    const gutter = 12;
    const maxAvailW = Math.max(80, cam.viewportWidth - gutter * 2);
    const estW = Math.min(
      maxAvailW,
      Math.max(
        estimateTextPx(text, 7.6),
        secondaryText ? estimateTextPx(secondaryText, 6.9) : 0,
      ) + 20,
    );
    const boxW =
      draftMeasuredSize.value.width > 0
        ? Math.min(maxAvailW, draftMeasuredSize.value.width)
        : estW;
    const estH = secondaryText ? 48 : 30;
    const boxH = draftMeasuredSize.value.height > 0 ? draftMeasuredSize.value.height : estH;
    const maxLeft = Math.max(gutter, cam.viewportWidth - boxW - gutter);
    const minTop = Math.min(60, Math.max(gutter, cam.viewportHeight - boxH - gutter));
    const maxTop = Math.max(minTop, cam.viewportHeight - boxH - 24);
    return {
      leftPx: Math.min(Math.max(gutter, Math.round(rawLeft)), maxLeft),
      topPx: Math.min(Math.max(minTop, Math.round(rawTop)), maxTop),
      text,
      secondaryText,
    };
  };

  if (!draft.twoPointCalActive && draft.tool === 'arc' && draft.arcDraft) {
    const [mx, my] = rteToScreen(cam, draft.arcDraft.midPointRte);
    return clampReadoutBox(
      mx + 8,
      my - 30,
      draft.arcDraft.arcLengthText,
      draft.arcDraft.secondaryText ?? null,
    );
  }
  if (!draft.cursorRte || !draft.livePreviewText) return null;
  const [sx, sy] = rteToScreen(cam, draft.cursorRte);
  return clampReadoutBox(sx + 14, sy - 28, draft.livePreviewText, null);
});

watch(
  () => [
    props.draft?.arcDraft?.arcLengthText ?? null,
    props.draft?.arcDraft?.secondaryText ?? null,
    props.draft?.livePreviewText ?? null,
  ],
  async () => {
    await nextTick();
    syncDraftMeasuredSize();
  },
);

let redrawRafId: number | null = null;

function redraw(): void {
  const canvas = canvasRef.value;
  if (!canvas || !props.camera) return;
  drawMeasurementOverlay(
    canvas,
    props.camera,
    props.items,
    props.selectedId,
    props.draft,
    props.getViewportClipPolygon,
  );
}

function scheduleRedraw(): void {
  if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
    redraw();
    return;
  }
  if (redrawRafId !== null) return;
  redrawRafId = window.requestAnimationFrame(() => {
    redrawRafId = null;
    redraw();
  });
}

function cancelScheduledRedraw(): void {
  if (redrawRafId !== null && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
    window.cancelAnimationFrame(redrawRafId);
  }
  redrawRafId = null;
}

watch(
  [
    () => props.camera,
    () => props.cameraVersion,
    () => props.measureVersion,
    () => props.items,
    () => props.selectedId,
    () => props.draft,
  ],
  () => {
    scheduleRedraw();
  },
  { flush: 'post' },
);

onMounted(() => {
  redraw();
});

let activeDrag: {
  id: string;
  pointerId: number;
  startX: number;
  startY: number;
  baseOffset: [number, number];
  moved: boolean;
} | null = null;
let dragEmitRafId: number | null = null;
let pendingDragEmit: { id: string; offset: [number, number] } | null = null;

function flushPendingDragEmit(): void {
  if (dragEmitRafId !== null && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
    window.cancelAnimationFrame(dragEmitRafId);
  }
  dragEmitRafId = null;
  if (pendingDragEmit) {
    const payload = pendingDragEmit;
    pendingDragEmit = null;
    emit('update:calloutOffset', payload.id, payload.offset);
  }
}

function scheduleDragOffsetEmit(id: string, offset: [number, number]): void {
  pendingDragEmit = { id, offset };
  if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
    flushPendingDragEmit();
    return;
  }
  if (dragEmitRafId !== null) return;
  dragEmitRafId = window.requestAnimationFrame(() => {
    dragEmitRafId = null;
    if (pendingDragEmit) {
      const payload = pendingDragEmit;
      pendingDragEmit = null;
      emit('update:calloutOffset', payload.id, payload.offset);
    }
  });
}

function handleWindowPointerMove(ev: PointerEvent): void {
  if (!activeDrag || ev.pointerId !== activeDrag.pointerId) return;
  const dx = ev.clientX - activeDrag.startX;
  const dy = ev.clientY - activeDrag.startY;
  if (Math.hypot(dx, dy) > 3) {
    activeDrag.moved = true;
  }
  const nextOffset: [number, number] = [
    Math.round(activeDrag.baseOffset[0] + dx),
    Math.round(activeDrag.baseOffset[1] + dy),
  ];
  scheduleDragOffsetEmit(activeDrag.id, nextOffset);
}

function handleWindowPointerUp(ev: PointerEvent): void {
  if (!activeDrag || ev.pointerId !== activeDrag.pointerId) return;
  const finished = activeDrag;
  flushPendingDragEmit();
  stopDragging();
  if (!finished.moved) {
    emit('select', finished.id);
  }
}

function handleWindowPointerCancel(ev: Event): void {
  if (!activeDrag) return;
  if ('pointerId' in ev && typeof (ev as PointerEvent).pointerId === 'number') {
    if ((ev as PointerEvent).pointerId !== activeDrag.pointerId) return;
  }
  stopDragging();
}

function stopDragging(): void {
  if (dragEmitRafId !== null && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
    window.cancelAnimationFrame(dragEmitRafId);
  }
  dragEmitRafId = null;
  pendingDragEmit = null;
  activeDrag = null;
  window.removeEventListener('pointermove', handleWindowPointerMove);
  window.removeEventListener('pointerup', handleWindowPointerUp);
  window.removeEventListener('pointercancel', handleWindowPointerCancel);
  window.removeEventListener('blur', handleWindowPointerCancel);
}

function handleCalloutPointerDown(ev: PointerEvent, item: EvaluatedMeasurement): void {
  if (ev.button !== 0) return;
  ev.stopPropagation();
  stopDragging();
  activeDrag = {
    id: item.record.id,
    pointerId: ev.pointerId,
    startX: ev.clientX,
    startY: ev.clientY,
    baseOffset: [item.record.calloutOffsetPx[0], item.record.calloutOffsetPx[1]],
    moved: false,
  };
  window.addEventListener('pointermove', handleWindowPointerMove);
  window.addEventListener('pointerup', handleWindowPointerUp);
  window.addEventListener('pointercancel', handleWindowPointerCancel);
  window.addEventListener('blur', handleWindowPointerCancel);
}

function handleCalloutKeydown(ev: KeyboardEvent, item: EvaluatedMeasurement): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  if (ev.key === 'Enter' || ev.key === ' ') {
    ev.preventDefault();
    ev.stopPropagation();
    emit('select', item.record.id);
    return;
  }
  if (ev.key === 'Delete' || ev.key === 'Backspace') {
    ev.preventDefault();
    ev.stopPropagation();
    emit('remove', item.record.id);
    return;
  }
  const step = ev.shiftKey ? 10 : 4;
  let dx = 0;
  let dy = 0;
  if (ev.key === 'ArrowLeft') dx = -step;
  else if (ev.key === 'ArrowRight') dx = step;
  else if (ev.key === 'ArrowUp') dy = -step;
  else if (ev.key === 'ArrowDown') dy = step;
  if (dx !== 0 || dy !== 0) {
    ev.preventDefault();
    ev.stopPropagation();
    emit('update:calloutOffset', item.record.id, [
      Math.round(item.record.calloutOffsetPx[0] + dx),
      Math.round(item.record.calloutOffsetPx[1] + dy),
    ]);
  }
}

onUnmounted(() => {
  cancelScheduledRedraw();
  stopDragging();
  draftResizeObserver?.disconnect();
  draftResizeObserver = null;
  calloutResizeObserver?.disconnect();
  calloutResizeObserver = null;
  calloutEls.clear();
});

defineExpose({ redraw });
</script>

<template>
  <div class="absolute inset-0 pointer-events-none overflow-hidden" data-testid="measure-overlay-root">
    <canvas
      ref="canvasRef"
      class="absolute inset-0 w-full h-full pointer-events-none z-[11]"
      :data-measure-count="items.length"
      data-testid="measure-overlay-canvas"
      aria-hidden="true"
    ></canvas>

    <!-- Draggable non-occluding measurement readout callout pills -->
    <div class="absolute inset-0 pointer-events-none z-[14]">
      <div
        v-for="callout in positionedCallouts"
        :key="callout.item.record.id"
        :ref="(el) => setCalloutElRef(callout.item.record.id, el)"
        tabindex="0"
        role="button"
        :aria-pressed="callout.isSelected ? 'true' : 'false'"
        :aria-label="`M${callout.index1Based} ${callout.kindLabel} ${callout.primaryText}`"
        class="pointer-events-auto touch-none absolute -translate-x-1/2 -translate-y-1/2 flex flex-col gap-0.5 px-2 py-1 rounded-sm bg-surface-elevated border shadow-capsule cursor-move select-none max-w-[min(360px,calc(100vw-32px))] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
        :class="callout.isSelected ? 'border-focus-accent-border' : 'border-border'"
        :style="{
          left: `${callout.leftPx}px`,
          top: `${callout.topPx}px`,
        }"
        :data-callout-id="callout.item.record.id"
        :data-testid="`measure-callout-${callout.item.record.id}`"
        :data-measure-kind="callout.item.record.kind"
        :data-offset-x="callout.item.record.calloutOffsetPx[0]"
        :data-offset-y="callout.item.record.calloutOffsetPx[1]"
        title="拖动调整标注位置，点击选中或删除"
        @pointerdown="handleCalloutPointerDown($event, callout.item)"
        @keydown="handleCalloutKeydown($event, callout.item)"
        @click.stop
      >
        <div class="flex items-center gap-1.5">
          <span
            class="font-sans text-meta font-medium leading-none text-focus-accent tabular-nums shrink-0"
            data-testid="measure-callout-index"
          >
            M{{ callout.index1Based }}
          </span>
          <span class="font-sans text-meta leading-none text-text-secondary shrink-0">
            {{ callout.kindLabel }}
          </span>
          <span
            class="font-sans text-control font-medium leading-snug text-foreground tabular-nums whitespace-nowrap"
            data-testid="measure-callout-primary"
          >
            {{ callout.primaryText }}
          </span>
        </div>
        <div
          v-if="callout.secondaryText"
          class="font-sans text-meta leading-snug text-text-secondary tabular-nums truncate"
        >
          {{ callout.secondaryText }}
        </div>
        <div
          v-if="callout.item.isTilted3dProjection || callout.isSelfIntersecting"
          class="flex flex-wrap items-center gap-1 pt-0.5"
        >
          <span
            v-if="callout.item.isTilted3dProjection"
            class="px-1 py-0 rounded-sm bg-surface-hover text-meta text-status-warning whitespace-nowrap"
            data-testid="measure-badge-tilted"
          >
            三维斜视口（投影尺寸）
          </span>
          <span
            v-if="callout.isSelfIntersecting"
            class="px-1 py-0 rounded-sm bg-surface-hover text-meta text-status-warning whitespace-nowrap"
            data-testid="measure-badge-self-intersect"
          >
            自交净面积
          </span>
        </div>
      </div>

      <!-- Live rubber-band / arc midpoint readout preview (in-canvas measurement box) -->
      <div
        v-if="draftReadoutPosition"
        ref="draftReadoutRef"
        class="pointer-events-none absolute flex flex-col gap-0.5 px-2 py-1 rounded-sm bg-surface-elevated border border-focus-accent-border shadow-capsule font-sans tabular-nums max-w-[calc(100vw-24px)] whitespace-normal break-words"
        :style="{
          left: `${draftReadoutPosition.leftPx}px`,
          top: `${draftReadoutPosition.topPx}px`,
        }"
        data-testid="measure-draft-readout"
      >
        <span class="font-sans text-control font-medium leading-snug text-foreground tabular-nums">{{ draftReadoutPosition.text }}</span>
        <span
          v-if="draftReadoutPosition.secondaryText"
          class="font-sans text-meta leading-snug text-text-secondary tabular-nums"
          data-testid="measure-draft-secondary"
        >
          {{ draftReadoutPosition.secondaryText }}
        </span>
      </div>
    </div>

    <!-- Anchored non-blocking TwoPointScalePopover -->
    <div
      v-if="twoPointPopover && twoPointPopoverPos"
      role="dialog"
      aria-label="两点参考比例校准"
      class="pointer-events-auto cursor-default absolute z-[34] w-[280px] flex flex-col gap-2.5 p-3 bg-surface-elevated backdrop-blur-md border border-border rounded-md shadow-window"
      :style="{
        left: `${twoPointPopoverPos.leftPx}px`,
        top: `max(var(--xcad-topbar-offset, 60px), ${twoPointPopoverPos.topPx}px)`,
      }"
      data-testid="two-point-scale-popover"
      @pointerdown.stop
      @click.stop
      @keydown="handleTwoPointKeydown"
    >
      <div class="flex flex-col gap-0.5">
        <span class="text-control font-medium text-foreground">输入两点实际长度</span>
        <span class="font-sans text-meta leading-normal text-text-secondary tabular-nums">
          当前图面距离 {{ twoPointPopover.currentDisplayLengthText }}（{{ twoPointPopover.spaceBadge }}）
        </span>
      </div>

      <div class="flex items-center gap-1.5">
        <input
          ref="twoPointInputRef"
          v-model="twoPointLengthText"
          type="text"
          inputmode="decimal"
          placeholder="输入实际长度"
          aria-label="两点实际长度"
          class="flex-1 min-w-0 h-8 px-2 rounded-sm border border-border bg-surface-container font-sans text-control leading-none text-foreground tabular-nums focus:outline-none focus:border-focus-accent-border"
          data-testid="two-point-scale-input"
        />
        <Select
          :model-value="twoPointUnit"
          :options="UNIT_SELECT_OPTIONS"
          numeric
          aria-label="实际长度单位"
          class="h-8 min-h-8 px-1.5 leading-none"
          data-testid="two-point-scale-unit"
          @update:model-value="handleTwoPointUnitUpdate"
        />
      </div>

      <div class="flex items-center justify-end gap-1.5">
        <Button
          variant="ghost"
          size="sm"
          data-testid="btn-two-point-scale-cancel"
          @click="emit('cancelTwoPointScale')"
        >
          取消
        </Button>
        <Button
          variant="primary"
          size="sm"
          :disabled="!Number.isFinite(Number(twoPointLengthText.trim())) || Number(twoPointLengthText.trim()) <= 0"
          data-testid="btn-two-point-scale-confirm"
          @click="handleConfirmTwoPointScale"
        >
          确定
        </Button>
      </div>
    </div>
  </div>
</template>
