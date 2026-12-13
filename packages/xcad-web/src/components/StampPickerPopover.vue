<script setup lang="ts">
import { RiAwardLine, RiCloseLine } from '@remixicon/vue';
import { STAMP_PRESETS, type StampPresetId } from '@xcad/sdk';
import { Button, IconButton } from './ui/button';
import { Input } from './ui/input';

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
    class="pointer-events-auto w-[min(288px,100%,calc(100vw-24px))] max-w-full bg-surface-elevated backdrop-blur-lg border border-border rounded-md shadow-window text-foreground text-control overflow-hidden"
    data-testid="stamp-picker-popover"
  >
    <div class="flex items-center justify-between px-3 py-2 border-b border-border">
      <div class="flex items-center gap-1.5">
        <RiAwardLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
        <span class="text-section font-medium text-foreground">审图章样式</span>
      </div>
      <IconButton label="关闭审图章选择" data-testid="btn-close-stamp-picker" @click="emit('close')">
        <RiCloseLine class="w-[14px] h-[14px]" aria-hidden="true" />
      </IconButton>
    </div>

    <div class="grid grid-cols-2 gap-1.5 p-2.5 border-b border-border">
      <Button
        v-for="preset in STAMP_PRESETS"
        :key="preset.id"
        variant="ghost"
        size="sm"
        :pressed="selectedPreset === preset.id"
        class="justify-start px-2 py-1.5 border border-border"
        :data-testid="`stamp-preset-${preset.id}`"
        @click="handlePresetSelect(preset.id)"
      >
        <span class="truncate">{{ preset.label }}</span>
      </Button>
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
  </section>
</template>
