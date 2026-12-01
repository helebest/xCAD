<script setup lang="ts">
import { DropdownMenuSeparator } from 'reka-ui';
import { cn } from '../../../lib/utils';

const props = defineProps<{
  class?: string;
}>();
</script>

<template>
  <DropdownMenuSeparator
    :class="cn('h-0 my-0.5 mx-1 border-0 border-t border-border', props.class)"
  />
</template>
