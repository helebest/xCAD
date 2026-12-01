<script setup lang="ts">
import { TabsTrigger as RekaTabsTrigger } from 'reka-ui';
import { computed, inject, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';
import { TABS_SELECT_KEY } from './context';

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

const tabsSelect = inject(TABS_SELECT_KEY, null);
const attrs = useAttrs();
const forwardedAttrs = computed(() => {
  const { class: _c, onClick: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleClick(): void {
  if (!props.disabled) {
    tabsSelect?.select(props.value);
  }
}
</script>

<template>
  <RekaTabsTrigger
    v-bind="forwardedAttrs"
    :value="props.value"
    :disabled="props.disabled"
    :class="
      cn(
        'inline-flex items-center justify-center gap-1.5 min-h-[26px] px-2.5 py-1',
        'border-0 bg-transparent text-text-secondary text-control rounded-sm cursor-pointer whitespace-nowrap',
        'transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground',
        'data-[state=active]:bg-accent data-[state=active]:text-accent-foreground data-[state=active]:font-medium',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @click="handleClick"
  >
    <slot />
  </RekaTabsTrigger>
</template>
