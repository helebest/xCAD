<script setup lang="ts">
import {
  RiArrowLeftSLine,
  RiArrowRightSLine,
  RiCloseLine,
  RiContrast2Line,
  RiCrosshair2Line,
  RiSplitCellsHorizontal,
  RiStackLine,
} from '@remixicon/vue';
import type { CompareOverlayMode, DiffVisibilityToggles } from '@xcad/sdk';
import { computed } from 'vue';
import type { RegistrationWizardState } from '../compare-overlay-ui';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

const props = defineProps<{
  mode: CompareOverlayMode;
  visibility: DiffVisibilityToggles;
  curtainEnabled: boolean;
  hotspotCount: number;
  activeHotspotIndex: number;
  overlaySheetCount: number;
  tilesSyncing: boolean;
  registration: RegistrationWizardState | null;
}>();

const emit = defineEmits<{
  toggleAdded: [];
  toggleRemoved: [];
  toggleUnchanged: [];
  toggleCurtain: [];
  prevHotspot: [];
  nextHotspot: [];
  undoRegistrationStep: [];
  cancelRegistration: [];
  exit: [];
}>();

const registrationStepText = computed<string>(() => {
  const reg = props.registration;
  if (!reg || !reg.active) return '';
  switch (reg.step) {
    case 'A1':
      return '两点配准 (1/4)：请拾取基准图 (A) 第 1 特征点 A1';
    case 'A2':
      return '两点配准 (2/4)：请拾取基准图 (A) 第 2 特征点 A2';
    case 'B1':
      return '两点配准 (3/4)：请拾取对比图 (B) 对应第 1 点 B1';
    case 'B2':
      return '两点配准 (4/4)：请拾取对比图 (B) 对应第 2 点 B2';
  }
});

const canUndoReg = computed(() =>
  Boolean(props.registration?.active && props.registration.step !== 'A1'),
);
</script>

<template>
  <div
    v-if="mode !== 'none' || registration?.active"
    class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[24] flex flex-col items-center gap-1.5 w-max max-w-[calc(100vw-24px)] pointer-events-none"
    data-testid="compare-sub-toolbar-wrapper"
  >
    <!-- Active 2-Point Registration Wizard Bar -->
    <FloatingToolbar
      v-if="registration?.active"
      label="两点配准向导"
      class="flex-nowrap overflow-x-auto max-w-full border-status-warning"
      data-testid="compare-reg-step-banner"
    >
      <div class="inline-flex items-center gap-1.5 px-2 text-control text-foreground whitespace-nowrap">
        <RiCrosshair2Line class="w-[14px] h-[14px] text-status-warning shrink-0" aria-hidden="true" />
        <span>{{ registrationStepText }}</span>
      </div>
      <ToolbarSeparator />
      <Button
        variant="ghost"
        size="sm"
        class="min-h-7 px-2 py-0.5 whitespace-nowrap shrink-0"
        :disabled="!canUndoReg"
        data-testid="btn-reg-undo"
        @click="emit('undoRegistrationStep')"
      >
        撤销上一点
      </Button>
      <Button
        variant="ghost"
        size="sm"
        class="min-h-7 px-2 py-0.5 whitespace-nowrap shrink-0"
        data-testid="btn-reg-cancel"
        @click="emit('cancelRegistration')"
      >
        取消配准 (Esc)
      </Button>
    </FloatingToolbar>

    <!-- Active Diff / Multi-Overlay Contextual Sub-Toolbar -->
    <FloatingToolbar
      v-else
      label="图纸对比控制条"
      class="flex-nowrap overflow-x-auto max-w-full"
      data-testid="compare-sub-toolbar"
    >
      <template v-if="mode === 'diff'">
        <div class="inline-flex items-center gap-1.5 px-1.5 text-control font-medium text-foreground whitespace-nowrap shrink-0">
          <RiContrast2Line class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>版本对比</span>
        </div>

        <ToolbarSeparator />

        <Button
          variant="ghost"
          size="sm"
          :pressed="visibility.added"
          class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
          data-testid="btn-sub-diff-added"
          @click="emit('toggleAdded')"
        >
          <span class="w-2 h-2 rounded-sm bg-diff-added shrink-0" aria-hidden="true"></span>
          <span>新增</span>
        </Button>

        <Button
          variant="ghost"
          size="sm"
          :pressed="visibility.removed"
          class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
          data-testid="btn-sub-diff-removed"
          @click="emit('toggleRemoved')"
        >
          <span class="w-2 h-2 rounded-sm bg-diff-removed shrink-0" aria-hidden="true"></span>
          <span>删除</span>
        </Button>

        <Button
          variant="ghost"
          size="sm"
          :pressed="visibility.unchanged"
          class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
          data-testid="btn-sub-diff-unchanged"
          @click="emit('toggleUnchanged')"
        >
          <span class="w-2 h-2 rounded-sm bg-diff-unchanged shrink-0" aria-hidden="true"></span>
          <span>未变</span>
        </Button>

        <ToolbarSeparator />

        <Button
          variant="ghost"
          size="sm"
          :pressed="curtainEnabled"
          class="min-h-7 px-2 py-0.5 gap-1 whitespace-nowrap shrink-0"
          data-testid="btn-sub-curtain-toggle"
          @click="emit('toggleCurtain')"
        >
          <RiSplitCellsHorizontal class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>分屏卷帘</span>
        </Button>

        <ToolbarSeparator />

        <div class="inline-flex items-center gap-0.5 shrink-0">
          <IconButton
            label="上一处差异"
            class="min-w-7 min-h-7"
            :disabled="hotspotCount === 0"
            data-testid="btn-sub-hotspot-prev"
            @click="emit('prevHotspot')"
          >
            <RiArrowLeftSLine class="w-[15px] h-[15px]" aria-hidden="true" />
          </IconButton>
          <span
            class="px-1 font-mono text-meta text-foreground tabular-nums whitespace-nowrap"
            data-testid="compare-sub-hotspot-count"
          >
            {{
              hotspotCount > 0
                ? `${Math.min(hotspotCount, Math.max(1, activeHotspotIndex + 1))}/${hotspotCount} 处`
                : '0 处'
            }}
          </span>
          <IconButton
            label="下一处差异"
            class="min-w-7 min-h-7"
            :disabled="hotspotCount === 0"
            data-testid="btn-sub-hotspot-next"
            @click="emit('nextHotspot')"
          >
            <RiArrowRightSLine class="w-[15px] h-[15px]" aria-hidden="true" />
          </IconButton>
        </div>
      </template>

      <template v-else-if="mode === 'overlay'">
        <div class="inline-flex items-center gap-1.5 px-2 text-control font-medium text-foreground whitespace-nowrap shrink-0">
          <RiStackLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>多图叠图</span>
          <Badge mono>{{ overlaySheetCount }}/4</Badge>
        </div>
      </template>

      <template v-if="tilesSyncing">
        <ToolbarSeparator />
        <Badge
          class="text-status-warning whitespace-nowrap shrink-0"
          data-testid="compare-tiles-syncing"
        >
          瓦片同步中...
        </Badge>
      </template>

      <ToolbarSeparator />

      <IconButton
        label="退出对比叠图"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-compare-sub-exit"
        @click="emit('exit')"
      >
        <RiCloseLine class="w-[15px] h-[15px]" aria-hidden="true" />
      </IconButton>
    </FloatingToolbar>
  </div>
</template>
