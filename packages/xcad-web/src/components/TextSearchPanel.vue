<script setup lang="ts">
import { RiSearchLine } from '@remixicon/vue';
import type { TextSearchMatch } from '@xcad/sdk';
import { computed, nextTick, ref, watch } from 'vue';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

const props = withDefaults(
  defineProps<{
    open: boolean;
    query: string;
    loadingIndex: boolean;
    searching: boolean;
    indexError: string | null;
    results: readonly TextSearchMatch[];
    activeResultIndex: number;
    hasActiveDrawing: boolean;
    activeLayoutName?: string | null;
    isPaperLayout?: boolean | undefined;
    layerNamesById?: Readonly<Record<number, string>>;
    suppressOpenFocus?: boolean;
  }>(),
  {
    activeLayoutName: null,
    layerNamesById: () => ({}),
    suppressOpenFocus: false,
  },
);

const showBody = computed(
  () =>
    !props.hasActiveDrawing ||
    props.loadingIndex ||
    Boolean(props.indexError) ||
    props.searching ||
    props.query.trim().length > 0,
);

function formatSpaceLabel(match: TextSearchMatch): string {
  if (match.viewportId <= 0) {
    if (props.isPaperLayout === true) {
      return props.activeLayoutName || '图纸空间';
    }
    if (props.isPaperLayout === false) {
      return '模型空间';
    }
    if (match.viewportId === 0) {
      if (props.activeLayoutName && props.activeLayoutName.toLowerCase() !== 'model') {
        return props.activeLayoutName;
      }
      return '模型空间';
    }
    if (props.activeLayoutName && props.activeLayoutName.toLowerCase() !== 'model') {
      return props.activeLayoutName;
    }
    return '模型空间';
  }
  return `视口 #${match.viewportId}`;
}

function formatLayerOrEntityLabel(match: TextSearchMatch): string {
  const layerName = props.layerNamesById?.[match.layerId];
  return layerName ? `图层 ${layerName}` : '文字图元';
}

const emit = defineEmits<{
  close: [];
  'update:query': [value: string];
  selectResult: [index: number, match: TextSearchMatch];
  prevResult: [];
  nextResult: [];
}>();

const inputCompRef = ref<InstanceType<typeof Input> | null>(null);

function splitHighlight(match: TextSearchMatch): { before: string; hit: string; after: string } {
  const scalars = Array.from(match.text);
  const start = Math.max(0, Math.min(scalars.length, match.matchStartChar));
  const end = Math.max(start, Math.min(scalars.length, start + match.matchCharCount));
  return {
    before: scalars.slice(0, start).join(''),
    hit: scalars.slice(start, end).join(''),
    after: scalars.slice(end).join(''),
  };
}

function handleKeyDown(ev: KeyboardEvent): void {
  if (ev.isComposing) return;
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    if (props.query.length > 0) {
      emit('update:query', '');
      inputCompRef.value?.focus();
    } else {
      emit('close');
    }
  } else if (ev.key === 'Enter') {
    ev.preventDefault();
    if (ev.shiftKey) {
      emit('prevResult');
    } else {
      emit('nextResult');
    }
  }
}

watch(
  () => props.open,
  async (isOpen) => {
    if (!isOpen || props.suppressOpenFocus) return;
    if (
      typeof document !== 'undefined' &&
      document.querySelector('[data-popover-content="true"][data-state="open"]')
    ) {
      return;
    }
    await nextTick();
    if (
      typeof document !== 'undefined' &&
      document.querySelector('[data-popover-content="true"][data-state="open"]')
    ) {
      return;
    }
    inputCompRef.value?.focus();
    inputCompRef.value?.select();
  },
  { immediate: true },
);
</script>

<template>
  <FloatingPanel
    :open="open"
    title="搜索查找"
    title-id="search-panel-title"
    close-label="关闭搜索面板"
    close-test-id="search-close"
    placement="left-rail"
    data-testid="text-search-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiSearchLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <div
      class="flex items-center px-3 py-2 shrink-0"
      :class="showBody ? 'border-b border-border' : ''"
    >
      <Input
        ref="inputCompRef"
        type="search"
        :model-value="query"
        clearable
        clear-label="清空搜索内容"
        clear-test-id="search-input-clear"
        placeholder="搜索图纸文字"
        aria-label="搜索图纸文字"
        :disabled="!hasActiveDrawing"
        data-testid="search-input"
        @update:model-value="emit('update:query', $event)"
        @keydown="handleKeyDown"
      />
    </div>

    <ScrollArea v-if="showBody" class="flex-1 min-h-0 flex flex-col">

    <div v-if="!hasActiveDrawing" class="px-3 py-4 text-center text-meta text-text-secondary">
      请先打开图纸后再搜索文字
    </div>
    <div
      v-else-if="loadingIndex"
      class="px-3 py-4 text-center text-meta text-text-secondary"
      data-testid="search-loading"
    >
      正在加载检索索引...
    </div>
    <div
      v-else-if="indexError"
      class="px-3 py-4 text-center text-meta text-status-danger"
      data-testid="search-error"
    >
      {{ indexError }}
    </div>
    <div v-else-if="searching" class="px-3 py-4 text-center text-meta text-text-secondary">
      搜索中...
    </div>
    <div
      v-else-if="query.trim().length > 0 && results.length === 0"
      class="px-3 py-4 text-center text-meta text-text-secondary"
      data-testid="search-empty"
    >
      未找到匹配文字
    </div>

    <div v-else class="flex-1">
      <ul
        class="m-0 p-0 list-none divide-y divide-border"
        role="list"
        data-testid="search-results-list"
      >
        <li
          v-for="(item, idx) in results"
          :key="`${item.runIndex}-${item.matchStartChar}-${idx}`"
        >
          <button
            type="button"
            class="flex flex-col gap-1 w-full px-3 py-2 border-0 text-control text-left cursor-pointer transition-colors duration-150 ease-out"
            :class="
              idx === activeResultIndex
                ? 'bg-focus-accent-surface text-foreground'
                : 'bg-transparent text-foreground hover:bg-surface-hover'
            "
            :aria-current="idx === activeResultIndex ? 'true' : undefined"
            :data-testid="`search-result-${idx}`"
            @click="emit('selectResult', idx, item)"
          >
            <div class="flex items-center justify-between gap-2 w-full">
              <span class="flex-1 min-w-0 truncate">
                <span>{{ splitHighlight(item).before }}</span>
                <span class="font-medium underline text-focus-accent">{{ splitHighlight(item).hit }}</span>
                <span>{{ splitHighlight(item).after }}</span>
              </span>
              <span
                class="font-sans text-meta shrink-0 text-focus-accent"
                :data-testid="`search-locate-${idx}`"
              >
                定位
              </span>
            </div>
            <div class="flex items-center justify-between gap-2 w-full text-meta text-text-secondary">
              <span class="truncate">{{ formatLayerOrEntityLabel(item) }} · {{ formatSpaceLabel(item) }}</span>
              <span class="font-sans shrink-0 tabular-nums">#{{ idx + 1 }}</span>
            </div>
          </button>
        </li>
      </ul>
    </div>
    </ScrollArea>
  </FloatingPanel>
</template>
