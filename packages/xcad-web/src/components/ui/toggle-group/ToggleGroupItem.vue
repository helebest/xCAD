<script setup lang="ts">
import { computed, inject, onBeforeUnmount, useAttrs, watch } from 'vue';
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

watch(
  () => [props.value, props.disabled] as const,
  ([nextVal, nextDisabled], prev) => {
    if (prev && prev[0] !== nextVal) {
      group?.unregisterItem(prev[0]);
    }
    group?.registerItem(nextVal, nextDisabled);
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  group?.unregisterItem(props.value);
});

const isActive = computed(() => group?.modelValue.value === props.value);
const tabIndex = computed(() => {
  if (props.disabled) return -1;
  if (!group) return 0;
  return group.tabbableValue.value === props.value ? 0 : -1;
});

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
    role="radio"
    :disabled="disabled || undefined"
    :aria-checked="isActive ? 'true' : 'false'"
    :data-state="isActive ? 'on' : 'off'"
    :data-value="props.value"
    :tabindex="tabIndex"
    :class="
      cn(
        'inline-flex items-center justify-center min-h-[26px] px-2.5 py-1 border-0 rounded-sm',
        'bg-transparent text-text-secondary text-control cursor-pointer whitespace-nowrap',
        'transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground',
        'aria-[checked=true]:bg-accent aria-[checked=true]:text-accent-foreground aria-[checked=true]:font-medium',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @click="handleClick"
  >
    <slot />
  </button>
</template>
