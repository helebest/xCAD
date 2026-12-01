<script setup lang="ts">
import {
  DropdownMenuContent,
  DropdownMenuPortal,
  DropdownMenuRoot,
  DropdownMenuTrigger,
} from 'reka-ui';
import { computed, onMounted, onUnmounted, useAttrs, watch } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    open: boolean;
    x: number;
    y: number;
    label?: string;
    collisionPadding?: number;
    class?: string | undefined;
  }>(),
  {
    label: '快捷菜单',
    collisionPadding: 12,
  },
);

const emit = defineEmits<{
  close: [];
}>();

const attrs = useAttrs();
let previouslyFocusedEl: HTMLElement | null = null;

const forwardedAttrs = computed(() => {
  const { class: _c, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

const anchorStyle = computed(() => {
  const maxW = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const maxH = typeof window !== 'undefined' ? window.innerHeight : 720;
  const left = Math.max(8, Math.min(props.x, maxW - 8));
  const top = Math.max(8, Math.min(props.y, maxH - 8));
  return {
    left: `${left}px`,
    top: `${top}px`,
  };
});

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen && typeof document !== 'undefined') {
      const active = document.activeElement as HTMLElement | null;
      if (active && active !== document.body && active.getAttribute('aria-hidden') !== 'true') {
        previouslyFocusedEl = active;
      } else {
        previouslyFocusedEl = null;
      }
    }
  },
);

function handleCloseAutoFocus(ev: Event): void {
  // Never restore focus onto the 0x0 aria-hidden anchor span.
  ev.preventDefault();
  const target = previouslyFocusedEl;
  previouslyFocusedEl = null;
  if (target && target.isConnected && target.getAttribute('aria-hidden') !== 'true') {
    target.focus({ preventScroll: true });
  }
}

function handleWindowKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' && props.open) {
    ev.preventDefault();
    ev.stopImmediatePropagation();
    emit('close');
  }
}

function handleOpenUpdate(nextOpen: boolean): void {
  if (!nextOpen && props.open) {
    emit('close');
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
  <DropdownMenuRoot :open="props.open" :modal="false" @update:open="handleOpenUpdate">
    <DropdownMenuTrigger as-child>
      <span
        class="fixed w-0 h-0 pointer-events-none"
        :style="anchorStyle"
        tabindex="-1"
        aria-hidden="true"
      ></span>
    </DropdownMenuTrigger>
    <DropdownMenuPortal :disabled="true" :force-mount="true">
      <DropdownMenuContent
        v-bind="forwardedAttrs"
        side="bottom"
        align="start"
        :side-offset="2"
        :collision-padding="props.collisionPadding"
        :aria-label="props.label"
        :loop="true"
        :class="
          cn(
            'z-40 min-w-[176px] p-1 flex flex-col gap-0.5',
            'bg-surface-elevated backdrop-blur-lg border border-border rounded-md shadow-window',
            'outline-none',
            props.class,
            attrs.class as string | undefined,
          )
        "
        @close-auto-focus="handleCloseAutoFocus"
      >
        <slot />
      </DropdownMenuContent>
    </DropdownMenuPortal>
  </DropdownMenuRoot>
</template>
