<script setup lang="ts">
import {
  DropdownMenuContent,
  DropdownMenuPortal,
  DropdownMenuRoot,
  DropdownMenuTrigger,
} from 'reka-ui';
import { computed, onMounted, onUnmounted, ref, watch, type PropType } from 'vue';
import { cn } from '../../../lib/utils';

const props = defineProps({
  open: {
    type: Boolean as PropType<boolean | undefined>,
    default: undefined,
  },
  label: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
  side: {
    type: String as PropType<'top' | 'right' | 'bottom' | 'left'>,
    default: 'bottom',
  },
  align: {
    type: String as PropType<'start' | 'center' | 'end'>,
    default: 'start',
  },
  sideOffset: {
    type: Number,
    default: 6,
  },
  collisionPadding: {
    type: Number,
    default: 12,
  },
  contentClass: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
});

const emit = defineEmits<{
  'update:open': [value: boolean];
}>();

const internalOpen = ref(false);
watch(
  () => props.open,
  (next) => {
    if (next !== undefined) {
      internalOpen.value = next;
    }
  },
  { immediate: true },
);

const isOpen = computed(() => (props.open !== undefined ? props.open : internalOpen.value));

function handleOpenUpdate(next: boolean): void {
  internalOpen.value = next;
  emit('update:open', next);
}

function handleWindowKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' && isOpen.value) {
    ev.preventDefault();
    ev.stopImmediatePropagation();
    handleOpenUpdate(false);
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleWindowKeyDown, true);
});

onUnmounted(() => {
  window.removeEventListener('keydown', handleWindowKeyDown, true);
});
</script>

<template>
  <DropdownMenuRoot :open="isOpen" :modal="false" @update:open="handleOpenUpdate">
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
            props.contentClass,
          )
        "
      >
        <slot />
      </DropdownMenuContent>
    </DropdownMenuPortal>
  </DropdownMenuRoot>
</template>
