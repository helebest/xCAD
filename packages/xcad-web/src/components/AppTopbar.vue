<script setup lang="ts">
import {
  RiAddLine,
  RiArrowLeftSLine,
  RiArrowRightSLine,
  RiEqualizerLine,
  RiPrinterLine,
  RiSplitCellsHorizontal,
  RiStackLine,
} from '@remixicon/vue';
import type { CollabConnectionState, LayoutDto, ReviewerRole } from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import ReviewerIdentityCapsule from './ReviewerIdentityCapsule.vue';
import XCadLogo from './XCadLogo.vue';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';
import { Tooltip } from './ui/tooltip';

export type ActiveAppView = 'library' | 'workbench';

const props = withDefaults(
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
const layoutTablistRef = ref<HTMLElement | null>(null);
const layoutOverflow = ref(false);
const canScrollLayoutPrev = ref(false);
const canScrollLayoutNext = ref(false);

let topbarResizeObserver: ResizeObserver | null = null;
let layoutResizeObserver: ResizeObserver | null = null;

const hasBackgroundDrawing = computed(
  () => props.activeView === 'library' && Boolean(props.activeDrawingTitle),
);

const workbenchNavTooltip = computed(() =>
  hasBackgroundDrawing.value
    ? `返回当前审阅：${props.activeDrawingTitle}`
    : '切换至审阅台',
);

const LONG_TITLE_THRESHOLD = 22;
const LONG_TITLE_TAIL_LEN = 10;

const hasWorkbenchCenter = computed(
  () =>
    props.activeView === 'workbench' &&
    (Boolean(props.activeDrawingTitle) || (props.layouts?.length ?? 0) > 0),
);

const splitDrawingTitle = computed<{ head: string; tail: string } | null>(() => {
  const raw = props.activeDrawingTitle;
  if (!raw) return null;
  const chars = Array.from(raw);
  if (chars.length <= LONG_TITLE_THRESHOLD) return null;
  return {
    head: chars.slice(0, -LONG_TITLE_TAIL_LEN).join(''),
    tail: chars.slice(-LONG_TITLE_TAIL_LEN).join(''),
  };
});

function isActiveLayoutTab(layout: LayoutDto, idx: number): boolean {
  if (props.activeLayoutId && props.layouts.some((l) => l.layoutId === props.activeLayoutId)) {
    return layout.layoutId === props.activeLayoutId;
  }
  return idx === 0;
}

function syncTopbarOffset(): void {
  if (typeof document === 'undefined' || !topbarRef.value) return;
  const rect = topbarRef.value.getBoundingClientRect();
  if (rect.bottom > 0) {
    document.documentElement.style.setProperty(
      '--xcad-topbar-offset',
      `${Math.ceil(rect.bottom + 12)}px`,
    );
  }
}

function syncLayoutOverflow(): void {
  const el = layoutTablistRef.value;
  if (!el) {
    layoutOverflow.value = false;
    canScrollLayoutPrev.value = false;
    canScrollLayoutNext.value = false;
    return;
  }
  const hasOverflow = el.scrollWidth - el.clientWidth > 1;
  layoutOverflow.value = hasOverflow;
  canScrollLayoutPrev.value = hasOverflow && el.scrollLeft > 1;
  canScrollLayoutNext.value = hasOverflow && el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
}

function scrollLayouts(delta: number): void {
  const el = layoutTablistRef.value;
  if (!el) return;
  if (typeof el.scrollBy === 'function') {
    el.scrollBy({ left: delta, behavior: 'smooth' });
  } else {
    el.scrollLeft += delta;
  }
  syncLayoutOverflow();
}

function handleLayoutKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  const list = props.layouts;
  if (!list || list.length === 0) return;

  const container = layoutTablistRef.value;
  const tabs = container ? Array.from(container.querySelectorAll<HTMLElement>('[role="tab"]')) : [];
  const target = ev.target as HTMLElement | null;
  let currentIdx = target ? tabs.indexOf(target) : -1;
  if (currentIdx < 0) {
    currentIdx = list.findIndex((l, i) => isActiveLayoutTab(l, i));
  }
  if (currentIdx < 0) currentIdx = 0;

  let nextIdx: number | null = null;
  if (ev.key === 'ArrowRight') {
    nextIdx = (currentIdx + 1) % list.length;
  } else if (ev.key === 'ArrowLeft') {
    nextIdx = (currentIdx - 1 + list.length) % list.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = list.length - 1;
  }

  if (nextIdx === null) return;
  ev.preventDefault();
  const nextLayout = list[nextIdx];
  if (!nextLayout) return;
  emit('selectLayout', nextLayout);
  const nextTab = tabs[nextIdx];
  if (nextTab) {
    nextTab.focus({ preventScroll: true });
    nextTab.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }
}

function observeLayoutTablist(): void {
  layoutResizeObserver?.disconnect();
  layoutResizeObserver = null;
  if (typeof ResizeObserver !== 'undefined' && layoutTablistRef.value) {
    layoutResizeObserver = new ResizeObserver(() => {
      syncLayoutOverflow();
    });
    layoutResizeObserver.observe(layoutTablistRef.value);
  }
  syncLayoutOverflow();
}

function handleWindowResize(): void {
  syncTopbarOffset();
  syncLayoutOverflow();
}

watch(
  () => [props.activeView, props.layouts.length, layoutTablistRef.value],
  () => {
    void nextTick(() => {
      observeLayoutTablist();
      syncTopbarOffset();
    });
  },
);

onMounted(() => {
  syncTopbarOffset();
  observeLayoutTablist();
  if (typeof ResizeObserver !== 'undefined' && topbarRef.value) {
    topbarResizeObserver = new ResizeObserver(() => {
      syncTopbarOffset();
    });
    topbarResizeObserver.observe(topbarRef.value);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', handleWindowResize);
  }
});

onUnmounted(() => {
  topbarResizeObserver?.disconnect();
  topbarResizeObserver = null;
  layoutResizeObserver?.disconnect();
  layoutResizeObserver = null;
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', handleWindowResize);
  }
  if (typeof document !== 'undefined') {
    document.documentElement.style.removeProperty('--xcad-topbar-offset');
  }
});
</script>

<template>
  <header
    ref="topbarRef"
    class="fixed top-0 inset-x-0 z-40 min-h-12 px-4 py-1.5 bg-surface-elevated backdrop-blur-md border-b border-border flex items-center justify-between gap-3 max-[860px]:flex-wrap max-[640px]:px-2.5 max-[640px]:gap-1.5"
    data-testid="app-topbar"
  >
    <!-- Left Zone: Clickable Brand Lockup + Primary View Navigation -->
    <div class="flex items-center gap-2 shrink-0">
      <Tooltip text="返回图纸库">
        <button
          type="button"
          class="inline-flex items-center px-1 py-0.5 rounded-sm border-0 bg-transparent cursor-pointer hover:bg-surface-hover transition-colors duration-150 ease-out shrink-0"
          aria-label="返回图纸库"
          data-testid="btn-topbar-home"
          @click="emit('update:activeView', 'library')"
        >
          <XCadLogo variant="horizontal" :size="22" />
        </button>
      </Tooltip>

      <ToolbarSeparator />

      <nav aria-label="主导航" class="inline-flex items-center gap-1 shrink-0">
        <Button
          variant="ghost"
          active-tone="neutral"
          size="md"
          :pressed="activeView === 'library'"
          :aria-current="activeView === 'library' ? 'page' : undefined"
          class="min-h-8 px-2.5 shrink-0"
          data-testid="nav-tab-library"
          @click="emit('update:activeView', 'library')"
        >
          图纸库
        </Button>

        <Tooltip :text="workbenchNavTooltip">
          <Button
            variant="ghost"
            active-tone="neutral"
            size="md"
            :pressed="activeView === 'workbench'"
            :aria-current="activeView === 'workbench' ? 'page' : undefined"
            class="min-h-8 px-2.5 shrink-0"
            data-testid="nav-tab-workbench"
            @click="emit('update:activeView', 'workbench')"
          >
            <span>审阅台</span>
            <span
              v-if="hasBackgroundDrawing"
              class="w-1.5 h-1.5 rounded-sm bg-text-secondary shrink-0"
              aria-hidden="true"
              data-testid="workbench-ready-dot"
            ></span>
          </Button>
        </Tooltip>
      </nav>
    </div>

    <!-- Center Zone: Active Drawing Context + Model/Layout Tablist (Workbench only) -->
    <div
      v-if="hasWorkbenchCenter"
      class="flex-1 min-w-0 flex items-center justify-center gap-2.5 max-[860px]:order-3 max-[860px]:basis-full max-[860px]:justify-between"
    >
      <div
        v-if="activeDrawingTitle"
        class="inline-flex items-center gap-1.5 min-w-[72px] xl:min-w-[120px] max-w-[240px] lg:max-w-[340px] xl:max-w-[460px] 2xl:max-w-[580px] max-[860px]:max-w-full shrink"
        data-testid="active-drawing-info"
      >
        <Tooltip
          :text="activeDrawingTitle"
          content-class="max-w-[420px] whitespace-normal break-all"
        >
          <span
            tabindex="0"
            class="inline-flex items-center min-w-0 max-w-full overflow-hidden text-control font-medium text-foreground cursor-default rounded-sm"
            :title="activeDrawingTitle"
            data-testid="active-drawing-title"
          ><template v-if="splitDrawingTitle"><span class="truncate min-w-0">{{ splitDrawingTitle.head }}</span><span class="shrink-0 max-w-full truncate">{{ splitDrawingTitle.tail }}</span></template><span v-else class="truncate min-w-0">{{ activeDrawingTitle }}</span></span>
        </Tooltip>
        <span class="shrink-0 inline-flex items-center">
          <slot name="revision-badge">
            <Badge mono data-testid="active-drawing-version">V{{ activeDrawingRevNo ?? 1 }}</Badge>
          </slot>
        </span>
      </div>

      <div
        v-if="(layouts?.length ?? 0) > 0"
        class="inline-flex items-center min-w-0 shrink rounded-md border border-border bg-surface-dim p-0.5 max-w-[min(360px,calc(100vw-160px))] max-[860px]:max-w-full"
        data-testid="layout-switcher"
      >
        <button
          v-if="layoutOverflow"
          type="button"
          class="inline-flex items-center justify-center w-6 h-7 shrink-0 rounded-sm border-0 bg-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer transition-colors duration-150 ease-out"
          aria-label="向左滚动布局"
          :disabled="!canScrollLayoutPrev"
          data-testid="layout-scroll-prev"
          @click="scrollLayouts(-120)"
        >
          <RiArrowLeftSLine class="w-3.5 h-3.5" aria-hidden="true" />
        </button>

        <div
          ref="layoutTablistRef"
          role="tablist"
          aria-label="模型与布局切换"
          class="layout-capsule inline-flex items-center gap-0.5 min-w-[84px] max-[480px]:min-w-0 p-0.5 overflow-x-auto"
          @scroll="syncLayoutOverflow"
          @keydown="handleLayoutKeyDown"
        >
          <Button
            v-for="(lay, idx) in layouts"
            :key="lay.layoutId"
            variant="ghost"
            active-tone="neutral"
            size="sm"
            role="tab"
            :aria-selected="lay.layoutId === activeLayoutId ? 'true' : 'false'"
            :tabindex="isActiveLayoutTab(lay, idx) ? 0 : -1"
            :data-testid="`layout-btn-${lay.name}`"
            class="min-h-7 px-2.5 text-control shrink-0"
            @click="emit('selectLayout', lay)"
          >
            {{ lay.name }}
          </Button>
        </div>

        <button
          v-if="layoutOverflow"
          type="button"
          class="inline-flex items-center justify-center w-6 h-7 shrink-0 rounded-sm border-0 bg-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer transition-colors duration-150 ease-out"
          aria-label="向右滚动布局"
          :disabled="!canScrollLayoutNext"
          data-testid="layout-scroll-next"
          @click="scrollLayouts(120)"
        >
          <RiArrowRightSLine class="w-3.5 h-3.5" aria-hidden="true" />
        </button>
      </div>
    </div>

    <!-- Right Zone: Contextual Actions + Reviewer Identity -->
    <div class="flex items-center gap-2 shrink-0 max-[640px]:gap-1.5">
      <template v-if="activeView === 'workbench'">
        <FloatingToolbar :capsule="false" label="审阅台顶栏工具" class="gap-1.5">
          <Tooltip text="图层管理">
            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="layerPanelOpen"
              aria-label="图层管理"
              :aria-expanded="layerPanelOpen"
              class="min-h-8 px-2.5 py-1"
              data-testid="btn-layer-manager"
              @click="emit('toggleLayers')"
            >
              <RiStackLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden">图层</span>
              <span
                class="font-mono text-meta tabular-nums text-current opacity-80"
                data-testid="layer-count-badge"
              >
                {{ visibleLayerCount }}/{{ totalLayerCount }}
              </span>
            </Button>
          </Tooltip>

          <Tooltip text="版本对比">
            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="compareActive"
              aria-label="版本对比"
              :aria-expanded="comparePanelOpen"
              class="min-h-8 px-2.5 py-1"
              data-testid="btn-compare-drawings"
              @click="emit('toggleCompare')"
            >
              <RiSplitCellsHorizontal class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden">版本对比</span>
            </Button>
          </Tooltip>

          <ToolbarSeparator />

          <Tooltip text="导出与打印 (Ctrl+P)">
            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="printActive"
              aria-label="导出打印"
              class="min-h-8 px-2.5 py-1"
              data-testid="btn-export-print"
              @click="emit('openPrint')"
            >
              <RiPrinterLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden">导出打印</span>
            </Button>
          </Tooltip>

          <Tooltip text="显示设置">
            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="settingsOpen"
              aria-label="显示设置"
              :aria-expanded="settingsOpen"
              class="min-h-8 px-2.5 py-1"
              data-testid="btn-display-settings"
              @click="emit('openSettings')"
            >
              <RiEqualizerLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden">显示设置</span>
            </Button>
          </Tooltip>
        </FloatingToolbar>
      </template>

      <template v-else>
        <Button
          variant="primary"
          size="md"
          class="min-h-8 px-3 py-1 rounded-sm"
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
