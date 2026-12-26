<script setup lang="ts">
import {
  RiEyeLine,
  RiEyeOffLine,
  RiSearchLine,
  RiStackLine,
} from '@remixicon/vue';
import type { BackgroundTheme, ViewerLayerState } from '@xcad/sdk';
import { computed, nextTick, ref, watch } from 'vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

const props = withDefaults(
  defineProps<{
    open: boolean;
    layers: readonly ViewerLayerState[];
    theme: BackgroundTheme;
    suppressOpenFocus?: boolean;
  }>(),
  {
    suppressOpenFocus: false,
  },
);

const emit = defineEmits<{
  close: [];
  toggleLayer: [layerId: number, visible: boolean];
  showAll: [];
  hideAll: [];
}>();

const filterInputRef = ref<InstanceType<typeof Input> | null>(null);
const filterKeyword = ref<string>('');

const visibleCount = computed(() => props.layers.filter((l) => l.runtimeVisible).length);

const filteredLayers = computed(() => {
  const needle = filterKeyword.value.trim().toLowerCase();
  if (!needle) return props.layers;
  return props.layers.filter((l) => l.name.toLowerCase().includes(needle));
});

function handleFilterKeyDown(ev: KeyboardEvent): void {
  if (ev.isComposing) return;
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    if (filterKeyword.value.length > 0) {
      filterKeyword.value = '';
      filterInputRef.value?.focus();
    } else {
      emit('close');
    }
  }
}

watch(
  () => props.open,
  async (isOpen) => {
    if (!isOpen) {
      filterKeyword.value = '';
      return;
    }
    if (props.suppressOpenFocus || props.layers.length === 0) return;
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
    filterInputRef.value?.focus();
  },
  { immediate: true },
);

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
    title="图层列表"
    title-id="layer-panel-title"
    close-label="关闭图层列表"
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

    <!-- Pinned Layer Filter Input -->
    <div
      v-if="layers.length > 0"
      class="flex items-center px-3 py-2 border-b border-border-subtle shrink-0"
    >
      <Input
        ref="filterInputRef"
        v-model="filterKeyword"
        clearable
        clear-label="清除图层筛选"
        clear-test-id="layer-filter-clear"
        placeholder="筛选图层名称…"
        aria-label="筛选图层"
        data-testid="layer-filter-input"
        @keydown="handleFilterKeyDown"
      >
        <template #prefix>
          <RiSearchLine class="w-[14px] h-[14px]" aria-hidden="true" />
        </template>
      </Input>
    </div>

    <ScrollArea class="flex-1 min-h-0 flex flex-col">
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
    </ScrollArea>
  </FloatingPanel>
</template>
