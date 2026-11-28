<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiContrast2Line,
  RiStackLine,
  RiZoomInLine,
} from '@remixicon/vue';
import { computed, nextTick, ref, watch } from 'vue';

const props = defineProps<{
  open: boolean;
  x: number;
  y: number;
}>();

const emit = defineEmits<{
  close: [];
  fit: [];
  zoomWindow: [];
  toggleBackground: [];
  toggleLayers: [];
}>();

const menuRef = ref<HTMLDivElement | null>(null);

const clampedStyle = computed(() => {
  const maxW = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const maxH = typeof window !== 'undefined' ? window.innerHeight : 720;
  const left = Math.max(8, Math.min(props.x, maxW - 196));
  const top = Math.max(8, Math.min(props.y, maxH - 176));
  return { left: `${left}px`, top: `${top}px` };
});

watch(
  () => props.open,
  async (isOpen) => {
    if (isOpen) {
      await nextTick();
      const firstBtn = menuRef.value?.querySelector<HTMLButtonElement>('button');
      firstBtn?.focus();
    }
  },
);

function selectAndClose(action: 'fit' | 'zoomWindow' | 'toggleBackground' | 'toggleLayers'): void {
  if (action === 'fit') emit('fit');
  if (action === 'zoomWindow') emit('zoomWindow');
  if (action === 'toggleBackground') emit('toggleBackground');
  if (action === 'toggleLayers') emit('toggleLayers');
  emit('close');
}
</script>

<template>
  <div
    v-if="open"
    ref="menuRef"
    class="context-menu"
    role="menu"
    aria-label="画布快捷菜单"
    data-testid="canvas-context-menu"
    :style="clampedStyle"
  >
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      data-testid="ctx-fit"
      @click="selectAndClose('fit')"
    >
      <RiAspectRatioLine class="icon-sm" aria-hidden="true" />
      <span>全图显示</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      data-testid="ctx-zoom-window"
      @click="selectAndClose('zoomWindow')"
    >
      <RiZoomInLine class="icon-sm" aria-hidden="true" />
      <span>窗口放大</span>
    </button>
    <div class="menu-divider" role="separator"></div>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      data-testid="ctx-toggle-bg"
      @click="selectAndClose('toggleBackground')"
    >
      <RiContrast2Line class="icon-sm" aria-hidden="true" />
      <span>切换深浅底色</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      data-testid="ctx-layers"
      @click="selectAndClose('toggleLayers')"
    >
      <RiStackLine class="icon-sm" aria-hidden="true" />
      <span>图层管理</span>
    </button>
  </div>
</template>

<style scoped>
.context-menu {
  position: fixed;
  z-index: 40;
  min-width: 176px;
  padding: 4px;
  display: flex;
  flex-direction: column;
  gap: 2px;
  background: var(--color-surface-elevated);
  backdrop-filter: blur(16px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-window);
}

.menu-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  padding: 6px 10px;
  border: none;
  background: transparent;
  color: var(--color-foreground);
  font-size: var(--text-control);
  text-align: left;
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast);
}

.menu-item:hover {
  background: var(--color-surface-hover);
}

.menu-divider {
  height: 1px;
  margin: 2px 4px;
  background: var(--color-border);
}

.icon-sm {
  width: 15px;
  height: 15px;
  color: var(--color-text-secondary);
  flex-shrink: 0;
}
</style>
