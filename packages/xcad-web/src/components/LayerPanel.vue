<script setup lang="ts">
import { RiEyeLine, RiEyeOffLine, RiSearchLine, RiStackLine } from '@remixicon/vue';
import type { BackgroundTheme, ViewerLayerState } from '@xcad/sdk';
import { computed, ref } from 'vue';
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

const activeTab = ref<'layers' | 'xrefs'>('layers');
const filterKeyword = ref<string>('');

const visibleCount = computed(() => props.layers.filter((l) => l.runtimeVisible).length);

const filteredLayers = computed(() => {
  const needle = filterKeyword.value.trim().toLowerCase();
  if (!needle) return props.layers;
  return props.layers.filter((l) => l.name.toLowerCase().includes(needle));
});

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
    <template #icon>
      <RiStackLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono data-testid="layer-visible-ratio">
        {{ visibleCount }}/{{ layers.length }}
      </Badge>
    </template>

    <template #actions>
      <Button
        v-if="activeTab === 'layers'"
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        data-testid="layers-show-all"
        @click="emit('showAll')"
      >
        全显
      </Button>
      <Button
        v-if="activeTab === 'layers'"
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        data-testid="layers-hide-all"
        @click="emit('hideAll')"
      >
        全隐
      </Button>
    </template>

    <!-- Pinned Layers | Xrefs Tabs -->
    <div
      class="flex items-center gap-1 px-3 py-1.5 border-b border-border-subtle bg-surface-dim shrink-0"
      role="tablist"
      aria-label="图层与外部参照切换"
    >
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'layers'"
        class="flex-1 min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
        :class="
          activeTab === 'layers'
            ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
            : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
        "
        data-testid="layer-tab-layers"
        @click="activeTab = 'layers'"
      >
        图层 ({{ layers.length }})
      </button>
      <button
        type="button"
        role="tab"
        :aria-selected="activeTab === 'xrefs'"
        class="flex-1 min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
        :class="
          activeTab === 'xrefs'
            ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
            : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
        "
        data-testid="layer-tab-xrefs"
        @click="activeTab = 'xrefs'"
      >
        外部参照
      </button>
    </div>

    <!-- Pinned Layer Filter Input -->
    <div
      v-if="activeTab === 'layers' && layers.length > 0"
      class="px-3 py-2 border-b border-border-subtle shrink-0"
    >
      <div class="relative flex items-center">
        <RiSearchLine
          class="w-[14px] h-[14px] text-text-muted absolute left-2 pointer-events-none"
          aria-hidden="true"
        />
        <input
          v-model="filterKeyword"
          type="search"
          placeholder="筛选图层名称…"
          aria-label="筛选图层名称"
          class="w-full h-7 pl-7 pr-2 bg-surface border border-border rounded-sm text-meta text-foreground placeholder:text-text-muted outline-none focus:outline-none focus:border-focus-accent-border"
          data-testid="layer-filter-input"
        />
      </div>
    </div>

    <ScrollArea class="flex-1 min-h-0 flex flex-col">
    <template v-if="activeTab === 'layers'">
      <div v-if="layers.length === 0" class="px-3 py-5 text-center text-body text-text-secondary">
        尚未加载图纸图层
      </div>

      <div
        v-else-if="filteredLayers.length === 0"
        class="px-3 py-5 text-center text-meta text-text-secondary"
      >
        未找到匹配图层
      </div>

      <div v-else class="flex-1">
        <ul class="m-0 p-0 list-none divide-y divide-border-subtle" role="list">
          <li
            v-for="layer in filteredLayers"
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
      </div>
    </template>

    <div
      v-else
      class="px-4 py-8 text-center flex flex-col items-center gap-1.5"
      data-testid="layer-xref-empty"
    >
      <p class="m-0 text-control font-medium text-foreground">外部参照解析与管理待实现</p>
      <p class="m-0 text-meta text-text-secondary">需后端 Xref 依赖图与挂载协议支持，当前仅展示主图图层</p>
    </div>
    </ScrollArea>
  </FloatingPanel>
</template>
