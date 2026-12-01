<script setup lang="ts">
import {
  DropdownMenuContent,
  DropdownMenuPortal,
  DropdownMenuRoot,
  DropdownMenuTrigger,
} from 'reka-ui';
import { computed, onMounted, onUnmounted } from 'vue';
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    open?: boolean | undefined;
    label?: string | undefined;
    side?: 'top' | 'right' | 'bottom' | 'left';
    align?: 'start' | 'center' | 'end';
    sideOffset?: number;
    collisionPadding?: number;
    contentClass?: string | undefined;
  }>(),
  {
    side: 'bottom',
    align: 'start',
    sideOffset: 6,
    collisionPadding: 12,
  },
);

const rootProps = computed(() => ({
  modal: false,
  ...(props.open !== undefined ? { open: props.open } : {}),
}));

const emit = defineEmits<{
  'update:open': [value: boolean];
}>();

function handleWindowKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' && props.open) {
    emit('update:open', false);
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleWindowKeyDown);
});

onUnmounted(() => {
  window.removeEventListener('keydown', handleWindowKeyDown);
});
</script>

<template>
  <DropdownMenuRoot v-bind="rootProps" @update:open="emit('update:open', $event)">
    <DropdownMenuTrigger as-child>
      <slot name="trigger" />
    </DropdownMenuTrigger>
    <DropdownMenuPortal :disabled="true" :force-mount="true">
      <DropdownMenuContent
        :side="props.side"
        :align="props.align"
        :side-offset="props.sideOffset"
        :collision-padding="props.collisionPadding"
        :aria-label="props.label"
        :class="
          cn(
            'z-40 min-w-[176px] p-1 flex flex-col gap-0.5',
            'bg-surface-elevated backdrop-blur-lg border border-border rounded-md shadow-window',
            'text-control text-foreground',
            contentClass,
          )
        "
      >
        <slot />
      </DropdownMenuContent>
    </DropdownMenuPortal>
  </DropdownMenuRoot>
</template>
