<script setup lang="ts">
import { RiEqualizerLine, RiLockLine } from '@remixicon/vue';
import type { BackgroundTheme } from '@xcad/sdk';
import { computed } from 'vue';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Switch } from './ui/switch';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';

export type ThemePreference = BackgroundTheme;

const props = withDefaults(
  defineProps<{
    open: boolean;
    mode?: 'full' | 'theme-only';
    themePreference: ThemePreference;
    resolvedTheme?: BackgroundTheme;
    showLineweight: boolean;
    showText?: boolean;
    showMinimap?: boolean;
    showUcsIcon?: boolean;
    viewRotationDeg?: number;
    watermarkEnabled?: boolean;
    watermarkEnforced?: boolean;
  }>(),
  {
    mode: 'full',
    resolvedTheme: 'dark',
    showText: true,
    showMinimap: true,
    showUcsIcon: true,
    viewRotationDeg: 0,
    watermarkEnabled: false,
    watermarkEnforced: false,
  },
);

const emit = defineEmits<{
  close: [];
  'update:themePreference': [value: ThemePreference];
  'update:showLineweight': [value: boolean];
  'update:showText': [value: boolean];
  'update:showMinimap': [value: boolean];
  'update:showUcsIcon': [value: boolean];
  'update:viewRotationDeg': [value: number];
  'update:watermarkEnabled': [value: boolean];
}>();

const panelHeightClasses = computed(() =>
  props.mode !== 'theme-only' && props.showMinimap
    ? 'z-[35] max-h-[min(480px,calc(100vh-var(--xcad-topbar-offset,60px)-72px),max(200px,calc(100vh-var(--xcad-topbar-offset,60px)-168px)))] min-[860px]:max-[1280px]:max-h-[min(480px,calc(100vh-var(--xcad-topbar-offset,60px)-72px),max(200px,calc(100vh-var(--xcad-topbar-offset,60px)-214px)))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(480px,calc(100vh-var(--xcad-topbar-offset,60px)-72px),max(200px,calc(100vh-var(--xcad-topbar-offset,60px)-222px)))] min-[640px]:max-[860px]:max-h-[min(calc(100vh-var(--xcad-topbar-offset,104px)-64px),max(200px,calc(100vh-var(--xcad-topbar-offset,104px)-190px)))] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[min(calc(100vh-var(--xcad-topbar-offset,104px)-64px),max(200px,calc(100vh-var(--xcad-topbar-offset,104px)-198px)))] max-[640px]:max-h-[min(calc(100vh-var(--xcad-topbar-offset,148px)-56px),max(200px,calc(100vh-var(--xcad-topbar-offset,148px)-164px)))] max-[640px]:[@media(pointer:coarse)]:max-h-[min(calc(100vh-var(--xcad-topbar-offset,148px)-56px),max(200px,calc(100vh-var(--xcad-topbar-offset,148px)-172px)))]'
    : 'z-[35] max-h-[min(480px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))] max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,148px)-56px)]',
);

function handleThemeChange(val: string): void {
  if (val === 'dark' || val === 'light' || val === 'gray') {
    emit('update:themePreference', val);
  }
}

function handleRotationChange(val: string): void {
  const deg = Number(val);
  if (deg === 0 || deg === 90 || deg === 180 || deg === 270) {
    emit('update:viewRotationDeg', deg);
  }
}

function handleWatermarkToggle(val: boolean): void {
  if (props.watermarkEnforced) return;
  emit('update:watermarkEnabled', val);
}
</script>

<template>
  <FloatingPanel
    :open="props.open"
    title="设置"
    title-id="display-settings-title"
    close-label="关闭设置"
    close-test-id="display-settings-close"
    placement="top-right"
    :class="panelHeightClasses"
    data-testid="display-settings-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiEqualizerLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <ScrollArea class="flex-1">
      <div class="flex flex-col divide-y divide-border-subtle">
        <!-- Theme Selection -->
        <div class="flex flex-col gap-2 px-3 py-2.5">
          <div class="font-sans text-control font-medium text-foreground">外观主题</div>
          <ToggleGroup
            :model-value="props.themePreference"
            label="外观主题"
            class="w-full justify-between"
            @update:model-value="handleThemeChange"
          >
            <ToggleGroupItem value="dark" class="flex-1 justify-center" data-testid="theme-option-dark">
              深色
            </ToggleGroupItem>
            <ToggleGroupItem value="light" class="flex-1 justify-center" data-testid="theme-option-light">
              浅色
            </ToggleGroupItem>
            <ToggleGroupItem value="gray" class="flex-1 justify-center" data-testid="theme-option-gray">
              护眼灰
            </ToggleGroupItem>
          </ToggleGroup>
        </div>

        <template v-if="props.mode !== 'theme-only'">
          <!-- Canvas Display Switches -->
          <div class="flex flex-col gap-1 px-3 py-2">
            <label
              for="toggle-lineweight"
              class="min-h-8 flex items-center justify-between gap-2 cursor-pointer select-none"
            >
              <span class="font-sans text-control font-medium text-foreground">显示线宽</span>
              <Switch
                id="toggle-lineweight"
                :model-value="props.showLineweight"
                data-testid="toggle-lineweight"
                @update:model-value="emit('update:showLineweight', $event)"
              />
            </label>

            <label
              for="toggle-show-text"
              class="min-h-8 flex items-center justify-between gap-2 cursor-pointer select-none"
            >
              <span class="font-sans text-control font-medium text-foreground">显示图纸文字</span>
              <Switch
                id="toggle-show-text"
                :model-value="props.showText"
                data-testid="toggle-show-text"
                @update:model-value="emit('update:showText', $event)"
              />
            </label>

            <label
              for="toggle-show-minimap"
              class="min-h-8 flex items-center justify-between gap-2 cursor-pointer select-none"
            >
              <span class="font-sans text-control font-medium text-foreground">显示小地图导航</span>
              <Switch
                id="toggle-show-minimap"
                :model-value="props.showMinimap"
                data-testid="toggle-show-minimap"
                @update:model-value="emit('update:showMinimap', $event)"
              />
            </label>

            <label
              for="toggle-show-ucs-icon"
              class="min-h-8 flex items-center justify-between gap-2 cursor-pointer select-none"
            >
              <span class="font-sans text-control font-medium text-foreground">显示坐标轴图标</span>
              <Switch
                id="toggle-show-ucs-icon"
                :model-value="props.showUcsIcon"
                data-testid="toggle-show-ucs-icon"
                @update:model-value="emit('update:showUcsIcon', $event)"
              />
            </label>
          </div>

          <!-- 2D View Rotation -->
          <div class="flex flex-col gap-2 px-3 py-2.5">
            <div class="font-sans text-control font-medium text-foreground">视图旋转</div>
            <ToggleGroup
              :model-value="String(props.viewRotationDeg)"
              label="视图旋转"
              class="w-full justify-between"
              @update:model-value="handleRotationChange"
            >
              <ToggleGroupItem
                value="0"
                class="flex-1 justify-center font-sans tabular-nums"
                data-testid="view-rotation-0"
              >
                0°
              </ToggleGroupItem>
              <ToggleGroupItem
                value="90"
                class="flex-1 justify-center font-sans tabular-nums"
                data-testid="view-rotation-90"
              >
                90°
              </ToggleGroupItem>
              <ToggleGroupItem
                value="180"
                class="flex-1 justify-center font-sans tabular-nums"
                data-testid="view-rotation-180"
              >
                180°
              </ToggleGroupItem>
              <ToggleGroupItem
                value="270"
                class="flex-1 justify-center font-sans tabular-nums"
                data-testid="view-rotation-270"
              >
                270°
              </ToggleGroupItem>
            </ToggleGroup>
          </div>

          <!-- Anti-Screenshot Dynamic Watermark -->
          <div class="px-3 py-2" data-testid="watermark-settings-section">
            <label
              for="toggle-watermark"
              class="min-h-8 flex items-center justify-between gap-2 select-none"
              :class="props.watermarkEnforced ? 'cursor-not-allowed' : 'cursor-pointer'"
            >
              <span class="flex flex-col min-w-0">
                <span class="font-sans text-control font-medium text-foreground">防截屏动态水印</span>
                <span
                  v-if="props.watermarkEnforced"
                  class="inline-flex items-center gap-1 mt-0.5 text-meta text-status-warning"
                  data-testid="watermark-enforced-badge"
                >
                  <RiLockLine class="w-3 h-3 shrink-0" aria-hidden="true" />
                  <span>已由服务端策略强制锁定</span>
                </span>
              </span>
              <Switch
                id="toggle-watermark"
                :model-value="props.watermarkEnforced || props.watermarkEnabled"
                :disabled="props.watermarkEnforced"
                data-testid="toggle-watermark"
                @update:model-value="handleWatermarkToggle"
              />
            </label>
          </div>
        </template>
      </div>
    </ScrollArea>
  </FloatingPanel>
</template>
