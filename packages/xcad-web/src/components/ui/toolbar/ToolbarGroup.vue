<script setup lang="ts">
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    label: string;
    orientation?: 'horizontal' | 'vertical';
    class?: string | undefined;
  }>(),
  {
    orientation: 'horizontal',
  },
);
</script>

<template>
  <div
    role="group"
    :aria-label="label"
    :class="
      cn(
        'inline-flex items-center',
        orientation === 'vertical' ? 'flex-col gap-0.5' : 'flex-row gap-1',
        props.class,
      )
    "
  >
    <slot />
  </div>
</template>
