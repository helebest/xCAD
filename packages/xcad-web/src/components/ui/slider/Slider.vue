<script setup lang="ts">
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue: number;
    min?: number;
    max?: number;
    step?: number;
    disabled?: boolean;
    decimals?: number;
    tone?: 'accent' | 'focus';
    subordinated?: boolean;
    class?: string | undefined;
  }>(),
  {
    min: 0,
    max: 100,
    step: 1,
    disabled: false,
    decimals: 1,
    tone: 'accent',
    subordinated: false,
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: number];
  commit: [value: number];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, style: _s, onInput: _oi, onChange: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

const sliderPercent = computed<number>(() => {
  const span = props.max - props.min;
  if (!Number.isFinite(span) || span <= 0) return 0;
  const pct = ((props.modelValue - props.min) / span) * 100;
  return Math.max(0, Math.min(100, pct));
});

const sliderStyle = computed(() => [
  attrs.style as Record<string, string> | string | undefined,
  { '--slider-pct': `${sliderPercent.value.toFixed(2)}%` },
]);

function parseNumber(ev: Event): number | null {
  const raw = Number.parseFloat((ev.target as HTMLInputElement).value);
  if (!Number.isFinite(raw)) return null;
  const scale = Math.pow(10, Math.max(0, props.decimals));
  return Math.round(raw * scale) / scale;
}

function handleInput(ev: Event): void {
  const parsed = parseNumber(ev);
  if (parsed !== null) {
    emit('update:modelValue', parsed);
  }
}

function handleChange(ev: Event): void {
  const parsed = parseNumber(ev);
  if (parsed !== null) {
    emit('commit', parsed);
  }
}
</script>

<template>
  <input
    v-bind="forwardedAttrs"
    type="range"
    :min="min"
    :max="max"
    :step="step"
    :value="modelValue"
    :disabled="disabled"
    :data-tone="tone"
    :data-subordinated="subordinated ? 'true' : undefined"
    :style="sliderStyle"
    :class="
      cn(
        'xcad-slider w-[120px] m-0 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @input="handleInput"
    @change="handleChange"
  />
</template>
