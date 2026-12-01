<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiContrast2Line,
  RiStackLine,
  RiZoomInLine,
} from '@remixicon/vue';
import { ContextMenu, ContextMenuItem, ContextMenuSeparator } from './ui/context-menu';

defineProps<{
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

function selectAndClose(
  action: 'fit' | 'zoomWindow' | 'toggleBackground' | 'toggleLayers',
): void {
  if (action === 'fit') emit('fit');
  if (action === 'zoomWindow') emit('zoomWindow');
  if (action === 'toggleBackground') emit('toggleBackground');
  if (action === 'toggleLayers') emit('toggleLayers');
  emit('close');
}
</script>

<template>
  <ContextMenu
    :open="open"
    :x="x"
    :y="y"
    label="画布快捷菜单"
    data-testid="canvas-context-menu"
    @close="emit('close')"
  >
    <ContextMenuItem data-testid="ctx-fit" @select="selectAndClose('fit')">
      <RiAspectRatioLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>全图显示</span>
    </ContextMenuItem>
    <ContextMenuItem data-testid="ctx-zoom-window" @select="selectAndClose('zoomWindow')">
      <RiZoomInLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>窗口放大</span>
    </ContextMenuItem>
    <ContextMenuSeparator />
    <ContextMenuItem data-testid="ctx-toggle-bg" @select="selectAndClose('toggleBackground')">
      <RiContrast2Line class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>切换深浅底色</span>
    </ContextMenuItem>
    <ContextMenuItem data-testid="ctx-layers" @select="selectAndClose('toggleLayers')">
      <RiStackLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>图层管理</span>
    </ContextMenuItem>
  </ContextMenu>
</template>
