<script setup lang="ts">
import { RiChat3Line, RiRulerLine } from '@remixicon/vue';
import { ContextMenu, ContextMenuItem } from './ui/context-menu';

defineProps<{
  open: boolean;
  x: number;
  y: number;
}>();

const emit = defineEmits<{
  close: [];
  measure: [];
  markup: [];
}>();

function selectAndClose(action: 'measure' | 'markup'): void {
  if (action === 'measure') emit('measure');
  if (action === 'markup') emit('markup');
  emit('close');
}
</script>

<template>
  <ContextMenu
    :open="open"
    :x="x"
    :y="y"
    label="画布快捷菜单"
    class="min-w-[144px]"
    data-testid="canvas-context-menu"
    @close="emit('close')"
  >
    <ContextMenuItem data-testid="ctx-measure" @select="selectAndClose('measure')">
      <RiRulerLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>测量</span>
    </ContextMenuItem>
    <ContextMenuItem data-testid="ctx-markup" @select="selectAndClose('markup')">
      <RiChat3Line class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
      <span>批注</span>
    </ContextMenuItem>
  </ContextMenu>
</template>
