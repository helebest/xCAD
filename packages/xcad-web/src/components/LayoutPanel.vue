<script setup lang="ts">
import { RiCheckLine, RiLayoutGridLine } from '@remixicon/vue';
import type { LayoutDto } from '@xcad/sdk';
import { ref, watch } from 'vue';
import { Badge } from './ui/badge';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';

const props = defineProps<{
  open: boolean;
  layouts: readonly LayoutDto[];
  activeLayoutId: string | null;
}>();

const emit = defineEmits<{
  close: [];
  selectLayout: [layout: LayoutDto];
}>();

const listboxRef = ref<HTMLElement | null>(null);
const focusedIndex = ref<number>(0);

function isActiveLayout(layout: LayoutDto, idx: number): boolean {
  if (props.activeLayoutId && props.layouts.some((l) => l.layoutId === props.activeLayoutId)) {
    return layout.layoutId === props.activeLayoutId;
  }
  return idx === 0;
}

watch(
  [() => props.open, () => props.activeLayoutId, () => props.layouts],
  ([isOpen], prev) => {
    if (
      prev &&
      prev[0] === isOpen &&
      typeof document !== 'undefined' &&
      listboxRef.value?.contains(document.activeElement)
    ) {
      const options = Array.from(listboxRef.value.querySelectorAll<HTMLElement>('[role="option"]'));
      const currentFocusedIdx = options.indexOf(document.activeElement as HTMLElement);
      if (currentFocusedIdx >= 0) {
        focusedIndex.value = currentFocusedIdx;
        return;
      }
    }
    const activeIdx = props.layouts.findIndex((l, i) => isActiveLayout(l, i));
    focusedIndex.value = activeIdx >= 0 ? activeIdx : 0;
  },
  { immediate: true },
);

function handleListboxKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  const list = props.layouts;
  if (!list || list.length === 0) return;

  const container = listboxRef.value;
  const options = container
    ? Array.from(container.querySelectorAll<HTMLElement>('[role="option"]'))
    : [];
  const target = ev.target as HTMLElement | null;
  let currentIdx = target ? options.indexOf(target) : -1;
  if (currentIdx < 0) {
    currentIdx = list.findIndex((l, i) => isActiveLayout(l, i));
  }
  if (currentIdx < 0) currentIdx = 0;

  if (ev.key === 'Enter' || ev.key === ' ') {
    const selected = list[currentIdx];
    if (!selected) return;
    ev.preventDefault();
    emit('selectLayout', selected);
    return;
  }

  let nextIdx: number | null = null;
  if (ev.key === 'ArrowDown') {
    nextIdx = (currentIdx + 1) % list.length;
  } else if (ev.key === 'ArrowUp') {
    nextIdx = (currentIdx - 1 + list.length) % list.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = list.length - 1;
  }

  if (nextIdx === null) return;
  ev.preventDefault();
  focusedIndex.value = nextIdx;
  const nextOption = options[nextIdx];
  if (nextOption) {
    nextOption.focus({ preventScroll: true });
    nextOption.scrollIntoView?.({ block: 'nearest' });
  }
}
</script>

<template>
  <FloatingPanel
    :open="open"
    title="布局列表"
    title-id="layout-panel-title"
    close-label="关闭布局列表"
    close-test-id="layouts-close"
    placement="top-right"
    data-testid="layout-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiLayoutGridLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono data-testid="layout-total-count">{{ layouts.length }}</Badge>
    </template>

    <ScrollArea class="flex-1 min-h-0 flex flex-col">
      <div v-if="layouts.length === 0" class="px-3 py-5 text-center text-body text-text-secondary">
        尚未加载图纸布局
      </div>

      <div
        v-else
        ref="listboxRef"
        role="listbox"
        aria-label="模型与布局选择"
        class="flex flex-col p-2.5 gap-1.5"
        @keydown="handleListboxKeyDown"
      >
        <button
          v-for="(lay, idx) in layouts"
          :key="lay.layoutId"
          type="button"
          role="option"
          :aria-selected="isActiveLayout(lay, idx) ? 'true' : 'false'"
          :tabindex="focusedIndex === idx ? 0 : -1"
          :data-testid="`layout-option-${lay.name}`"
          class="flex items-center justify-between gap-2 w-full px-3 py-2 rounded-md border text-left text-control cursor-pointer transition-colors duration-150 ease-out"
          :class="
            isActiveLayout(lay, idx)
              ? 'bg-surface-container border-outline text-foreground font-medium'
              : 'bg-surface-dim border-border-subtle text-text-secondary hover:border-outline hover:text-foreground'
          "
          @focus="focusedIndex = idx"
          @click="emit('selectLayout', lay)"
        >
          <span class="truncate min-w-0" :title="lay.name">{{ lay.name }}</span>
          <RiCheckLine
            v-if="isActiveLayout(lay, idx)"
            class="w-[15px] h-[15px] text-focus-accent shrink-0"
            aria-hidden="true"
          />
        </button>
      </div>
    </ScrollArea>
  </FloatingPanel>
</template>
