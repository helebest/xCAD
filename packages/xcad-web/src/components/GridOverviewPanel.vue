<script setup lang="ts">
import { RiCloseLine, RiFile3Line, RiLayoutGridLine } from '@remixicon/vue';

export interface GridOverviewItem {
  sceneKey: string;
  docId: string;
  layoutId: string;
  title: string;
  layoutName: string;
  primCount: number;
  isActive: boolean;
  thumbnailUrl: string | null;
}

defineProps<{
  open: boolean;
  items: readonly GridOverviewItem[];
}>();

const emit = defineEmits<{
  select: [item: GridOverviewItem];
  close: [];
}>();
</script>

<template>
  <section
    v-if="open"
    class="grid-overview-stage"
    aria-labelledby="grid-overview-title"
    data-testid="grid-overview-panel"
  >
    <div class="grid-header">
      <div class="grid-title-group">
        <RiLayoutGridLine class="icon-sm" aria-hidden="true" />
        <h2 id="grid-overview-title" class="grid-title">图纸总览</h2>
        <span class="grid-count tabular-nums">{{ items.length }}</span>
      </div>
      <button
        type="button"
        class="grid-close-btn"
        aria-label="返回单图精览"
        data-testid="grid-overview-close"
        @click="emit('close')"
      >
        <RiCloseLine class="icon-sm" aria-hidden="true" />
        <span>返回单图</span>
      </button>
    </div>

    <div v-if="items.length === 0" class="grid-empty">
      尚未打开任何图纸，点击左上角「打开图纸」开始浏览
    </div>

    <div v-else class="grid-cells" role="list" aria-label="图纸缩略图列表">
      <button
        v-for="item in items"
        :key="item.sceneKey"
        type="button"
        role="listitem"
        class="grid-cell"
        :class="{ 'is-active': item.isActive }"
        :aria-pressed="item.isActive"
        :data-testid="`grid-card-${item.sceneKey}`"
        @click="emit('select', item)"
      >
        <div class="thumb-frame">
          <img
            v-if="item.thumbnailUrl"
            :src="item.thumbnailUrl"
            :alt="`${item.title} - ${item.layoutName}`"
            class="thumb-image"
          />
          <div v-else class="thumb-placeholder">
            <RiFile3Line class="icon-lg" aria-hidden="true" />
          </div>
        </div>
        <div class="cell-meta">
          <div class="cell-title" :title="item.title">{{ item.title }}</div>
          <div class="cell-sub">
            <span class="cell-layout">{{ item.layoutName }}</span>
            <span class="cell-prims tabular-nums">{{ item.primCount }} 图元</span>
          </div>
        </div>
      </button>
    </div>
  </section>
</template>

<style scoped>
.grid-overview-stage {
  position: fixed;
  inset: 58px 12px 12px;
  z-index: 24;
  display: flex;
  flex-direction: column;
  background: var(--color-surface-elevated);
  backdrop-filter: blur(16px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-window);
  overflow: hidden;
}

.grid-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--color-border);
  flex-shrink: 0;
}

.grid-title-group {
  display: flex;
  align-items: center;
  gap: 6px;
}

.grid-title {
  margin: 0;
  font-size: var(--text-section);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.grid-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.grid-close-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-height: 28px;
  padding: 4px 10px;
  border: 1px solid var(--color-border);
  background: transparent;
  color: var(--color-foreground);
  font-size: var(--text-control);
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast);
}

.grid-close-btn:hover {
  background: var(--color-surface-hover);
}

.grid-empty {
  flex: 1 1 auto;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--color-text-secondary);
  font-size: var(--text-body);
}

.grid-cells {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: 14px;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 12px;
  align-content: start;
}

.grid-cell {
  display: flex;
  flex-direction: column;
  padding: 0;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: var(--color-background);
  color: var(--color-foreground);
  text-align: left;
  overflow: hidden;
  cursor: pointer;
  transition: border-color var(--transition-fast), background-color var(--transition-fast);
}

.grid-cell:hover {
  border-color: var(--color-accent);
  background: var(--color-surface-hover);
}

.grid-cell.is-active {
  border-color: var(--color-accent);
}

.thumb-frame {
  width: 100%;
  aspect-ratio: 4 / 3;
  background: var(--color-background);
  border-bottom: 1px solid var(--color-border);
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
}

.thumb-image {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: contain;
}

.thumb-placeholder {
  color: var(--color-text-secondary);
  display: flex;
  align-items: center;
  justify-content: center;
}

.cell-meta {
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 8px 10px;
}

.cell-title {
  font-size: var(--text-control);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.cell-sub {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.cell-layout {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.cell-prims {
  font-family: var(--font-mono);
  flex-shrink: 0;
}

.icon-sm {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
}

.icon-lg {
  width: 28px;
  height: 28px;
  flex-shrink: 0;
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}
</style>
