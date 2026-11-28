<script setup lang="ts">
import { RiCloseLine, RiEyeLine, RiEyeOffLine } from '@remixicon/vue';
import type { BackgroundTheme, ViewerLayerState } from '@xcad/sdk';

const props = defineProps<{
  open: boolean;
  layers: readonly ViewerLayerState[];
  theme: BackgroundTheme;
}>();

const emit = defineEmits<{
  close: [];
  toggleLayer: [layerId: number, visible: boolean];
  showAll: [];
  hideAll: [];
}>();

function swatchColor(layer: ViewerLayerState): string {
  if (layer.isAci7) {
    return props.theme === 'light' ? 'color(srgb 0 0 0)' : 'color(srgb 1 1 1)';
  }
  const [r, g, b] = layer.rgba;
  return `color(srgb ${(r / 255).toFixed(4)} ${(g / 255).toFixed(4)} ${(b / 255).toFixed(4)})`;
}
</script>

<template>
  <aside
    v-if="open"
    class="layer-panel"
    aria-labelledby="layer-panel-title"
    data-testid="layer-panel"
  >
    <div class="panel-header">
      <div class="panel-title-group">
        <h2 id="layer-panel-title" class="panel-title">图层管理</h2>
        <span class="panel-count tabular-nums">
          {{ layers.filter((l) => l.runtimeVisible).length }}/{{ layers.length }}
        </span>
      </div>
      <div class="panel-header-actions">
        <button
          type="button"
          class="text-action-btn"
          data-testid="layers-show-all"
          @click="emit('showAll')"
        >
          全显
        </button>
        <button
          type="button"
          class="text-action-btn"
          data-testid="layers-hide-all"
          @click="emit('hideAll')"
        >
          全隐
        </button>
        <button
          type="button"
          class="icon-action-btn"
          aria-label="关闭图层管理"
          data-testid="layers-close"
          @click="emit('close')"
        >
          <RiCloseLine class="icon-sm" aria-hidden="true" />
        </button>
      </div>
    </div>

    <div v-if="layers.length === 0" class="panel-empty">
      尚未加载图纸图层
    </div>

    <ul v-else class="layer-list" role="list">
      <li
        v-for="layer in layers"
        :key="layer.layerId"
        class="layer-row"
        :class="{ 'is-hidden': !layer.runtimeVisible }"
        :data-testid="`layer-row-${layer.name}`"
      >
        <span
          class="layer-swatch"
          :style="{ backgroundColor: swatchColor(layer) }"
          aria-hidden="true"
        ></span>
        <span class="layer-name" :title="layer.name">{{ layer.name }}</span>
        <span class="layer-prim-count tabular-nums">{{ layer.primCount }}</span>
        <button
          type="button"
          class="icon-action-btn"
          :aria-label="`${layer.runtimeVisible ? '隐藏' : '显示'}图层 ${layer.name}`"
          :aria-pressed="layer.runtimeVisible"
          :data-testid="`layer-toggle-${layer.name}`"
          @click="emit('toggleLayer', layer.layerId, !layer.runtimeVisible)"
        >
          <RiEyeLine v-if="layer.runtimeVisible" class="icon-sm" aria-hidden="true" />
          <RiEyeOffLine v-else class="icon-sm" aria-hidden="true" />
        </button>
      </li>
    </ul>
  </aside>
</template>

<style scoped>
.layer-panel {
  position: fixed;
  top: 60px;
  right: 12px;
  z-index: 30;
  width: min(296px, calc(100vw - 24px));
  max-height: min(440px, calc(100vh - 132px));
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
  align-items: baseline;
  gap: 6px;
}

.panel-title {
  margin: 0;
  font-size: var(--text-section);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.panel-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.panel-header-actions {
  display: flex;
  align-items: center;
  gap: 4px;
}

.text-action-btn {
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  font-size: var(--text-meta);
  padding: 4px 6px;
  min-height: 24px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.text-action-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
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

.icon-action-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.icon-sm {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
}

.panel-empty {
  padding: 20px 12px;
  text-align: center;
  color: var(--color-text-secondary);
  font-size: var(--text-body);
}

.layer-list {
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
}

.layer-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 12px;
  border-bottom: 1px solid var(--color-border);
  transition: background-color var(--transition-fast);
}

.layer-row:last-child {
  border-bottom: none;
}

.layer-row:hover {
  background: var(--color-surface-hover);
}

.layer-row.is-hidden .layer-name {
  color: var(--color-text-secondary);
}

.layer-swatch {
  width: 10px;
  height: 10px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--color-border);
  flex-shrink: 0;
}

.layer-name {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--text-control);
  color: var(--color-foreground);
}

.layer-prim-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}
</style>
