<script setup lang="ts">
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    orientation?: 'vertical' | 'horizontal' | 'both';
    class?: string | undefined;
  }>(),
  {
    orientation: 'vertical',
  },
);
</script>

<template>
  <div
    :class="
      cn(
        'xcad-scroller min-h-0 min-w-0',
        orientation === 'vertical' && 'overflow-y-auto overflow-x-hidden',
        orientation === 'horizontal' && 'overflow-x-auto overflow-y-hidden',
        orientation === 'both' && 'overflow-auto',
        props.class,
      )
    "
  >
    <slot />
  </div>
</template>
