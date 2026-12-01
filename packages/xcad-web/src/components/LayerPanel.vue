<script setup lang="ts">
import { RiEyeLine, RiEyeOffLine } from '@remixicon/vue';
import type { BackgroundTheme, ViewerLayerState } from '@xcad/sdk';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';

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
  <FloatingPanel
    :open="open"
    title="图层管理"
    title-id="layer-panel-title"
    close-label="关闭图层管理"
    close-test-id="layers-close"
    placement="top-right"
    data-testid="layer-panel"
    @close="emit('close')"
  >
    <template #title-meta>
      <Badge mono>
        {{ layers.filter((l) => l.runtimeVisible).length }}/{{ layers.length }}
      </Badge>
    </template>

    <template #actions>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        data-testid="layers-show-all"
        @click="emit('showAll')"
      >
        全显
      </Button>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        data-testid="layers-hide-all"
        @click="emit('hideAll')"
      >
        全隐
      </Button>
    </template>

    <div v-if="layers.length === 0" class="px-3 py-5 text-center text-body text-text-secondary">
      尚未加载图纸图层
    </div>

    <ScrollArea v-else class="flex-1">
      <ul class="m-0 p-0 list-none divide-y divide-border" role="list">
        <li
          v-for="layer in layers"
          :key="layer.layerId"
          class="flex items-center gap-2 px-3 py-1.5 transition-colors duration-150 ease-out hover:bg-surface-hover"
          :data-testid="`layer-row-${layer.name}`"
        >
          <span
            class="w-2.5 h-2.5 rounded-sm border border-border shrink-0"
            :style="{ backgroundColor: swatchColor(layer) }"
            aria-hidden="true"
          ></span>
          <span
            class="flex-1 min-w-0 truncate text-control"
            :class="layer.runtimeVisible ? 'text-foreground' : 'text-text-secondary'"
            :title="layer.name"
          >
            {{ layer.name }}
          </span>
          <Badge mono>{{ layer.primCount }}</Badge>
          <IconButton
            :label="`${layer.runtimeVisible ? '隐藏' : '显示'}图层 ${layer.name}`"
            :pressed="layer.runtimeVisible"
            variant="subtle"
            class="min-w-[26px] min-h-[26px]"
            :data-testid="`layer-toggle-${layer.name}`"
            @click="emit('toggleLayer', layer.layerId, !layer.runtimeVisible)"
          >
            <RiEyeLine v-if="layer.runtimeVisible" class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
            <RiEyeOffLine v-else class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          </IconButton>
        </li>
      </ul>
    </ScrollArea>
  </FloatingPanel>
</template>
