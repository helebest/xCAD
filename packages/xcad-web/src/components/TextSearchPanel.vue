<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiArrowUpSLine,
  RiSearchLine,
} from '@remixicon/vue';
import type { TextSearchMatch } from '@xcad/sdk';
import { nextTick, ref, watch } from 'vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

const props = withDefaults(
  defineProps<{
    open: boolean;
    query: string;
    caseSensitive: boolean;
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
  'update:caseSensitive': [value: boolean];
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
    ev.stopPropagation();
    emit('close');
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
);
</script>

<template>
  <FloatingPanel
    :open="open"
    title="搜索查找"
    title-id="search-panel-title"
    close-label="关闭搜索面板"
    close-test-id="search-close"
    placement="top-left"
    class="max-h-[min(420px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))]"
    data-testid="text-search-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiSearchLine class="w-[15px] h-[15px] text-foreground shrink-0" aria-hidden="true" />
    </template>

    <template #actions>
      <Badge mono class="mr-1" data-testid="search-count">
        <template v-if="results.length > 0 && activeResultIndex >= 0">
          {{ activeResultIndex + 1 }}/{{ results.length }}
        </template>
        <template v-else-if="results.length > 0">
          0/{{ results.length }}
        </template>
        <template v-else>0</template>
      </Badge>
      <IconButton
        label="上一个结果"
        :disabled="results.length === 0"
        class="min-w-[26px] min-h-[26px]"
        data-testid="search-prev"
        @click="emit('prevResult')"
      >
        <RiArrowUpSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
      <IconButton
        label="下一个结果"
        :disabled="results.length === 0"
        class="min-w-[26px] min-h-[26px]"
        data-testid="search-next"
        @click="emit('nextResult')"
      >
        <RiArrowDownSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </template>

    <ScrollArea class="flex-1 flex flex-col">
    <div class="flex items-center gap-1.5 px-3 py-2 border-b border-border shrink-0">
      <Input
        ref="inputCompRef"
        type="search"
        :model-value="query"
        placeholder="输入关键字搜索文字 (Ctrl+F)"
        aria-label="搜索图纸文字"
        :disabled="!hasActiveDrawing"
        data-testid="search-input"
        @update:model-value="emit('update:query', $event)"
        @keydown="handleKeyDown"
      />
      <Button
        variant="outline"
        size="sm"
        :pressed="caseSensitive"
        aria-label="区分大小写"
        title="区分大小写"
        class="min-w-[30px] min-h-[30px] px-1.5 font-mono text-meta aria-[pressed=true]:border-accent"
        data-testid="search-case-toggle"
        @click="emit('update:caseSensitive', !caseSensitive)"
      >
        Aa
      </Button>
    </div>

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
    <div
      v-else-if="query.trim().length === 0"
      class="px-3 py-4 text-center text-meta text-text-secondary"
    >
      输入关键字即时检索中英文标注与说明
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
                class="font-mono text-meta shrink-0 tabular-nums text-focus-accent"
                :data-testid="`search-locate-${idx}`"
              >
                定位
              </span>
            </div>
            <div class="flex items-center justify-between gap-2 w-full text-meta text-text-secondary">
              <span class="truncate">{{ formatLayerOrEntityLabel(item) }} · {{ formatSpaceLabel(item) }}</span>
              <span class="font-mono shrink-0 tabular-nums">#{{ idx + 1 }}</span>
            </div>
          </button>
        </li>
      </ul>
    </div>
    </ScrollArea>
  </FloatingPanel>
</template>
