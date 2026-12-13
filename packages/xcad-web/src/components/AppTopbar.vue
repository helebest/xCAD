<script setup lang="ts">
import {
  RiAddLine,
  RiEqualizerLine,
  RiPrinterLine,
  RiSplitCellsHorizontal,
  RiStackLine,
} from '@remixicon/vue';
import type { CollabConnectionState, LayoutDto, ReviewerRole } from '@xcad/sdk';
import { onMounted, onUnmounted, ref } from 'vue';
import ReviewerIdentityCapsule from './ReviewerIdentityCapsule.vue';
import XCadLogo from './XCadLogo.vue';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

export type ActiveAppView = 'library' | 'workbench';

withDefaults(
  defineProps<{
    activeView: ActiveAppView;
    activeDrawingTitle?: string | null;
    activeDrawingRevNo?: number | null;
    layouts?: readonly LayoutDto[];
    activeLayoutId?: string | null;
    visibleLayerCount?: number;
    totalLayerCount?: number;
    layerPanelOpen?: boolean;
    compareActive?: boolean;
    comparePanelOpen?: boolean;
    printActive?: boolean;
    settingsOpen?: boolean;
    authMode: 'open' | 'bearer' | string;
    userName: string;
    userRole: ReviewerRole;
    userSub: string;
    peerCount: number;
    connectionState: CollabConnectionState;
  }>(),
  {
    activeDrawingTitle: null,
    activeDrawingRevNo: null,
    layouts: () => [],
    activeLayoutId: null,
    visibleLayerCount: 0,
    totalLayerCount: 0,
    layerPanelOpen: false,
    compareActive: false,
    comparePanelOpen: false,
    printActive: false,
    settingsOpen: false,
  },
);

const emit = defineEmits<{
  'update:activeView': [view: ActiveAppView];
  selectLayout: [layout: LayoutDto];
  toggleLayers: [];
  toggleCompare: [];
  openPrint: [];
  openSettings: [];
  addDrawing: [];
  updateIdentity: [payload: { userName: string; userRole: ReviewerRole }];
}>();

const topbarRef = ref<HTMLElement | null>(null);
let topbarResizeObserver: ResizeObserver | null = null;

function syncTopbarOffset(): void {
  if (typeof document === 'undefined' || !topbarRef.value) return;
  const rect = topbarRef.value.getBoundingClientRect();
  if (rect.bottom > 0) {
    document.documentElement.style.setProperty(
      '--xcad-topbar-offset',
      `${Math.ceil(rect.bottom + 8)}px`,
    );
  }
}

onMounted(() => {
  syncTopbarOffset();
  if (typeof ResizeObserver !== 'undefined' && topbarRef.value) {
    topbarResizeObserver = new ResizeObserver(() => {
      syncTopbarOffset();
    });
    topbarResizeObserver.observe(topbarRef.value);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', syncTopbarOffset);
  }
});

onUnmounted(() => {
  topbarResizeObserver?.disconnect();
  topbarResizeObserver = null;
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', syncTopbarOffset);
  }
  if (typeof document !== 'undefined') {
    document.documentElement.style.removeProperty('--xcad-topbar-offset');
  }
});
</script>

<template>
  <header
    ref="topbarRef"
    class="fixed top-3 left-3 right-3 z-40 flex items-center justify-between gap-2 pointer-events-none max-[860px]:flex-wrap max-[640px]:top-2 max-[640px]:left-2 max-[640px]:right-2 max-[640px]:gap-1.5"
    data-testid="app-topbar"
  >
    <!-- Left: Brand Lockup + Primary View Tabs + Strict Single-Drawing Info -->
    <FloatingToolbar
      label="主导航与图纸信息"
      class="shrink min-w-0 max-w-[min(560px,calc(100vw-24px))] max-[640px]:max-w-full"
    >
      <div class="inline-flex items-center px-1.5 shrink-0">
        <XCadLogo variant="horizontal" :size="22" />
      </div>

      <ToolbarSeparator />

      <Button
        variant="ghost"
        size="md"
        :pressed="activeView === 'library'"
        class="shrink-0"
        data-testid="nav-tab-library"
        @click="emit('update:activeView', 'library')"
      >
        图纸库
      </Button>
      <Button
        variant="ghost"
        size="md"
        :pressed="activeView === 'workbench'"
        class="shrink-0"
        data-testid="nav-tab-workbench"
        @click="emit('update:activeView', 'workbench')"
      >
        审阅台
      </Button>

      <template v-if="activeView === 'workbench' && activeDrawingTitle">
        <ToolbarSeparator />
        <div
          class="inline-flex items-center gap-1.5 px-1.5 shrink min-w-0 max-w-[220px] max-[1024px]:max-w-[140px]"
          data-testid="active-drawing-info"
        >
          <span
            class="text-control font-medium text-foreground truncate"
            :title="activeDrawingTitle"
            data-testid="active-drawing-title"
          >
            {{ activeDrawingTitle }}
          </span>
          <slot name="revision-badge">
            <Badge mono data-testid="active-drawing-version">V{{ activeDrawingRevNo ?? 1 }}</Badge>
          </slot>
        </div>
      </template>
    </FloatingToolbar>

    <!-- Center: Model / Layout Segmented Switcher (Workbench only) -->
    <FloatingToolbar
      v-if="activeView === 'workbench' && (layouts?.length ?? 0) > 0"
      label="布局切换"
      class="layout-capsule min-w-0 shrink overflow-x-auto max-w-[min(320px,calc(100vw-160px))] max-[860px]:order-3 max-[860px]:max-w-[calc(100vw-24px)]"
      data-testid="layout-switcher"
    >
      <Button
        v-for="lay in layouts"
        :key="lay.layoutId"
        variant="ghost"
        size="md"
        :pressed="lay.layoutId === activeLayoutId"
        :data-testid="`layout-btn-${lay.name}`"
        @click="emit('selectLayout', lay)"
      >
        {{ lay.name }}
      </Button>
    </FloatingToolbar>

    <!-- Right: Contextual Actions + Reviewer Identity -->
    <div
      class="pointer-events-auto flex items-center gap-1.5 shrink-0 max-[640px]:max-w-full max-[640px]:flex-wrap"
    >
      <template v-if="activeView === 'workbench'">
        <Button
          variant="capsule"
          size="md"
          :pressed="layerPanelOpen"
          aria-label="图层管理"
          :aria-expanded="layerPanelOpen"
          class="min-h-[38px] px-2.5 py-1"
          data-testid="btn-layer-manager"
          @click="emit('toggleLayers')"
        >
          <RiStackLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="max-[1024px]:hidden">图层</span>
          <span
            class="font-mono text-meta tabular-nums"
            :class="layerPanelOpen ? 'text-accent-foreground' : 'text-text-secondary'"
            data-testid="layer-count-badge"
          >
            {{ visibleLayerCount }}/{{ totalLayerCount }}
          </span>
        </Button>

        <Button
          variant="capsule"
          size="md"
          :pressed="compareActive"
          aria-label="版本对比"
          :aria-expanded="comparePanelOpen"
          class="min-h-[38px] px-2.5 py-1"
          data-testid="btn-compare-drawings"
          @click="emit('toggleCompare')"
        >
          <RiSplitCellsHorizontal class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="max-[1024px]:hidden">版本对比</span>
        </Button>

        <Button
          variant="capsule"
          size="md"
          :pressed="printActive"
          aria-label="导出打印"
          class="min-h-[38px] px-2.5 py-1"
          data-testid="btn-export-print"
          @click="emit('openPrint')"
        >
          <RiPrinterLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="max-[1024px]:hidden">导出打印</span>
        </Button>

        <Button
          variant="capsule"
          size="md"
          :pressed="settingsOpen"
          aria-label="显示设置"
          :aria-expanded="settingsOpen"
          class="min-h-[38px] px-2.5 py-1"
          data-testid="btn-display-settings"
          @click="emit('openSettings')"
        >
          <RiEqualizerLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="max-[1024px]:hidden">显示设置</span>
        </Button>
      </template>

      <template v-else>
        <Button
          variant="primary"
          size="md"
          class="min-h-[38px] px-3 py-1 rounded-md shadow-capsule"
          data-testid="btn-add-drawing"
          @click="emit('addDrawing')"
        >
          <RiAddLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span>添加图纸</span>
        </Button>
      </template>

      <ReviewerIdentityCapsule
        :auth-mode="authMode"
        :user-name="userName"
        :user-role="userRole"
        :user-sub="userSub"
        :peer-count="peerCount"
        :connection-state="connectionState"
        @update-identity="emit('updateIdentity', $event)"
      />
    </div>
  </header>
</template>

<style scoped>
.layout-capsule {
  scrollbar-width: none;
}

.layout-capsule::-webkit-scrollbar {
  display: none;
}
</style>
