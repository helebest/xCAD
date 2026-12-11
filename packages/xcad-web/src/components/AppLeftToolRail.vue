<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiBookmarkLine,
  RiChat3Line,
  RiCrosshair2Line,
  RiFullscreenExitLine,
  RiFullscreenLine,
  RiHand,
  RiRulerLine,
  RiSearchLine,
  RiZoomInLine,
} from '@remixicon/vue';
import type { ViewerTool } from '@xcad/sdk';
import { computed } from 'vue';
import { Button } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

const props = withDefaults(
  defineProps<{
    isFullscreen?: boolean;
    activeTool?: ViewerTool;
    measureActive?: boolean;
    markupActive?: boolean;
    captureModeActive?: boolean;
    snapActive?: boolean;
    searchPanelOpen?: boolean;
    bookmarkPanelOpen?: boolean;
  }>(),
  {
    isFullscreen: false,
    activeTool: 'pan',
    measureActive: false,
    markupActive: false,
    captureModeActive: false,
    snapActive: false,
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
  'toggle-snap': [];
  'toggle-search': [];
  'toggle-bookmarks': [];
}>();

const isPanActive = computed<boolean>(
  () =>
    props.activeTool === 'pan' &&
    !props.measureActive &&
    !props.markupActive &&
    !props.captureModeActive,
);
</script>

<template>
  <FloatingToolbar
    orientation="vertical"
    label="画布工具栏"
    class="fixed left-3 top-1/2 -translate-y-1/2 z-20 max-h-[calc(100dvh-136px)] overflow-y-auto xcad-rail-scroller max-[640px]:left-2 max-[640px]:p-0.5"
    data-testid="left-tool-rail"
  >
    <!-- Group 1: 视图控制 -->
    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="isFullscreen"
      :aria-label="isFullscreen ? '退出全屏' : '全屏'"
      data-testid="tool-fullscreen"
      @click="emit('toggle-fullscreen')"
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
      @click="emit('fit-extents')"
    >
      <RiAspectRatioLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">全图</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="activeTool === 'zoom-window'"
      aria-label="放大"
      data-testid="tool-zoom-window"
      @click="emit('toggle-zoom-window')"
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
      @click="emit('select-pan')"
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
      @click="emit('toggle-measure')"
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
      @click="emit('toggle-markup')"
    >
      <RiChat3Line class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">批注</span>
    </Button>

    <Button
      variant="rail"
      size="rail"
      active-tone="focus"
      :pressed="snapActive"
      aria-label="捕捉"
      data-testid="tool-snap"
      @click="emit('toggle-snap')"
    >
      <RiCrosshair2Line class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">捕捉</span>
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
      @click="emit('toggle-search')"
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
      @click="emit('toggle-bookmarks')"
    >
      <RiBookmarkLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
      <span class="rail-label whitespace-nowrap leading-tight">书签</span>
    </Button>
  </FloatingToolbar>
</template>
