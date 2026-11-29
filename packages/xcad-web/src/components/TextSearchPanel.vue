<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiArrowUpSLine,
  RiCloseLine,
  RiSearchLine,
} from '@remixicon/vue';
import type { TextSearchMatch } from '@xcad/sdk';
import { nextTick, ref, watch } from 'vue';

const props = defineProps<{
  open: boolean;
  query: string;
  caseSensitive: boolean;
  loadingIndex: boolean;
  searching: boolean;
  indexError: string | null;
  results: readonly TextSearchMatch[];
  activeResultIndex: number;
  hasActiveDrawing: boolean;
}>();

const emit = defineEmits<{
  close: [];
  'update:query': [value: string];
  'update:caseSensitive': [value: boolean];
  selectResult: [index: number, match: TextSearchMatch];
  prevResult: [];
  nextResult: [];
}>();

const inputRef = ref<HTMLInputElement | null>(null);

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

function handleInput(ev: Event): void {
  emit('update:query', (ev.target as HTMLInputElement).value);
}

function handleKeyDown(ev: KeyboardEvent): void {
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
    if (isOpen) {
      await nextTick();
      inputRef.value?.focus();
      inputRef.value?.select();
    }
  },
);
</script>

<template>
  <aside
    v-if="open"
    class="search-panel"
    aria-labelledby="search-panel-title"
    data-testid="text-search-panel"
  >
    <div class="panel-header">
      <div class="panel-title-group">
        <RiSearchLine class="icon-sm" aria-hidden="true" />
        <h2 id="search-panel-title" class="panel-title">搜索查找</h2>
      </div>
      <div class="header-actions">
        <span class="match-count tabular-nums" data-testid="search-count">
          <template v-if="results.length > 0 && activeResultIndex >= 0">
            {{ activeResultIndex + 1 }}/{{ results.length }}
          </template>
          <template v-else-if="results.length > 0">
            0/{{ results.length }}
          </template>
          <template v-else>0</template>
        </span>
        <button
          type="button"
          class="icon-action-btn"
          aria-label="上一个结果"
          :disabled="results.length === 0"
          data-testid="search-prev"
          @click="emit('prevResult')"
        >
          <RiArrowUpSLine class="icon-sm" aria-hidden="true" />
        </button>
        <button
          type="button"
          class="icon-action-btn"
          aria-label="下一个结果"
          :disabled="results.length === 0"
          data-testid="search-next"
          @click="emit('nextResult')"
        >
          <RiArrowDownSLine class="icon-sm" aria-hidden="true" />
        </button>
        <button
          type="button"
          class="icon-action-btn"
          aria-label="关闭搜索面板"
          data-testid="search-close"
          @click="emit('close')"
        >
          <RiCloseLine class="icon-sm" aria-hidden="true" />
        </button>
      </div>
    </div>

    <div class="search-input-row">
      <input
        ref="inputRef"
        type="search"
        class="search-input"
        :value="query"
        placeholder="输入关键字搜索文字 (Ctrl+F)"
        aria-label="搜索图纸文字"
        :disabled="!hasActiveDrawing"
        data-testid="search-input"
        @input="handleInput"
        @keydown="handleKeyDown"
      />
      <button
        type="button"
        class="case-btn"
        :class="{ 'is-active': caseSensitive }"
        :aria-pressed="caseSensitive"
        aria-label="区分大小写"
        title="区分大小写"
        data-testid="search-case-toggle"
        @click="emit('update:caseSensitive', !caseSensitive)"
      >
        Aa
      </button>
    </div>

    <div v-if="!hasActiveDrawing" class="panel-status">
      请先打开图纸后再搜索文字
    </div>
    <div v-else-if="loadingIndex" class="panel-status" data-testid="search-loading">
      正在加载检索索引...
    </div>
    <div v-else-if="indexError" class="panel-status is-error" data-testid="search-error">
      {{ indexError }}
    </div>
    <div v-else-if="searching" class="panel-status">
      搜索中...
    </div>
    <div v-else-if="query.trim().length > 0 && results.length === 0" class="panel-status" data-testid="search-empty">
      未找到匹配文字
    </div>
    <div v-else-if="query.trim().length === 0" class="panel-status">
      输入关键字即时检索中英文标注与说明
    </div>

    <ul
      v-else
      class="results-list"
      role="list"
      data-testid="search-results-list"
    >
      <li
        v-for="(item, idx) in results"
        :key="`${item.runIndex}-${item.matchStartChar}-${idx}`"
        class="result-item"
      >
        <button
          type="button"
          class="result-btn"
          :class="{ 'is-active': idx === activeResultIndex }"
          :aria-current="idx === activeResultIndex ? 'true' : undefined"
          :data-testid="`search-result-${idx}`"
          @click="emit('selectResult', idx, item)"
        >
          <span class="result-text">
            <span>{{ splitHighlight(item).before }}</span>
            <span class="result-hit">{{ splitHighlight(item).hit }}</span>
            <span>{{ splitHighlight(item).after }}</span>
          </span>
          <span class="result-meta tabular-nums">#{{ idx + 1 }}</span>
        </button>
      </li>
    </ul>
  </aside>
</template>

<style scoped>
.search-panel {
  position: fixed;
  top: 60px;
  left: 84px;
  z-index: 30;
  width: min(312px, calc(100vw - 96px));
  max-height: min(420px, calc(100vh - 132px));
  display: flex;
  flex-direction: column;
  background: var(--color-surface-elevated);
  backdrop-filter: blur(16px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-window);
  overflow: hidden;
}

.panel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 12px;
  border-bottom: 1px solid var(--color-border);
}

.panel-title-group {
  display: flex;
  align-items: center;
  gap: 6px;
}

.panel-title {
  margin: 0;
  font-size: var(--text-section);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.header-actions {
  display: flex;
  align-items: center;
  gap: 2px;
}

.match-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
  margin-right: 4px;
}

.icon-action-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 26px;
  min-height: 26px;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.icon-action-btn:hover:not(:disabled) {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.icon-action-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.search-input-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--color-border);
}

.search-input {
  flex: 1 1 auto;
  min-width: 0;
  min-height: 30px;
  padding: 4px 8px;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  background: var(--color-background);
  color: var(--color-foreground);
  font-size: var(--text-control);
}

.search-input:disabled {
  opacity: 0.5;
}

.case-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 30px;
  min-height: 30px;
  padding: 0 6px;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--color-text-secondary);
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.case-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.case-btn.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
  border-color: var(--color-accent);
  font-weight: var(--weight-medium);
}

.panel-status {
  padding: 16px 12px;
  text-align: center;
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.panel-status.is-error {
  color: var(--color-status-danger);
}

.results-list {
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
}

.result-item {
  border-bottom: 1px solid var(--color-border);
}

.result-item:last-child {
  border-bottom: none;
}

.result-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  padding: 8px 12px;
  border: none;
  background: transparent;
  color: var(--color-foreground);
  font-size: var(--text-control);
  text-align: left;
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.result-btn:hover {
  background: var(--color-surface-hover);
}

.result-btn.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
}

.result-text {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.result-hit {
  font-weight: var(--weight-medium);
  text-decoration: underline;
}

.result-meta {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
  flex-shrink: 0;
}

.result-btn.is-active .result-meta {
  color: var(--color-accent-foreground);
  opacity: 0.82;
}

.icon-sm {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}

@media (max-width: 640px) {
  .search-panel {
    left: 12px;
    width: calc(100vw - 24px);
  }
}
</style>
