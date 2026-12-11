<script setup lang="ts">
import {
  PopoverContent,
  PopoverPortal,
  PopoverRoot,
  PopoverTrigger,
} from 'reka-ui';
import { computed, onMounted, onUnmounted, ref, watch, type PropType } from 'vue';
import { cn } from '../../../lib/utils';

const props = defineProps({
  open: {
    type: Boolean as PropType<boolean | undefined>,
    default: undefined,
  },
  side: {
    type: String as PropType<'top' | 'right' | 'bottom' | 'left'>,
    default: 'bottom',
  },
  align: {
    type: String as PropType<'start' | 'center' | 'end'>,
    default: 'center',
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
  ignoreOutsideSelector: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
});

const emit = defineEmits<{
  'update:open': [value: boolean];
  escapeClose: [];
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

function handleOutsideEvent(ev: Event): void {
  if (!props.ignoreOutsideSelector) return;
  const orig = (ev as CustomEvent<{ originalEvent?: Event }>).detail?.originalEvent ?? ev;
  const target = orig.target as Element | null;
  if (target && typeof target.closest === 'function' && target.closest(props.ignoreOutsideSelector)) {
    ev.preventDefault();
  }
}

function handleWindowKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' && isOpen.value) {
    ev.preventDefault();
    ev.stopImmediatePropagation();
    handleOpenUpdate(false);
    emit('escapeClose');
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
  <PopoverRoot :open="isOpen" @update:open="handleOpenUpdate">
    <PopoverTrigger as-child>
      <slot name="trigger" />
    </PopoverTrigger>
    <PopoverPortal :disabled="true" :force-mount="true">
      <PopoverContent
        data-popover-content="true"
        :side="props.side"
        :align="props.align"
        :side-offset="props.sideOffset"
        :collision-padding="props.collisionPadding"
        :class="
          cn(
            'z-40 min-w-[180px] p-2 bg-surface-elevated backdrop-blur-lg',
            'border border-border rounded-md shadow-window text-foreground text-control',
            'transition-opacity duration-150 ease-out motion-reduce:transition-none',
            props.contentClass,
          )
        "
        @pointer-down-outside="handleOutsideEvent"
        @interact-outside="handleOutsideEvent"
      >
        <slot />
      </PopoverContent>
    </PopoverPortal>
  </PopoverRoot>
</template>
