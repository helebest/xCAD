<script setup lang="ts">
import { RiCloseLine } from '@remixicon/vue';
import type { BackgroundTheme, HealthStatus } from '@xcad/sdk';
import { onMounted, onUnmounted, ref, watch } from 'vue';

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

function handleScaleInput(ev: Event): void {
  const val = Number.parseFloat((ev.target as HTMLInputElement).value);
  if (Number.isFinite(val)) {
    emit('update:lineweightScale', Math.round(val * 10) / 10);
  }
}

function handleScaleChange(): void {
  emit('commitLineweightScale');
}

const dialogRef = ref<HTMLDialogElement | null>(null);
let pressedOutside = false;

function isOutsideDialog(ev: PointerEvent, dialog: HTMLDialogElement): boolean {
  const rect = dialog.getBoundingClientRect();
  return (
    ev.clientX < rect.left ||
    ev.clientX > rect.right ||
    ev.clientY < rect.top ||
    ev.clientY > rect.bottom
  );
}

function handlePointerDown(ev: PointerEvent): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  pressedOutside = isOutsideDialog(ev, dialog);
}

function handlePointerUp(ev: PointerEvent): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  if (pressedOutside && isOutsideDialog(ev, dialog)) {
    dialog.close();
  }
  pressedOutside = false;
}

function handleNativeClose(): void {
  const dialog = dialogRef.value;
  if (dialog) {
    dialog.returnValue = '';
  }
  if (props.open) {
    emit('close');
  }
}

function syncDialogState(shouldOpen: boolean): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  if (shouldOpen && !dialog.open) {
    if (typeof dialog.showModal === 'function') {
      dialog.showModal();
    } else {
      dialog.setAttribute('open', '');
    }
  } else if (!shouldOpen && dialog.open) {
    if (typeof dialog.close === 'function') {
      dialog.close();
    } else {
      dialog.removeAttribute('open');
    }
  }
}

watch(
  () => props.open,
  (next) => {
    syncDialogState(next);
  },
);

onMounted(() => {
  const dialog = dialogRef.value;
  if (dialog && !('closedBy' in HTMLDialogElement.prototype)) {
    dialog.addEventListener('pointerdown', handlePointerDown);
    dialog.addEventListener('pointerup', handlePointerUp);
  }
  syncDialogState(props.open);
});

onUnmounted(() => {
  const dialog = dialogRef.value;
  if (dialog) {
    dialog.removeEventListener('pointerdown', handlePointerDown);
    dialog.removeEventListener('pointerup', handlePointerUp);
  }
});
</script>

<template>
  <dialog
    ref="dialogRef"
    class="settings-dialog"
    closedby="any"
    aria-labelledby="display-settings-title"
    data-testid="display-settings-dialog"
    @close="handleNativeClose"
  >
    <div class="dialog-header">
      <h1 id="display-settings-title" class="dialog-title">显示设置</h1>
      <form method="dialog">
        <button
          type="submit"
          class="icon-close-btn"
          aria-label="关闭显示设置"
          autofocus
          data-testid="display-settings-close"
        >
          <RiCloseLine class="icon-sm" aria-hidden="true" />
        </button>
      </form>
    </div>

    <div class="dialog-body">
      <div class="setting-row">
        <div class="setting-copy">
          <div class="setting-label">画布与界面主题</div>
          <div class="setting-desc">切换深浅底色时自动触发 ACI 7 黑白反色</div>
        </div>
        <div class="segmented" role="group" aria-label="主题选择">
          <button
            type="button"
            class="seg-btn"
            :class="{ 'is-active': themePreference === 'dark' }"
            :aria-pressed="themePreference === 'dark'"
            data-testid="theme-option-dark"
            @click="emit('update:themePreference', 'dark')"
          >
            深色
          </button>
          <button
            type="button"
            class="seg-btn"
            :class="{ 'is-active': themePreference === 'light' }"
            :aria-pressed="themePreference === 'light'"
            data-testid="theme-option-light"
            @click="emit('update:themePreference', 'light')"
          >
            浅色
          </button>
          <button
            type="button"
            class="seg-btn"
            :class="{ 'is-active': themePreference === 'gray' }"
            :aria-pressed="themePreference === 'gray'"
            data-testid="theme-option-gray"
            @click="emit('update:themePreference', 'gray')"
          >
            护眼灰
          </button>
          <button
            type="button"
            class="seg-btn"
            :class="{ 'is-active': themePreference === 'system' }"
            :aria-pressed="themePreference === 'system'"
            data-testid="theme-option-system"
            @click="emit('update:themePreference', 'system')"
          >
            跟随系统 ({{ resolvedTheme === 'light' ? '浅' : '深' }})
          </button>
        </div>
      </div>

      <div class="setting-row">
        <div class="setting-copy">
          <label for="toggle-lineweight" class="setting-label">显示线宽</label>
          <div class="setting-desc">按图元解析后的 0.01 mm CAD 线宽绘制</div>
        </div>
        <input
          id="toggle-lineweight"
          type="checkbox"
          switch
          class="setting-checkbox"
          :checked="showLineweight"
          data-testid="toggle-lineweight"
          @change="emit('update:showLineweight', ($event.target as HTMLInputElement).checked)"
        />
      </div>

      <div class="setting-row">
        <div class="setting-copy">
          <label for="lineweight-scale-slider" class="setting-label">线宽缩放比例</label>
          <div class="setting-desc">拖动实时调节宽线倍率，松手后精确重分桶</div>
        </div>
        <div class="slider-control">
          <input
            id="lineweight-scale-slider"
            type="range"
            class="setting-slider"
            min="0.5"
            max="3.0"
            step="0.1"
            :value="lineweightScale"
            :disabled="!showLineweight"
            data-testid="lineweight-scale-slider"
            @input="handleScaleInput"
            @change="handleScaleChange"
          />
          <span class="slider-readout tabular-nums" data-testid="lineweight-scale-readout">
            {{ (props.lineweightScale ?? 1).toFixed(1) }}x
          </span>
        </div>
      </div>

      <div class="setting-row">
        <div class="setting-copy">
          <label for="toggle-show-text" class="setting-label">显示图纸文字</label>
          <div class="setting-desc">同步控制 SHX 矢量单线字与 TTF 标注文字显隐</div>
        </div>
        <input
          id="toggle-show-text"
          type="checkbox"
          switch
          class="setting-checkbox"
          :checked="showText"
          data-testid="toggle-show-text"
          @change="emit('update:showText', ($event.target as HTMLInputElement).checked)"
        />
      </div>

      <div class="setting-row">
        <div class="setting-copy">
          <label for="toggle-show-minimap" class="setting-label">显示小地图导航</label>
          <div class="setting-desc">在右下角展示 4:3 全图缩略图与实时视口框</div>
        </div>
        <input
          id="toggle-show-minimap"
          type="checkbox"
          switch
          class="setting-checkbox"
          :checked="showMinimap"
          data-testid="toggle-show-minimap"
          @change="emit('update:showMinimap', ($event.target as HTMLInputElement).checked)"
        />
      </div>

      <div class="diag-section" data-testid="diagnostics-section">
        <div class="diag-row">
          <span class="diag-key">SDK 版本</span>
          <span class="diag-val tabular-nums" data-testid="diag-sdk">{{ sdkVersion }}</span>
        </div>
        <div class="diag-row">
          <span class="diag-key">WASM 核心</span>
          <span class="diag-val tabular-nums" data-testid="diag-wasm">
            {{ wasmError ? `错误: ${wasmError}` : wasmHandshake }}
          </span>
        </div>
        <div class="diag-row">
          <span class="diag-key">转换服务</span>
          <span class="diag-val tabular-nums" data-testid="diag-server">
            <template v-if="serverHealth">
              {{ serverHealth.status }} · {{ serverHealth.engine }} (XCF v{{ serverHealth.xcfVersion }})
            </template>
            <template v-else>
              离线 ({{ serverError ?? '检测中' }})
            </template>
          </span>
        </div>
        <div class="diag-row">
          <span class="diag-key">渲染引擎</span>
          <span class="diag-val tabular-nums" data-testid="diag-webgl">
            {{ webglError ? `不可用 (${webglError})` : 'WebGL2 就绪' }}
          </span>
        </div>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
.settings-dialog {
  width: min(440px, calc(100vw - 24px));
  padding: 0;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-lg);
  background: var(--color-surface-elevated);
  color: var(--color-foreground);
  box-shadow: var(--shadow-window);
}

.dialog-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 16px;
  border-bottom: 1px solid var(--color-border);
}

.dialog-title {
  margin: 0;
  font-size: var(--text-title);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.icon-close-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 28px;
  min-height: 28px;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.icon-close-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.icon-sm {
  width: 16px;
  height: 16px;
}

.dialog-body {
  display: flex;
  flex-direction: column;
}

.setting-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 16px;
  border-bottom: 1px solid var(--color-border);
  flex-wrap: wrap;
}

.setting-copy {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.setting-label {
  font-size: var(--text-body);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.setting-desc {
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.segmented {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
}

.seg-btn {
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  padding: 4px 10px;
  min-height: 26px;
  font-size: var(--text-control);
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.seg-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.seg-btn.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
  font-weight: var(--weight-medium);
}

.setting-checkbox {
  width: 18px;
  height: 18px;
  margin: 0;
  cursor: pointer;
  accent-color: var(--color-accent);
}

.slider-control {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.setting-slider {
  width: 120px;
  margin: 0;
  cursor: pointer;
  accent-color: var(--color-accent);
}

.setting-slider:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.slider-readout {
  min-width: 34px;
  text-align: right;
  font-family: var(--font-mono);
  font-size: var(--text-control);
  color: var(--color-foreground);
}

.diag-section {
  display: flex;
  flex-direction: column;
  padding: 10px 16px 14px;
  gap: 6px;
}

.diag-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: var(--text-meta);
}

.diag-key {
  color: var(--color-text-secondary);
}

.diag-val {
  font-family: var(--font-mono);
  color: var(--color-foreground);
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}
</style>
