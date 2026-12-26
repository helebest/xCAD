<script setup lang="ts">
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

const props = withDefaults(
  defineProps<{
    modelValue: string;
    options?: readonly SelectOption[] | undefined;
    numeric?: boolean;
    disabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    numeric: false,
    disabled: false,
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: string];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, onChange: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleChange(ev: Event): void {
  emit('update:modelValue', (ev.target as HTMLSelectElement).value);
}
</script>

<template>
  <select
    v-bind="forwardedAttrs"
    :value="modelValue"
    :disabled="disabled"
    :class="
      cn(
        'min-h-[30px] px-2 py-1 border border-border rounded-sm',
        'bg-surface-container text-foreground text-control cursor-pointer',
        'transition-colors duration-150 ease-out focus:outline-none focus:border-focus-accent-border disabled:opacity-50 disabled:cursor-not-allowed',
        numeric && 'font-sans tabular-nums',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @change="handleChange"
  >
    <template v-if="options">
      <option
        v-for="opt in options"
        :key="opt.value"
        :value="opt.value"
        :disabled="opt.disabled"
        class="bg-surface-elevated text-foreground"
      >
        {{ opt.label }}
      </option>
    </template>
    <slot v-else />
  </select>
</template>
