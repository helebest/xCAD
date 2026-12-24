<script setup lang="ts">
import {
  RiAddLine,
  RiEqualizerLine,
  RiLayoutGridLine,
  RiPrinterLine,
  RiSplitCellsHorizontal,
  RiStackLine,
} from '@remixicon/vue';
import type { CollabConnectionState } from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import MiddleEllipsisText from './MiddleEllipsisText.vue';
import ReviewerIdentityCapsule from './ReviewerIdentityCapsule.vue';
import XCadLogo from './XCadLogo.vue';
import { Button } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

export type ActiveAppView = 'library' | 'workbench';

const props = withDefaults(
  defineProps<{
    activeView: ActiveAppView;
    activeDrawingTitle?: string | null;
    activeDrawingRevNo?: number | null;
    layoutPanelOpen?: boolean;
    layerPanelOpen?: boolean;
    compareActive?: boolean;
    comparePanelOpen?: boolean;
    printActive?: boolean;
    settingsOpen?: boolean;
    hasDisplayOverride?: boolean;
    showWorkbenchTools?: boolean;
    enableLegacyCompare?: boolean;
    enableLegacyRevisionMenu?: boolean;
    authMode: 'open' | 'bearer' | string;
    userName: string;
    avatarText?: string | null;
    roleLabel?: string | null;
    peerCount: number;
    connectionState: CollabConnectionState;
    inCollabRoom?: boolean;
    identityOpen?: boolean | undefined;
    canUploadDrawing?: boolean;
    canExportDrawing?: boolean;
    canSsoLogout?: boolean;
  }>(),
  {
    activeDrawingTitle: null,
    activeDrawingRevNo: null,
    layoutPanelOpen: false,
    layerPanelOpen: false,
    compareActive: false,
    comparePanelOpen: false,
    printActive: false,
    settingsOpen: false,
    hasDisplayOverride: false,
    showWorkbenchTools: true,
    enableLegacyCompare: false,
    enableLegacyRevisionMenu: false,
    avatarText: null,
    roleLabel: null,
    inCollabRoom: false,
    identityOpen: undefined,
    canUploadDrawing: true,
    canExportDrawing: true,
    canSsoLogout: false,
  },
);

const emit = defineEmits<{
  'update:activeView': [view: ActiveAppView];
  'update:identityOpen': [open: boolean];
  toggleLayouts: [];
  toggleLayers: [];
  toggleCompare: [];
  openPrint: [];
  openSettings: [];
  addDrawing: [];
  logout: [];
}>();

const topbarRef = ref<HTMLElement | null>(null);
const navRef = ref<HTMLElement | null>(null);

let topbarResizeObserver: ResizeObserver | null = null;

const hasBackgroundDrawing = computed(
  () => props.activeView === 'library' && Boolean(props.activeDrawingTitle),
);

const workbenchNavAriaLabel = computed(() =>
  hasBackgroundDrawing.value
    ? `审阅台（返回当前审阅：${props.activeDrawingTitle}）`
    : undefined,
);

const hasWorkbenchCenter = computed(
  () => props.activeView === 'workbench' && Boolean(props.activeDrawingTitle),
);

const showDisplayOverrideDot = computed(
  () =>
    props.activeView === 'workbench' &&
    props.showWorkbenchTools &&
    Boolean(props.hasDisplayOverride),
);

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

function handleNavKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  const nav = navRef.value;
  if (!nav) return;
  const items = Array.from(nav.querySelectorAll<HTMLElement>('button:not([disabled])'));
  if (items.length === 0) return;

  const target = ev.target as HTMLElement | null;
  const currentIdx = target ? items.indexOf(target) : -1;
  if (currentIdx < 0) return;

  let nextIdx: number | null = null;
  if (ev.key === 'ArrowRight') {
    nextIdx = (currentIdx + 1) % items.length;
  } else if (ev.key === 'ArrowLeft') {
    nextIdx = (currentIdx - 1 + items.length) % items.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = items.length - 1;
  }

  if (nextIdx === null) return;
  ev.preventDefault();
  items[nextIdx]?.focus({ preventScroll: true });
}

function handleWindowResize(): void {
  syncTopbarOffset();
}

watch(
  () => [props.activeView, props.activeDrawingTitle],
  () => {
    void nextTick(() => {
      syncTopbarOffset();
    });
  },
);

onMounted(() => {
  syncTopbarOffset();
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
      <button
        type="button"
        class="inline-flex items-center h-8 px-1 py-0 rounded-sm border-0 bg-transparent cursor-pointer hover:bg-surface-hover transition-colors duration-150 ease-out shrink-0"
        aria-label="返回图纸库"
        data-testid="btn-topbar-home"
        @click="emit('update:activeView', 'library')"
      >
        <XCadLogo variant="horizontal" :size="22" />
      </button>

      <ToolbarSeparator />

      <nav
        ref="navRef"
        aria-label="主导航"
        class="inline-flex items-center gap-1 shrink-0"
        @keydown="handleNavKeyDown"
      >
        <Button
          variant="ghost"
          active-tone="neutral"
          size="md"
          :pressed="activeView === 'library'"
          :aria-current="activeView === 'library' ? 'page' : undefined"
          class="h-8 min-h-8 px-2.5 py-0 leading-none shrink-0"
          data-testid="nav-tab-library"
          @click="emit('update:activeView', 'library')"
        >
          <span class="leading-none">图纸库</span>
        </Button>

        <Button
          variant="ghost"
          active-tone="neutral"
          size="md"
          :pressed="activeView === 'workbench'"
          :aria-current="activeView === 'workbench' ? 'page' : undefined"
          :aria-label="workbenchNavAriaLabel"
          class="h-8 min-h-8 px-2.5 py-0 leading-none shrink-0"
          data-testid="nav-tab-workbench"
          @click="emit('update:activeView', 'workbench')"
        >
          <span class="leading-none">审阅台</span>
          <span
            v-if="hasBackgroundDrawing"
            class="w-1.5 h-1.5 rounded-sm bg-text-secondary shrink-0"
            aria-hidden="true"
            data-testid="workbench-ready-dot"
          ></span>
        </Button>
      </nav>
    </div>

    <!-- Center Zone: Static Read-Only Active Drawing Filename [vN] (Workbench only) -->
    <div
      v-if="hasWorkbenchCenter"
      class="flex-1 min-w-0 flex items-center justify-center max-[860px]:order-3 max-[860px]:basis-full"
    >
      <div
        v-if="activeDrawingTitle"
        class="inline-flex items-center gap-1.5 h-8 min-w-[72px] max-w-[320px] lg:max-w-[460px] xl:max-w-[580px] 2xl:max-w-[680px] max-[860px]:max-w-full shrink"
        data-testid="active-drawing-info"
      >
        <MiddleEllipsisText
          :text="activeDrawingTitle"
          :focusable="true"
          class="text-control leading-[20px] font-medium text-foreground cursor-default rounded-sm"
          data-testid="active-drawing-title"
        />
        <slot v-if="enableLegacyRevisionMenu" name="revision-badge" />
        <span
          v-else
          class="font-sans text-control leading-[20px] font-medium text-foreground tabular-nums select-none pointer-events-none shrink-0"
          data-testid="active-drawing-version"
        >
          [v{{ activeDrawingRevNo ?? 1 }}]
        </span>
      </div>
    </div>

    <!-- Right Zone: 2-Char Pure-Neutral Actions + Circular Reviewer Avatar -->
    <div
      class="ml-auto flex items-center gap-2 shrink-0 max-[640px]:gap-1.5"
      data-testid="app-topbar-right"
    >
      <template v-if="activeView === 'workbench'">
        <FloatingToolbar :capsule="false" label="审阅台顶栏工具" class="gap-1.5">
          <template v-if="showWorkbenchTools">
            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="layoutPanelOpen"
              aria-label="布局"
              :aria-expanded="layoutPanelOpen"
              class="h-8 min-h-8 px-2.5 py-0 leading-none"
              data-testid="btn-layout-switcher"
              @click="emit('toggleLayouts')"
            >
              <RiLayoutGridLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden leading-none">布局</span>
            </Button>

            <Button
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="layerPanelOpen"
              aria-label="图层"
              :aria-expanded="layerPanelOpen"
              class="h-8 min-h-8 px-2.5 py-0 leading-none"
              data-testid="btn-layer-manager"
              @click="emit('toggleLayers')"
            >
              <RiStackLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden leading-none">图层</span>
            </Button>

            <Button
              v-if="enableLegacyCompare"
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="compareActive"
              aria-label="版本对比"
              :aria-expanded="comparePanelOpen"
              class="h-8 min-h-8 px-2.5 py-0 leading-none"
              data-testid="btn-compare-drawings"
              @click="emit('toggleCompare')"
            >
              <RiSplitCellsHorizontal class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden leading-none">版本对比</span>
            </Button>

            <Button
              v-if="canExportDrawing"
              variant="outline"
              active-tone="neutral"
              size="md"
              :pressed="printActive"
              aria-label="导出"
              class="h-8 min-h-8 px-2.5 py-0 leading-none"
              data-testid="btn-export-print"
              @click="emit('openPrint')"
            >
              <RiPrinterLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
              <span class="max-[1200px]:hidden leading-none">导出</span>
            </Button>
          </template>

          <Button
            variant="outline"
            active-tone="neutral"
            size="md"
            :pressed="settingsOpen"
            :aria-label="showDisplayOverrideDot ? '设置（当前有非默认显示项）' : '设置'"
            :aria-expanded="settingsOpen"
            class="h-8 min-h-8 px-2.5 py-0 leading-none"
            data-testid="btn-display-settings"
            @click="emit('openSettings')"
          >
            <RiEqualizerLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
            <span class="max-[1200px]:hidden leading-none">设置</span>
            <span
              v-if="showDisplayOverrideDot"
              class="w-1.5 h-1.5 rounded-sm bg-focus-accent shrink-0"
              aria-hidden="true"
              data-testid="display-settings-override-dot"
            ></span>
          </Button>
        </FloatingToolbar>
      </template>

      <template v-else>
        <Button
          v-if="canUploadDrawing"
          variant="primary"
          size="md"
          class="h-8 min-h-8 px-3 py-0 rounded-sm leading-none"
          data-testid="btn-add-drawing"
          @click="emit('addDrawing')"
        >
          <RiAddLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="leading-none">添加图纸</span>
        </Button>

        <Button
          variant="outline"
          active-tone="neutral"
          size="md"
          :pressed="settingsOpen"
          aria-label="设置"
          :aria-expanded="settingsOpen"
          class="h-8 min-h-8 px-2.5 py-0 leading-none"
          data-testid="btn-display-settings"
          @click="emit('openSettings')"
        >
          <RiEqualizerLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span class="max-[1200px]:hidden leading-none">设置</span>
        </Button>
      </template>

      <ReviewerIdentityCapsule
        :open="identityOpen"
        :auth-mode="authMode"
        :user-name="userName"
        :avatar-text="avatarText ?? null"
        :role-label="roleLabel ?? null"
        :peer-count="peerCount"
        :connection-state="connectionState"
        :in-collab-room="Boolean(inCollabRoom)"
        :can-sso-logout="Boolean(canSsoLogout)"
        @update:open="emit('update:identityOpen', $event)"
        @logout="emit('logout')"
      />
    </div>
  </header>
</template>
