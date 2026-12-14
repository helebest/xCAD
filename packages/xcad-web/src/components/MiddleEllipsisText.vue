<script lang="ts">
export const LONG_TITLE_THRESHOLD = 22;
export const LONG_TITLE_TAIL_LEN = 10;
</script>

<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, useAttrs, watch } from 'vue';
import { cn } from '../lib/utils';
import { Tooltip } from './ui/tooltip';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    text: string;
    threshold?: number;
    tailLength?: number;
    focusable?: boolean;
    tooltipSide?: 'top' | 'right' | 'bottom' | 'left';
    class?: string | undefined;
  }>(),
  {
    threshold: LONG_TITLE_THRESHOLD,
    tailLength: LONG_TITLE_TAIL_LEN,
    focusable: false,
    tooltipSide: 'bottom',
    class: undefined,
  },
);

const attrs = useAttrs();
const rootRef = ref<HTMLElement | null>(null);
const headRef = ref<HTMLElement | null>(null);
const tailRef = ref<HTMLElement | null>(null);
const singleRef = ref<HTMLElement | null>(null);
const isTruncated = ref(false);

let resizeObserver: ResizeObserver | null = null;

const forwardedAttrs = computed(() => {
  const { class: _c, title: _t, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

const splitText = computed<{ head: string; tail: string } | null>(() => {
  const raw = props.text;
  if (!raw) return null;
  const chars = Array.from(raw);
  if (chars.length <= props.threshold || props.tailLength <= 0 || props.tailLength >= chars.length) {
    return null;
  }
  return {
    head: chars.slice(0, -props.tailLength).join(''),
    tail: chars.slice(-props.tailLength).join(''),
  };
});

function syncTruncation(): void {
  const rootEl = rootRef.value;
  if (!rootEl) {
    isTruncated.value = false;
    return;
  }
  const headEl = headRef.value;
  const tailEl = tailRef.value;
  const singleEl = singleRef.value;
  isTruncated.value =
    rootEl.scrollWidth - rootEl.clientWidth > 1 ||
    Boolean(headEl && headEl.scrollWidth - headEl.clientWidth > 1) ||
    Boolean(tailEl && tailEl.scrollWidth - tailEl.clientWidth > 1) ||
    Boolean(singleEl && singleEl.scrollWidth - singleEl.clientWidth > 1);
}

function observeRoot(): void {
  resizeObserver?.disconnect();
  resizeObserver = null;
  if (typeof ResizeObserver !== 'undefined' && rootRef.value) {
    resizeObserver = new ResizeObserver(() => {
      syncTruncation();
    });
    resizeObserver.observe(rootRef.value);
  }
  syncTruncation();
}

watch(
  () => [props.text, rootRef.value],
  () => {
    void nextTick(() => {
      observeRoot();
    });
  },
);

onMounted(() => {
  observeRoot();
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', syncTruncation);
  }
});

onUnmounted(() => {
  resizeObserver?.disconnect();
  resizeObserver = null;
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', syncTruncation);
  }
});
</script>

<template>
  <Tooltip
    :text="props.text"
    :disabled="!isTruncated"
    :side="props.tooltipSide"
    content-class="max-w-[420px] whitespace-normal break-all"
  >
    <span
      ref="rootRef"
      v-bind="forwardedAttrs"
      :tabindex="props.focusable ? 0 : undefined"
      :class="
        cn(
          'inline-flex items-center min-w-0 max-w-full overflow-hidden leading-none',
          props.class,
          attrs.class as string | undefined,
        )
      "
      @mouseenter="syncTruncation"
      @focusin="syncTruncation"
    ><template v-if="splitText"><span ref="headRef" class="truncate min-w-0 leading-[20px]">{{ splitText.head }}</span><span ref="tailRef" class="shrink-0 max-w-full truncate leading-[20px] pr-px">{{ splitText.tail }}</span></template><span v-else ref="singleRef" class="truncate min-w-0 leading-[20px] pr-px">{{ props.text }}</span></span>
  </Tooltip>
</template>
