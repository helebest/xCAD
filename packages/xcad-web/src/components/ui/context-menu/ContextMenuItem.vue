<script setup lang="ts">
import { DropdownMenuItem } from 'reka-ui';
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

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

const attrs = useAttrs();
const forwardedAttrs = computed(() => {
  const { class: _c, onSelect: _os, onClick: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleSelect(ev: Event): void {
  if (props.disabled) return;
  emit('select', ev);
}
</script>

<template>
  <DropdownMenuItem
    v-bind="forwardedAttrs"
    :disabled="props.disabled"
    :class="
      cn(
        'flex items-center gap-2 w-full min-h-[30px] px-2.5 py-1.5 border-0 bg-transparent',
        'text-control text-foreground text-left rounded-sm cursor-pointer select-none outline-none',
        'transition-colors duration-150 ease-out hover:bg-surface-hover focus:bg-surface-hover',
        'data-[highlighted]:bg-surface-hover data-[disabled]:opacity-45 data-[disabled]:pointer-events-none',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @select="handleSelect"
  >
    <slot />
  </DropdownMenuItem>
</template>
