<script setup lang="ts">
import { TabsList as RekaTabsList } from 'reka-ui';
import { cn } from '../../../lib/utils';

const props = defineProps<{
  label?: string;
  class?: string;
}>();
</script>

<template>
  <RekaTabsList
    :aria-label="label"
    :class="
      cn(
        'inline-flex items-center gap-0.5 p-0.5 border border-border rounded-sm bg-transparent',
        props.class,
      )
    "
  >
    <slot />
  </RekaTabsList>
</template>
