<script setup lang="ts">
import type { BackgroundTheme, HealthStatus } from '@xcad/sdk';
import { Dialog } from './ui/dialog';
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
}>();

function handleThemeChange(val: string): void {
  if (val === 'dark' || val === 'light' || val === 'gray' || val === 'system') {
    emit('update:themePreference', val);
  }
}
</script>

<template>
  <Dialog
    :open="props.open"
    title="显示设置"
    title-id="display-settings-title"
    close-label="关闭显示设置"
    close-test-id="display-settings-close"
    data-testid="display-settings-dialog"
    @close="emit('close')"
  >
    <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b border-border">
      <div class="flex flex-col gap-0.5">
        <div class="text-body font-medium text-foreground">画布与界面主题</div>
        <div class="text-meta text-text-secondary">切换深浅底色时自动触发 ACI 7 黑白反色</div>
      </div>
      <ToggleGroup
        :model-value="props.themePreference"
        label="主题选择"
        @update:model-value="handleThemeChange"
      >
        <ToggleGroupItem value="dark" data-testid="theme-option-dark">
          深色
        </ToggleGroupItem>
        <ToggleGroupItem value="light" data-testid="theme-option-light">
          浅色
        </ToggleGroupItem>
        <ToggleGroupItem value="gray" data-testid="theme-option-gray">
          护眼灰
        </ToggleGroupItem>
        <ToggleGroupItem value="system" data-testid="theme-option-system">
          跟随系统 ({{ props.resolvedTheme === 'light' ? '浅' : '深' }})
        </ToggleGroupItem>
      </ToggleGroup>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b border-border">
      <div class="flex flex-col gap-0.5">
        <label for="toggle-lineweight" class="text-body font-medium text-foreground">显示线宽</label>
        <div class="text-meta text-text-secondary">按图元解析后的 0.01 mm CAD 线宽绘制</div>
      </div>
      <Switch
        id="toggle-lineweight"
        :model-value="props.showLineweight"
        data-testid="toggle-lineweight"
        @update:model-value="emit('update:showLineweight', $event)"
      />
    </div>

    <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b border-border">
      <div class="flex flex-col gap-0.5">
        <label for="lineweight-scale-slider" class="text-body font-medium text-foreground">
          线宽缩放比例
        </label>
        <div class="text-meta text-text-secondary">拖动实时调节宽线倍率，松手后精确重分桶</div>
      </div>
      <div class="inline-flex items-center gap-2">
        <Slider
          id="lineweight-scale-slider"
          :model-value="props.lineweightScale"
          :min="0.5"
          :max="3.0"
          :step="0.1"
          :decimals="1"
          :disabled="!props.showLineweight"
          data-testid="lineweight-scale-slider"
          @update:model-value="emit('update:lineweightScale', $event)"
          @commit="emit('commitLineweightScale')"
        />
        <span
          class="min-w-[34px] text-right font-mono text-control text-foreground tabular-nums"
          data-testid="lineweight-scale-readout"
        >
          {{ props.lineweightScale.toFixed(1) }}x
        </span>
      </div>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b border-border">
      <div class="flex flex-col gap-0.5">
        <label for="toggle-show-text" class="text-body font-medium text-foreground">显示图纸文字</label>
        <div class="text-meta text-text-secondary">同步控制 SHX 矢量单线字与 TTF 标注文字显隐</div>
      </div>
      <Switch
        id="toggle-show-text"
        :model-value="props.showText"
        data-testid="toggle-show-text"
        @update:model-value="emit('update:showText', $event)"
      />
    </div>

    <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b border-border">
      <div class="flex flex-col gap-0.5">
        <label for="toggle-show-minimap" class="text-body font-medium text-foreground">
          显示小地图导航
        </label>
        <div class="text-meta text-text-secondary">在右下角展示 4:3 全图缩略图与实时视口框</div>
      </div>
      <Switch
        id="toggle-show-minimap"
        :model-value="props.showMinimap"
        data-testid="toggle-show-minimap"
        @update:model-value="emit('update:showMinimap', $event)"
      />
    </div>

    <div class="flex flex-col px-4 pt-2.5 pb-3.5 gap-1.5" data-testid="diagnostics-section">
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
        <span class="font-mono text-foreground tabular-nums" data-testid="diag-server">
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
  </Dialog>
</template>
