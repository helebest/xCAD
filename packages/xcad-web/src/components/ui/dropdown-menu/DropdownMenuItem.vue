<script setup lang="ts">
import { DropdownMenuItem as RekaDropdownMenuItem } from 'reka-ui';
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    disabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    disabled: false,
  },
);

const emit = defineEmits<{
  select: [ev: Event];
}>();
</script>

<template>
  <RekaDropdownMenuItem
    :disabled="props.disabled"
    :class="
      cn(
        'flex items-center gap-2 w-full min-h-[30px] px-2.5 py-1.5 rounded-sm',
        'text-control text-foreground text-left cursor-pointer select-none outline-none',
        'transition-colors duration-150 ease-out hover:bg-surface-hover focus:bg-surface-hover',
        'data-[highlighted]:bg-surface-hover data-[disabled]:opacity-45 data-[disabled]:pointer-events-none',
        props.class,
      )
    "
    @select="emit('select', $event)"
  >
    <slot />
  </RekaDropdownMenuItem>
</template>
