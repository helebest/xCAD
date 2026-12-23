<script setup lang="ts">
import { RiLoader4Line } from '@remixicon/vue';
import { computed } from 'vue';

const props = withDefaults(
  defineProps<{
    title: string;
    percent?: number | null;
    stageCaption: string;
    telemetryText?: string;
  }>(),
  {
    percent: null,
    telemetryText: '',
  },
);

const normalizedPercent = computed<number | null>(() => {
  if (props.percent === null || props.percent === undefined || !Number.isFinite(props.percent)) {
    return null;
  }
  return Math.max(0, Math.min(100, Math.round(props.percent)));
});

const statusText = computed<string>(() =>
  normalizedPercent.value !== null ? `${normalizedPercent.value}%` : '准备中',
);

const barWidthPct = computed<number>(() => normalizedPercent.value ?? 38);
</script>

<template>
  <div
    class="fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-[28] pointer-events-none w-[min(384px,calc(100vw-32px))] px-4 py-3.5 bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window flex flex-col gap-2.5"
    role="status"
    aria-live="polite"
  >
    <div class="flex items-center justify-between gap-2.5 min-w-0">
      <div class="flex items-center gap-2 min-w-0 flex-1">
        <RiLoader4Line
          class="w-[15px] h-[15px] text-focus-accent animate-spin motion-reduce:animate-none shrink-0"
          aria-hidden="true"
        />
        <span
          class="font-sans text-control font-medium text-foreground truncate"
          :title="title"
          data-testid="loading-card-title"
        >
          {{ title }}
        </span>
      </div>
      <span
        class="font-sans text-control font-medium text-foreground tabular-nums shrink-0"
        data-testid="loading-card-status"
      >
        {{ statusText }}
      </span>
    </div>

    <div
      class="w-full h-1.5 rounded-sm bg-surface-container overflow-hidden"
      role="progressbar"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-valuenow="normalizedPercent ?? undefined"
      :aria-label="title"
      data-testid="loading-card-progressbar"
    >
      <div
        class="h-full rounded-sm bg-focus-accent-border transition-[width] duration-150 ease-out"
        :style="{ width: `${barWidthPct}%` }"
        data-testid="loading-card-fill"
      ></div>
    </div>

    <div class="flex items-center justify-between gap-2 text-meta text-text-secondary">
      <span class="font-sans truncate min-w-0" data-testid="loading-card-caption">
        {{ stageCaption }}
      </span>
      <span
        v-if="telemetryText"
        class="font-sans text-meta text-text-secondary tabular-nums shrink-0 whitespace-nowrap"
        data-testid="loading-card-telemetry"
      >
        {{ telemetryText }}
      </span>
    </div>
  </div>
</template>
