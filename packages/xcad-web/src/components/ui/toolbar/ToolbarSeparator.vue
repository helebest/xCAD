<script setup lang="ts">
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    orientation?: 'vertical' | 'horizontal';
    class?: string | undefined;
  }>(),
  {
    orientation: 'vertical',
  },
);
</script>

<template>
  <span
    role="separator"
    :aria-orientation="orientation"
    :class="
      cn(
        'shrink-0 border-border',
        orientation === 'vertical'
          ? 'h-3.5 w-0 border-l mx-0.5'
          : 'w-full h-0 border-t my-0.5',
        props.class,
      )
    "
  ></span>
</template>
