<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiBookmarkLine,
  RiChat3Line,
  RiFullscreenExitLine,
  RiFullscreenLine,
  RiHand,
  RiRulerLine,
  RiSearchLine,
  RiZoomInLine,
} from '@remixicon/vue';
import type { ViewerTool } from '@xcad/sdk';
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { Button } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

const props = withDefaults(
  defineProps<{
    isFullscreen?: boolean;
    activeTool?: ViewerTool;
    measureActive?: boolean;
    markupActive?: boolean;
    captureModeActive?: boolean;
    searchPanelOpen?: boolean;
    bookmarkPanelOpen?: boolean;
  }>(),
  {
    isFullscreen: false,
    activeTool: 'pan',
    measureActive: false,
    markupActive: false,
    captureModeActive: false,
    searchPanelOpen: false,
    bookmarkPanelOpen: false,
  },
);

const emit = defineEmits<{
  'toggle-fullscreen': [];
  'fit-extents': [];
  'toggle-zoom-window': [];
  'select-pan': [];
  'toggle-measure': [];
  'toggle-markup': [];
  'toggle-search': [];
  'toggle-bookmarks': [];
}>();

const isPanActive = computed<boolean>(
  () =>
    props.activeTool === 'pan' &&
    !props.measureActive &&
    !props.markupActive &&
    !props.captureModeActive &&
    !props.searchPanelOpen &&
    !props.bookmarkPanelOpen,
);

type RailEmitEvent =
  | 'toggle-fullscreen'
  | 'fit-extents'
  | 'toggle-zoom-window'
  | 'select-pan'
  | 'toggle-measure'
  | 'toggle-markup'
  | 'toggle-search'
  | 'toggle-bookmarks';

function handleRailClick(ev: MouseEvent, eventName: RailEmitEvent): void {
  if ((eventName === 'toggle-fullscreen' || ev.detail > 0) && ev.currentTarget instanceof HTMLElement) {
    ev.currentTarget.blur();
  }
  switch (eventName) {
    case 'toggle-fullscreen':
      emit('toggle-fullscreen');
      break;
    case 'fit-extents':
      emit('fit-extents');
      break;
    case 'toggle-zoom-window':
      emit('toggle-zoom-window');
      break;
    case 'select-pan':
      emit('select-pan');
      break;
    case 'toggle-measure':
      emit('toggle-measure');
      break;
    case 'toggle-markup':
      emit('toggle-markup');
      break;
    case 'toggle-search':
      emit('toggle-search');
      break;
    case 'toggle-bookmarks':
      emit('toggle-bookmarks');
      break;
  }
}
const railToolbarRef = ref<InstanceType<typeof FloatingToolbar> | null>(null);
let railResizeObserver: ResizeObserver | null = null;

function publishLeftRailTop(): void {
  if (typeof document === 'undefined') return;
  const el =
    railToolbarRef.value?.el ??
    (railToolbarRef.value?.$el instanceof HTMLElement ? railToolbarRef.value.$el : null);
  if (!el) return;
  const topPx = Math.max(0, Math.round(el.getBoundingClientRect().top));
  document.documentElement.style.setProperty('--xcad-left-rail-top', `${topPx}px`);
}

onMounted(() => {
  publishLeftRailTop();
  const el =
    railToolbarRef.value?.el ??
    (railToolbarRef.value?.$el instanceof HTMLElement ? railToolbarRef.value.$el : null);
  if (el && typeof ResizeObserver !== 'undefined') {
    railResizeObserver = new ResizeObserver(() => {
      publishLeftRailTop();
    });
    railResizeObserver.observe(el);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', publishLeftRailTop, { passive: true });
  }
});

onBeforeUnmount(() => {
  railResizeObserver?.disconnect();
  railResizeObserver = null;
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', publishLeftRailTop);
  }
  if (typeof document !== 'undefined') {
    document.documentElement.style.removeProperty('--xcad-left-rail-top');
  }
});
</script>

<template>
  <FloatingToolbar
    ref="railToolbarRef"
    orientation="vertical"
    label="画布工具栏"
    class="fixed left-3 top-1/2 -translate-y-1/2 z-20 max-h-[calc(100dvh-136px)] overflow-y-auto xcad-rail-scroller max-[640px]:left-2 max-[640px]:p-0.5"
    data-testid="left-tool-rail"
  >
    <!-- Group 1: 视图控制 -->
    <Button
      variant="rail"
      size="rail"
      :data-fullscreen="isFullscreen ? 'true' : 'false'"
      :aria-label="isFullscreen ? '退出全屏' : '全屏'"
      data-testid="tool-fullscreen"
      @click="handleRailClick($event, 'toggle-fullscreen')"
    >
      <RiFullscreenExitLine v-if="isFullscreen" class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <RiFullscreenLine v-else class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">全屏</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      aria-label="全图"
      data-testid="tool-fit"
      @click="handleRailClick($event, 'fit-extents')"
    >
      <RiAspectRatioLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">全图</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="activeTool === 'zoom-window' && !searchPanelOpen && !bookmarkPanelOpen"
      aria-label="放大"
      data-testid="tool-zoom-window"
      @click="handleRailClick($event, 'toggle-zoom-window')"
    >
      <RiZoomInLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">放大</span>
    </Button>

    <ToolbarSeparator orientation="horizontal" />

    <!-- Group 2: 交互与审阅 -->
    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="isPanActive"
      aria-label="平移"
      data-testid="tool-pan"
      @click="handleRailClick($event, 'select-pan')"
    >
      <RiHand class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">平移</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="measureActive"
      aria-label="测量"
      data-testid="tool-measure"
      @click="handleRailClick($event, 'toggle-measure')"
    >
      <RiRulerLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">测量</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="markupActive"
      aria-label="批注"
      data-testid="tool-markup"
      @click="handleRailClick($event, 'toggle-markup')"
    >
      <RiChat3Line class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">批注</span>
    </Button>

    <ToolbarSeparator orientation="horizontal" />

    <!-- Group 3: 定位与标记 -->
    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="searchPanelOpen"
      aria-label="查找"
      data-testid="tool-search"
      @click="handleRailClick($event, 'toggle-search')"
    >
      <RiSearchLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">查找</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="bookmarkPanelOpen"
      aria-label="书签"
      data-testid="tool-bookmarks"
      @click="handleRailClick($event, 'toggle-bookmarks')"
    >
      <RiBookmarkLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">书签</span>
    </Button>
  </FloatingToolbar>
</template>
