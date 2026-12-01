<script setup lang="ts">
import { RiArrowLeftRightLine } from '@remixicon/vue';
import { computed, onUnmounted, ref } from 'vue';

const props = defineProps<{
  curtainX: number;
}>();

const emit = defineEmits<{
  'update:curtainX': [value: number];
}>();

const trackRef = ref<HTMLDivElement | null>(null);
const isDragging = ref(false);
let activePointerId: number | null = null;

const clampedX = computed(() => Math.min(1, Math.max(0, Number.isFinite(props.curtainX) ? props.curtainX : 0.5)));
const percent = computed(() => Math.round(clampedX.value * 100));
const leftStyle = computed(() => `${(clampedX.value * 100).toFixed(4)}%`);

function clampUnit(val: number): number {
  if (!Number.isFinite(val)) return 0.5;
  return Math.min(1, Math.max(0, Math.round(val * 1000) / 1000));
}

function updateFromClientX(clientX: number): void {
  const el = trackRef.value;
  if (!el) return;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0) return;
  const ratio = (clientX - rect.left) / rect.width;
  emit('update:curtainX', clampUnit(ratio));
}

function handleWindowPointerMove(ev: PointerEvent): void {
  if (!isDragging.value || ev.pointerId !== activePointerId) return;
  updateFromClientX(ev.clientX);
}

function handleWindowPointerUp(ev: PointerEvent): void {
  if (ev.pointerId !== activePointerId) return;
  stopDrag();
}

function stopDrag(): void {
  isDragging.value = false;
  activePointerId = null;
  window.removeEventListener('pointermove', handleWindowPointerMove);
  window.removeEventListener('pointerup', handleWindowPointerUp);
  window.removeEventListener('pointercancel', handleWindowPointerUp);
}

function handlePointerDown(ev: PointerEvent): void {
  if (ev.button !== 0) return;
  ev.preventDefault();
  ev.stopPropagation();
  stopDrag();
  isDragging.value = true;
  activePointerId = ev.pointerId;
  updateFromClientX(ev.clientX);
  window.addEventListener('pointermove', handleWindowPointerMove);
  window.addEventListener('pointerup', handleWindowPointerUp);
  window.addEventListener('pointercancel', handleWindowPointerUp);
}

function handleKeyDown(ev: KeyboardEvent): void {
  const step = ev.shiftKey ? 0.1 : 0.02;
  if (ev.key === 'ArrowLeft') {
    ev.preventDefault();
    emit('update:curtainX', clampUnit(props.curtainX - step));
  } else if (ev.key === 'ArrowRight') {
    ev.preventDefault();
    emit('update:curtainX', clampUnit(props.curtainX + step));
  } else if (ev.key === 'Home') {
    ev.preventDefault();
    emit('update:curtainX', 0);
  } else if (ev.key === 'End') {
    ev.preventDefault();
    emit('update:curtainX', 1);
  }
}

onUnmounted(() => {
  stopDrag();
});
</script>

<template>
  <div
    ref="trackRef"
    class="absolute inset-0 pointer-events-none z-[16]"
    data-testid="compare-curtain-overlay"
  >
    <div
      class="absolute top-0 bottom-0 w-0.5 bg-accent -translate-x-1/2 pointer-events-none"
      :style="{ left: leftStyle }"
      aria-hidden="true"
    ></div>

    <button
      type="button"
      role="slider"
      aria-label="分屏卷帘位置"
      aria-orientation="horizontal"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-valuenow="percent"
      :aria-valuetext="`卷帘位置 ${percent}%`"
      class="pointer-events-auto absolute top-1/2 -translate-x-1/2 -translate-y-1/2 inline-flex items-center justify-center w-8 h-8 rounded-md bg-surface-elevated border border-border text-foreground shadow-capsule cursor-ew-resize hover:bg-surface-hover focus-visible:outline-2 focus-visible:outline-accent transition-colors duration-150 ease-out"
      :style="{ left: leftStyle }"
      data-testid="compare-curtain-handle"
      @pointerdown="handlePointerDown"
      @keydown="handleKeyDown"
    >
      <RiArrowLeftRightLine class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
    </button>

    <div
      class="pointer-events-none absolute top-[106px] -translate-x-full -ml-3 px-2 py-0.5 rounded-sm bg-surface-elevated border border-border text-meta text-text-secondary shadow-capsule whitespace-nowrap"
      :style="{ left: leftStyle }"
      aria-hidden="true"
    >
      基准图 (A)
    </div>
    <div
      class="pointer-events-none absolute top-[106px] ml-3 px-2 py-0.5 rounded-sm bg-surface-elevated border border-border text-meta text-text-secondary shadow-capsule whitespace-nowrap"
      :style="{ left: leftStyle }"
      aria-hidden="true"
    >
      对比图 (B)
    </div>
  </div>
</template>
