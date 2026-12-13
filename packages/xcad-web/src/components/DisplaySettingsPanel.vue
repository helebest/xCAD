<script setup lang="ts">
import { RiArrowDownSLine, RiEqualizerLine, RiLockLine } from '@remixicon/vue';
import type { BackgroundTheme, HealthStatus } from '@xcad/sdk';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';

export type ThemePreference = 'system' | BackgroundTheme;

const props = withDefaults(
  defineProps<{
    open: boolean;
    themePreference: ThemePreference;
    resolvedTheme: BackgroundTheme;
    showLineweight: boolean;
    lineweightScale?: number;
    showText?: boolean;
    showMinimap?: boolean;
    showUcsIcon?: boolean;
    viewRotationDeg?: number;
    watermarkEnabled?: boolean;
    watermarkEnforced?: boolean;
    watermarkOpacity?: number;
    watermarkAngleDeg?: number;
    wasmHandshake: string;
    wasmError: string | null;
    serverHealth: HealthStatus | null;
    serverError: string | null;
    webglError: string | null;
    sdkVersion: string;
  }>(),
  {
    lineweightScale: 1.0,
    showText: true,
    showMinimap: true,
    showUcsIcon: true,
    viewRotationDeg: 0,
    watermarkEnabled: false,
    watermarkEnforced: false,
    watermarkOpacity: 0.16,
    watermarkAngleDeg: -28,
  },
);

const emit = defineEmits<{
  close: [];
  'update:themePreference': [value: ThemePreference];
  'update:showLineweight': [value: boolean];
  'update:lineweightScale': [value: number];
  commitLineweightScale: [];
  'update:showText': [value: boolean];
  'update:showMinimap': [value: boolean];
  'update:showUcsIcon': [value: boolean];
  'update:viewRotationDeg': [value: number];
  'update:watermarkEnabled': [value: boolean];
  'update:watermarkOpacity': [value: number];
  'update:watermarkAngleDeg': [value: number];
}>();

function handleThemeChange(val: string): void {
  if (val === 'dark' || val === 'light' || val === 'gray' || val === 'system') {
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
    title="显示设置"
    title-id="display-settings-title"
    close-label="关闭显示设置"
    close-test-id="display-settings-close"
    placement="top-right"
    class="max-w-[336px] w-[min(336px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(336px,calc(100vw-88px))] max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-168px))] min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-222px))] min-[640px]:max-[860px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-190px)] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-198px)] max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-64px)]"
    data-testid="display-settings-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiEqualizerLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
    </template>

    <ScrollArea class="flex-1">
      <div class="flex flex-col divide-y divide-border-subtle">
        <!-- Theme Selection -->
        <div class="flex flex-col gap-2 px-3.5 py-3">
          <div class="flex flex-col gap-0.5">
            <div class="text-body font-medium text-foreground">画布与界面主题</div>
            <div class="text-meta text-text-secondary">实时切换底色并自动触发 ACI 7 黑白反色</div>
          </div>
          <ToggleGroup
            :model-value="props.themePreference"
            label="主题选择"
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
            <ToggleGroupItem value="system" class="flex-1 justify-center" data-testid="theme-option-system">
              系统 ({{ props.resolvedTheme === 'light' ? '浅' : '深' }})
            </ToggleGroupItem>
          </ToggleGroup>
        </div>

        <!-- Rendering & Lineweight -->
        <div class="flex flex-col gap-2.5 px-3.5 py-3">
          <div class="flex items-center justify-between gap-2">
            <div class="flex flex-col gap-0.5 min-w-0">
              <label for="toggle-lineweight" class="text-control font-medium text-foreground">
                显示线宽
              </label>
              <span class="text-meta text-text-secondary">按 CAD 0.01 mm 解析线宽绘制</span>
            </div>
            <Switch
              id="toggle-lineweight"
              :model-value="props.showLineweight"
              data-testid="toggle-lineweight"
              @update:model-value="emit('update:showLineweight', $event)"
            />
          </div>

          <div class="flex flex-col gap-1.5">
            <div class="flex items-center justify-between gap-2">
              <label for="lineweight-scale-slider" class="text-meta text-text-secondary">
                线宽缩放比例
              </label>
              <span
                class="font-mono text-control text-foreground tabular-nums"
                data-testid="lineweight-scale-readout"
              >
                {{ props.lineweightScale.toFixed(1) }}x
              </span>
            </div>
            <Slider
              id="lineweight-scale-slider"
              :model-value="props.lineweightScale"
              :min="0.5"
              :max="3.0"
              :step="0.1"
              :decimals="1"
              :disabled="!props.showLineweight"
              class="w-full"
              data-testid="lineweight-scale-slider"
              @update:model-value="emit('update:lineweightScale', $event)"
              @commit="emit('commitLineweightScale')"
            />
          </div>

          <div class="flex items-center justify-between gap-2 pt-0.5">
            <div class="flex flex-col gap-0.5 min-w-0">
              <label for="toggle-show-text" class="text-control font-medium text-foreground">
                显示图纸文字
              </label>
              <span class="text-meta text-text-secondary">同步控制 SHX 矢量字与 TTF 标注显隐</span>
            </div>
            <Switch
              id="toggle-show-text"
              :model-value="props.showText"
              data-testid="toggle-show-text"
              @update:model-value="emit('update:showText', $event)"
            />
          </div>

          <div class="flex items-center justify-between gap-2 pt-0.5">
            <div class="flex flex-col gap-0.5 min-w-0">
              <label for="toggle-show-minimap" class="text-control font-medium text-foreground">
                显示小地图导航
              </label>
              <span class="text-meta text-text-secondary">右下角展示 4:3 全图缩略图与实时视口框</span>
            </div>
            <Switch
              id="toggle-show-minimap"
              :model-value="props.showMinimap"
              data-testid="toggle-show-minimap"
              @update:model-value="emit('update:showMinimap', $event)"
            />
          </div>
        </div>

        <!-- UCS Icon & 2D View Rotation (PR #35) -->
        <div class="flex flex-col gap-2.5 px-3.5 py-3">
          <div class="flex items-center justify-between gap-2">
            <div class="flex flex-col gap-0.5 min-w-0">
              <label for="toggle-show-ucs-icon" class="text-control font-medium text-foreground">
                显示坐标轴图标
              </label>
              <span class="text-meta text-text-secondary">左下角模型 X/Y 轴或图纸空间三角板</span>
            </div>
            <Switch
              id="toggle-show-ucs-icon"
              :model-value="props.showUcsIcon"
              data-testid="toggle-show-ucs-icon"
              @update:model-value="emit('update:showUcsIcon', $event)"
            />
          </div>

          <div class="flex flex-col gap-1.5">
            <div class="flex items-center justify-between gap-2">
              <span class="text-control font-medium text-foreground">2D 视图旋转</span>
              <span class="font-mono text-meta text-text-secondary tabular-nums">
                {{ props.viewRotationDeg }}°
              </span>
            </div>
            <ToggleGroup
              :model-value="String(props.viewRotationDeg)"
              label="视图旋转"
              class="w-full justify-between"
              @update:model-value="handleRotationChange"
            >
              <ToggleGroupItem value="0" class="flex-1 justify-center" data-testid="view-rotation-0">
                0°
              </ToggleGroupItem>
              <ToggleGroupItem value="90" class="flex-1 justify-center" data-testid="view-rotation-90">
                90°
              </ToggleGroupItem>
              <ToggleGroupItem value="180" class="flex-1 justify-center" data-testid="view-rotation-180">
                180°
              </ToggleGroupItem>
              <ToggleGroupItem value="270" class="flex-1 justify-center" data-testid="view-rotation-270">
                270°
              </ToggleGroupItem>
            </ToggleGroup>
          </div>
        </div>

        <!-- Anti-Screenshot Dynamic Watermark -->
        <div
          class="flex flex-col gap-2.5 px-3.5 py-3"
          data-testid="watermark-settings-section"
        >
          <div class="flex items-center justify-between gap-2">
            <div class="flex flex-col gap-0.5 min-w-0">
              <label for="toggle-watermark" class="text-control font-medium text-foreground">
                防截屏动态水印
              </label>
              <div
                v-if="props.watermarkEnforced"
                class="inline-flex items-center gap-1 text-meta text-status-warning"
                data-testid="watermark-enforced-badge"
              >
                <RiLockLine class="w-3 h-3 shrink-0" aria-hidden="true" />
                <span>已由服务端策略强制锁定，不可关闭</span>
              </div>
              <span v-else class="text-meta text-text-secondary">
                预览、区域截图与打印三端一致斜向平铺
              </span>
            </div>
            <Switch
              id="toggle-watermark"
              :model-value="props.watermarkEnforced || props.watermarkEnabled"
              :disabled="props.watermarkEnforced"
              data-testid="toggle-watermark"
              @update:model-value="handleWatermarkToggle"
            />
          </div>

          <div
            v-if="props.watermarkEnforced || props.watermarkEnabled"
            class="flex flex-col gap-2 pt-0.5"
          >
            <div class="flex flex-col gap-1">
              <div class="flex items-center justify-between gap-2">
                <label for="watermark-opacity-slider" class="text-meta text-text-secondary">
                  水印不透明度
                </label>
                <span
                  class="font-mono text-meta text-foreground tabular-nums"
                  data-testid="watermark-opacity-readout"
                >
                  {{ Math.round(props.watermarkOpacity * 100) }}%
                </span>
              </div>
              <Slider
                id="watermark-opacity-slider"
                :model-value="props.watermarkOpacity"
                :min="props.watermarkEnforced ? 0.08 : 0.04"
                :max="0.4"
                :step="0.02"
                :decimals="2"
                class="w-full"
                data-testid="watermark-opacity-slider"
                @update:model-value="emit('update:watermarkOpacity', $event)"
              />
            </div>

            <div class="flex flex-col gap-1">
              <div class="flex items-center justify-between gap-2">
                <label for="watermark-angle-slider" class="text-meta text-text-secondary">
                  水印倾斜角度
                </label>
                <span
                  class="font-mono text-meta text-foreground tabular-nums"
                  data-testid="watermark-angle-readout"
                >
                  {{ Math.round(props.watermarkAngleDeg) }}°
                </span>
              </div>
              <Slider
                id="watermark-angle-slider"
                :model-value="props.watermarkAngleDeg"
                :min="-45"
                :max="45"
                :step="1"
                :decimals="0"
                class="w-full"
                data-testid="watermark-angle-slider"
                @update:model-value="emit('update:watermarkAngleDeg', $event)"
              />
            </div>
          </div>
        </div>

        <!-- Collapsible System Diagnostics -->
        <details class="group px-3.5 py-2.5" data-testid="diagnostics-disclosure">
          <summary
            class="flex items-center justify-between gap-2 list-none cursor-pointer text-meta font-medium text-text-secondary hover:text-foreground select-none"
            data-testid="diagnostics-toggle"
          >
            <span>系统诊断与引擎状态</span>
            <RiArrowDownSLine
              class="w-4 h-4 shrink-0 transition-transform duration-150 ease-out group-open:rotate-180"
              aria-hidden="true"
            />
          </summary>

          <div class="flex flex-col pt-2.5 gap-1.5" data-testid="diagnostics-section">
            <div class="flex items-center justify-between gap-3 text-meta">
              <span class="text-text-secondary">SDK 版本</span>
              <span class="font-mono text-foreground tabular-nums" data-testid="diag-sdk">
                {{ props.sdkVersion }}
              </span>
            </div>
            <div class="flex items-center justify-between gap-3 text-meta">
              <span class="text-text-secondary">WASM 核心</span>
              <span class="font-mono text-foreground tabular-nums" data-testid="diag-wasm">
                {{ props.wasmError ? `错误: ${props.wasmError}` : props.wasmHandshake }}
              </span>
            </div>
            <div class="flex items-center justify-between gap-3 text-meta">
              <span class="text-text-secondary">转换服务</span>
              <span class="font-mono text-foreground tabular-nums text-right" data-testid="diag-server">
                <template v-if="props.serverHealth">
                  {{ props.serverHealth.status }} · {{ props.serverHealth.engine }} (XCF v{{ props.serverHealth.xcfVersion }})
                </template>
                <template v-else>
                  离线 ({{ props.serverError ?? '检测中' }})
                </template>
              </span>
            </div>
            <div class="flex items-center justify-between gap-3 text-meta">
              <span class="text-text-secondary">渲染引擎</span>
              <span class="font-mono text-foreground tabular-nums" data-testid="diag-webgl">
                {{ props.webglError ? `不可用 (${props.webglError})` : 'WebGL2 就绪' }}
              </span>
            </div>
          </div>
        </details>
      </div>
    </ScrollArea>
  </FloatingPanel>
</template>
