<script setup lang="ts">
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue: boolean;
    disabled?: boolean;
    tone?: 'accent' | 'focus';
    subordinated?: boolean;
    class?: string | undefined;
  }>(),
  {
    disabled: false,
    tone: 'accent',
    subordinated: false,
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: boolean];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, onChange: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleChange(ev: Event): void {
  emit('update:modelValue', (ev.target as HTMLInputElement).checked);
}
</script>

<template>
  <span
    class="relative inline-flex items-center justify-center min-h-7 shrink-0 select-none"
    :class="disabled ? 'opacity-45 cursor-not-allowed' : 'cursor-pointer'"
  >
    <input
      v-bind="forwardedAttrs"
      type="checkbox"
      role="switch"
      :checked="modelValue"
      :aria-checked="modelValue ? 'true' : 'false'"
      :disabled="disabled"
      class="peer absolute inset-0 w-full h-full opacity-0 m-0 cursor-pointer disabled:cursor-not-allowed"
      @change="handleChange"
    />
    <span
      aria-hidden="true"
      data-switch-track="true"
      :data-state="modelValue ? 'checked' : 'unchecked'"
      :data-tone="tone"
      :data-subordinated="subordinated ? 'true' : undefined"
      :class="
        cn(
          'relative inline-flex items-center w-[34px] h-5 p-0.5 rounded-sm border pointer-events-none',
          'transition-colors duration-100 ease-out motion-reduce:transition-none',
          'peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-focus-accent-border',
          modelValue
            ? subordinated
              ? 'bg-surface-container border-outline forced-colors:bg-[Highlight] forced-colors:border-[Highlight]'
              : tone === 'focus'
                ? 'bg-focus-accent-border border-focus-accent-border forced-colors:bg-[Highlight] forced-colors:border-[Highlight]'
                : 'bg-accent border-accent forced-colors:bg-[Highlight] forced-colors:border-[Highlight]'
            : 'bg-surface-container border-outline forced-colors:bg-[Canvas] forced-colors:border-[ButtonText]',
          props.class,
          attrs.class as string | undefined,
        )
      "
    >
      <span
        data-switch-thumb="true"
        :class="
          cn(
            'block w-3.5 h-3.5 rounded-sm transition-transform duration-100 ease-out motion-reduce:transition-none',
            modelValue
              ? subordinated
                ? 'translate-x-[14px] bg-text-secondary forced-colors:bg-[HighlightText]'
                : 'translate-x-[14px] bg-accent-foreground forced-colors:bg-[HighlightText]'
              : 'translate-x-0 bg-foreground forced-colors:bg-[ButtonText]',
          )
        "
      />
    </span>
  </span>
</template>
