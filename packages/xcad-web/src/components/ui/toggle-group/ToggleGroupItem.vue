<script setup lang="ts">
import { computed, inject, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';
import { TOGGLE_GROUP_KEY } from './context';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    value: string;
    disabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    disabled: false,
  },
);

const group = inject(TOGGLE_GROUP_KEY, null);
const attrs = useAttrs();

const isActive = computed(() => group?.modelValue.value === props.value);

const forwardedAttrs = computed(() => {
  const { class: _c, onClick: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleClick(): void {
  if (props.disabled) return;
  group?.select(props.value);
}
</script>

<template>
  <button
    v-bind="forwardedAttrs"
    type="button"
    :disabled="disabled || undefined"
    :aria-pressed="isActive ? 'true' : 'false'"
    :data-state="isActive ? 'on' : 'off'"
    :class="
      cn(
        'inline-flex items-center justify-center min-h-[26px] px-2.5 py-1 border-0 rounded-sm',
        'bg-transparent text-text-secondary text-control cursor-pointer whitespace-nowrap',
        'transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground',
        'aria-[pressed=true]:bg-accent aria-[pressed=true]:text-accent-foreground aria-[pressed=true]:font-medium',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @click="handleClick"
  >
    <slot />
  </button>
</template>
