<script setup lang="ts">
import {
  PopoverContent,
  PopoverPortal,
  PopoverRoot,
  PopoverTrigger,
} from 'reka-ui';
import { computed, onMounted, onUnmounted } from 'vue';
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    open?: boolean | undefined;
    side?: 'top' | 'right' | 'bottom' | 'left';
    align?: 'start' | 'center' | 'end';
    sideOffset?: number;
    collisionPadding?: number;
    contentClass?: string | undefined;
  }>(),
  {
    side: 'bottom',
    align: 'center',
    sideOffset: 6,
    collisionPadding: 12,
  },
);

const rootProps = computed(() => (props.open !== undefined ? { open: props.open } : {}));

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
  <PopoverRoot v-bind="rootProps" @update:open="emit('update:open', $event)">
    <PopoverTrigger as-child>
      <slot name="trigger" />
    </PopoverTrigger>
    <PopoverPortal :disabled="true" :force-mount="true">
      <PopoverContent
        :side="props.side"
        :align="props.align"
        :side-offset="props.sideOffset"
        :collision-padding="props.collisionPadding"
        :class="
          cn(
            'z-40 min-w-[180px] p-2 bg-surface-elevated backdrop-blur-lg',
            'border border-border rounded-md shadow-window text-foreground text-control',
            'transition-opacity duration-150 ease-out motion-reduce:transition-none',
            contentClass,
          )
        "
      >
        <slot />
      </PopoverContent>
    </PopoverPortal>
  </PopoverRoot>
</template>
