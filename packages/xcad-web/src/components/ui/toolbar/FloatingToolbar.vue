<script setup lang="ts">
import { computed, onMounted, onUnmounted, onUpdated, ref } from 'vue';
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    label: string;
    orientation?: 'horizontal' | 'vertical';
    capsule?: boolean;
    controls?: string | undefined;
    class?: string | undefined;
  }>(),
  {
    orientation: 'horizontal',
    capsule: true,
  },
);

const toolbarRef = ref<HTMLDivElement | null>(null);
const hasNativeFocusGroup =
  typeof HTMLElement !== 'undefined' && 'focusGroup' in HTMLElement.prototype;

let mutationObserver: MutationObserver | null = null;

const focusgroupAttr = computed(() =>
  props.orientation === 'vertical' ? 'toolbar wrap block' : 'toolbar wrap',
);

function getToolbarItems(): HTMLElement[] {
  const bar = toolbarRef.value;
  if (!bar) return [];
  return Array.from(
    bar.querySelectorAll<HTMLElement>(
      'button:not([disabled]), a[href], [role="button"]:not([disabled]), [role="radio"]:not([disabled]), [role="tab"]:not([disabled])',
    ),
  ).filter(
    (el) =>
      !el.hidden &&
      el.closest('[role="toolbar"]') === bar &&
      !el.closest('[data-popover-content="true"]'),
  );
}

function syncRovingTabIndex(): void {
  if (hasNativeFocusGroup) return;
  const items = getToolbarItems();
  if (items.length === 0) return;

  const active =
    items.find((el) => el === document.activeElement) ??
    items.find((el) => el.getAttribute('tabindex') === '0') ??
    items[0]!;

  for (const item of items) {
    item.tabIndex = item === active ? 0 : -1;
  }
}

function handleFocusIn(ev: FocusEvent): void {
  if (hasNativeFocusGroup) return;
  const target = ev.target as HTMLElement | null;
  if (!target) return;
  const items = getToolbarItems();
  if (!items.includes(target)) return;
  for (const item of items) {
    item.tabIndex = item === target ? 0 : -1;
  }
}

function handleKeyDown(ev: KeyboardEvent): void {
  if (hasNativeFocusGroup) return;
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  const bar = toolbarRef.value;
  if (!bar) return;

  const items = getToolbarItems();
  if (items.length === 0) return;

  const activeEl = typeof document !== 'undefined' ? (document.activeElement as HTMLElement | null) : null;
  const target = ev.target as HTMLElement | null;
  let currentIdx = target ? items.indexOf(target) : -1;
  if (currentIdx < 0 && activeEl) {
    currentIdx = items.indexOf(activeEl);
  }
  if (currentIdx < 0) return;

  const vertical = bar.getAttribute('aria-orientation') === 'vertical';
  const rtl =
    typeof window !== 'undefined' &&
    typeof window.getComputedStyle === 'function' &&
    window.getComputedStyle(bar).direction === 'rtl';

  const steps: Record<string, number> = vertical
    ? { ArrowDown: 1, ArrowUp: -1 }
    : { ArrowRight: rtl ? -1 : 1, ArrowLeft: rtl ? 1 : -1 };

  let nextIdx: number | null = null;
  if (ev.key in steps) {
    nextIdx = (currentIdx + steps[ev.key]! + items.length) % items.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = items.length - 1;
  }

  if (nextIdx === null) return;
  ev.preventDefault();
  const nextEl = items[nextIdx]!;
  for (const item of items) {
    item.tabIndex = item === nextEl ? 0 : -1;
  }
  nextEl.focus({ preventScroll: true });
  nextEl.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
}

onMounted(() => {
  syncRovingTabIndex();
  if (!hasNativeFocusGroup && toolbarRef.value && typeof MutationObserver !== 'undefined') {
    mutationObserver = new MutationObserver(() => {
      syncRovingTabIndex();
    });
    mutationObserver.observe(toolbarRef.value, { childList: true, subtree: true });
  }
});

onUpdated(() => {
  syncRovingTabIndex();
});

onUnmounted(() => {
  mutationObserver?.disconnect();
  mutationObserver = null;
});

defineExpose({
  el: toolbarRef,
});
</script>

<template>
  <div
    ref="toolbarRef"
    role="toolbar"
    :aria-label="label"
    :aria-orientation="orientation === 'vertical' ? 'vertical' : undefined"
    :aria-controls="controls"
    :focusgroup="focusgroupAttr"
    :class="
      cn(
        'pointer-events-auto inline-flex items-center',
        orientation === 'vertical' ? 'flex-col gap-0.5' : 'flex-row gap-1',
        capsule && [
          'p-1 bg-surface backdrop-blur-md border border-border shadow-capsule',
          orientation === 'vertical' ? 'rounded-lg' : 'rounded-md',
        ],
        props.class,
      )
    "
    @focusin="handleFocusIn"
    @keydown="handleKeyDown"
  >
    <slot />
  </div>
</template>
