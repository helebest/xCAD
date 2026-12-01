<script setup lang="ts">
import type { CadCamera, EvaluatedMeasurement } from '@xcad/sdk';
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
import {
  MEASURE_TOOL_LABELS,
  computeMeasurementAnchorRte,
  drawMeasurementOverlay,
  formatEvaluatedPrimary,
  formatEvaluatedSecondary,
  rteToScreen,
  type MeasureDraftOverlayState,
} from '../measure-overlay';

const props = defineProps<{
  camera: CadCamera | null;
  cameraVersion: number;
  items: readonly EvaluatedMeasurement[];
  selectedId: string | null;
  draft: MeasureDraftOverlayState | null;
  getViewportClipPolygon?: ((viewportId: number) => readonly [number, number][] | null) | undefined;
}>();

const emit = defineEmits<{
  select: [id: string];
  'update:calloutOffset': [id: string, offsetPx: [number, number]];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);

interface PositionedCallout {
  item: EvaluatedMeasurement;
  primaryText: string;
  secondaryText: string;
  isSelfIntersecting: boolean;
  leftPx: number;
  topPx: number;
  isSelected: boolean;
}

const positionedCallouts = computed<PositionedCallout[]>(() => {
  void props.cameraVersion;
  const cam = props.camera;
  if (!cam) return [];
  const maxW = Math.max(80, cam.viewportWidth);
  const maxH = Math.max(80, cam.viewportHeight);
  return props.items.map((item) => {
    const anchor = rteToScreen(cam, computeMeasurementAnchorRte(item.record));
    const [dx, dy] = item.record.calloutOffsetPx;
    const rawX = anchor[0] + dx;
    const rawY = anchor[1] + dy;
    const leftPx = Math.min(Math.max(16, rawX), maxW - 16);
    const topPx = Math.min(Math.max(60, rawY), maxH - 60);
    return {
      item,
      primaryText: formatEvaluatedPrimary(item),
      secondaryText: formatEvaluatedSecondary(item),
      isSelfIntersecting: item.record.kind === 'area' && item.record.isSelfIntersecting,
      leftPx,
      topPx,
      isSelected: item.record.id === props.selectedId,
    };
  });
});

const draftReadoutPosition = computed<{ leftPx: number; topPx: number; text: string } | null>(() => {
  void props.cameraVersion;
  const cam = props.camera;
  const draft = props.draft;
  if (!cam || !draft || !draft.cursorRte || !draft.livePreviewText) return null;
  const [sx, sy] = rteToScreen(cam, draft.cursorRte);
  return {
    leftPx: Math.min(Math.max(16, sx + 14), Math.max(80, cam.viewportWidth - 180)),
    topPx: Math.min(Math.max(60, sy - 28), Math.max(80, cam.viewportHeight - 60)),
    text: draft.livePreviewText,
  };
});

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

watch(
  () => [props.camera, props.cameraVersion, props.items, props.selectedId, props.draft],
  async () => {
    await nextTick();
    redraw();
  },
  { immediate: true, deep: true },
);

let activeDrag: {
  id: string;
  pointerId: number;
  startX: number;
  startY: number;
  baseOffset: [number, number];
  moved: boolean;
} | null = null;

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
  emit('update:calloutOffset', activeDrag.id, nextOffset);
}

function handleWindowPointerUp(ev: PointerEvent): void {
  if (!activeDrag || ev.pointerId !== activeDrag.pointerId) return;
  const finished = activeDrag;
  stopDragging();
  if (!finished.moved) {
    emit('select', finished.id);
  }
}

function stopDragging(): void {
  activeDrag = null;
  window.removeEventListener('pointermove', handleWindowPointerMove);
  window.removeEventListener('pointerup', handleWindowPointerUp);
  window.removeEventListener('pointercancel', handleWindowPointerUp);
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
  window.addEventListener('pointercancel', handleWindowPointerUp);
}

onUnmounted(() => {
  stopDragging();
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
        class="pointer-events-auto absolute -translate-x-1/2 -translate-y-1/2 flex flex-col gap-0.5 px-2 py-1 rounded-sm bg-surface-elevated border shadow-capsule cursor-move select-none max-w-[260px]"
        :class="callout.isSelected ? 'border-status-warning' : 'border-border'"
        :style="{
          left: `${callout.leftPx}px`,
          top: `${callout.topPx}px`,
        }"
        :data-testid="`measure-callout-${callout.item.record.id}`"
        :data-measure-kind="callout.item.record.kind"
        :data-offset-x="callout.item.record.calloutOffsetPx[0]"
        :data-offset-y="callout.item.record.calloutOffsetPx[1]"
        title="拖动调整标注位置，点击高亮定位"
        @pointerdown="handleCalloutPointerDown($event, callout.item)"
      >
        <div class="flex items-center gap-1.5">
          <span class="text-meta text-text-secondary shrink-0">
            {{ MEASURE_TOOL_LABELS[callout.item.record.kind] }}
          </span>
          <span
            class="font-mono text-control font-medium text-foreground tabular-nums whitespace-nowrap"
            data-testid="measure-callout-primary"
          >
            {{ callout.primaryText }}
          </span>
        </div>
        <div
          v-if="callout.secondaryText"
          class="font-mono text-meta text-text-secondary tabular-nums truncate"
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

      <!-- Live rubber-band readout preview near cursor -->
      <div
        v-if="draftReadoutPosition"
        class="pointer-events-none absolute px-2 py-0.5 rounded-sm bg-surface-elevated border border-status-warning shadow-capsule font-mono text-meta text-foreground tabular-nums whitespace-nowrap"
        :style="{
          left: `${draftReadoutPosition.leftPx}px`,
          top: `${draftReadoutPosition.topPx}px`,
        }"
        data-testid="measure-draft-readout"
      >
        {{ draftReadoutPosition.text }}
      </div>
    </div>
  </div>
</template>
