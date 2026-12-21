<script setup lang="ts">
import { RiAwardLine, RiCloseLine } from '@remixicon/vue';
import { STAMP_PRESETS, type MarkupSemanticColor, type StampPresetId } from '@xcad/sdk';
import { Button, IconButton } from './ui/button';
import { Input } from './ui/input';

const STAMP_COLOR_CLASS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: 'text-markup-red',
  amber: 'text-markup-amber',
  yellow: 'text-markup-yellow',
  emerald: 'text-markup-emerald',
  cyan: 'text-markup-cyan',
  blue: 'text-markup-blue',
  violet: 'text-markup-violet',
  contrast: 'text-markup-contrast',
};

defineProps<{
  open: boolean;
  selectedPreset: StampPresetId;
  customTitle: string;
  customAuthor: string;
  customDate: string;
}>();

const emit = defineEmits<{
  'update:selectedPreset': [preset: StampPresetId];
  'update:customTitle': [value: string];
  'update:customAuthor': [value: string];
  'update:customDate': [value: string];
  close: [];
}>();

function handlePresetSelect(preset: StampPresetId): void {
  emit('update:selectedPreset', preset);
  if (preset !== 'custom') {
    emit('close');
  }
}
</script>

<template>
  <section
    v-if="open"
    aria-label="工程审图章选择"
    class="fixed left-[326px] top-[max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,calc(50dvh-218px)))] z-[27] pointer-events-auto w-[min(288px,calc(100vw-338px))] max-w-full max-h-[calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px)] flex flex-col overflow-hidden bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window text-foreground text-control max-[640px]:left-[78px] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-[640px]:w-[min(288px,calc(100vw-90px))] max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-76px)]"
    data-testid="stamp-picker-popover"
  >
    <div class="flex items-center justify-between px-3 py-2 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5">
        <RiAwardLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <h2 class="m-0 text-section font-medium text-foreground">审图章样式</h2>
      </div>
      <IconButton label="关闭审图章选择" data-testid="btn-close-stamp-picker" @click="emit('close')">
        <RiCloseLine class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>
    </div>

    <div class="flex-1 min-h-0 overflow-y-auto xcad-scroller">
      <!-- 3x2 6-Stamp Vector Card Grid -->
    <div class="grid grid-cols-3 gap-1.5 p-2.5 border-b border-border">
      <button
        v-for="preset in STAMP_PRESETS"
        :key="preset.id"
        type="button"
        :aria-pressed="selectedPreset === preset.id ? 'true' : 'false'"
        :data-testid="`stamp-preset-${preset.id}`"
        class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1.5 py-2 cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
        :class="
          selectedPreset === preset.id
            ? 'border-focus-accent-border bg-focus-accent-surface text-foreground font-medium'
            : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
        "
        @click="handlePresetSelect(preset.id)"
      >
        <svg
          viewBox="0 0 40 40"
          class="w-8 h-8 shrink-0"
          :class="STAMP_COLOR_CLASS[preset.defaultColor]"
          fill="none"
          aria-hidden="true"
        >
          <circle cx="20" cy="20" r="17" stroke="currentColor" stroke-width="1.6" />
          <circle cx="20" cy="20" r="14" stroke="currentColor" stroke-width="1" />
          <line x1="7" y1="15" x2="33" y2="15" stroke="currentColor" stroke-width="1" />
          <line x1="7" y1="25" x2="33" y2="25" stroke="currentColor" stroke-width="1" />
          <polygon
            v-if="preset.id === 'custom'"
            points="20,7 23,10 20,13 17,10"
            fill="currentColor"
          />
          <circle v-else cx="20" cy="10" r="2" fill="currentColor" />
          <text
            x="20"
            y="22.5"
            text-anchor="middle"
            font-size="8"
            fill="currentColor"
          >
            {{ preset.label }}
          </text>
        </svg>
        <span class="text-meta truncate">{{ preset.label }}</span>
      </button>
    </div>

    <div v-if="selectedPreset === 'custom'" class="flex flex-col gap-2 p-2.5">
      <label class="flex flex-col gap-1">
        <span class="text-meta text-text-secondary">印章标题</span>
        <Input
          :model-value="customTitle"
          placeholder="例如：结构专业复核"
          data-testid="stamp-custom-title"
          @update:model-value="emit('update:customTitle', $event)"
        />
      </label>
      <div class="grid grid-cols-2 gap-2">
        <label class="flex flex-col gap-1 min-w-0">
          <span class="text-meta text-text-secondary">署名</span>
          <Input
            :model-value="customAuthor"
            placeholder="审图人"
            class="min-w-0 w-full"
            data-testid="stamp-custom-author"
            @update:model-value="emit('update:customAuthor', $event)"
          />
        </label>
        <label class="flex flex-col gap-1 min-w-0">
          <span class="text-meta text-text-secondary">日期</span>
          <Input
            :model-value="customDate"
            placeholder="2026-12-01"
            class="min-w-0 w-full"
            data-testid="stamp-custom-date"
            @update:model-value="emit('update:customDate', $event)"
          />
        </label>
      </div>
      <div class="flex justify-end pt-1">
        <Button variant="primary" size="sm" data-testid="btn-confirm-custom-stamp" @click="emit('close')">
          应用自定义章
        </Button>
      </div>
    </div>
    </div>
  </section>
</template>
