<script setup lang="ts">
import { RiCloseLine } from '@remixicon/vue';
import { computed, onMounted, onUnmounted, ref, useAttrs, watch } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    open: boolean;
    title: string;
    titleId: string;
    closeLabel?: string;
    closeTestId?: string | undefined;
    closeDisabled?: boolean;
    closedBy?: 'any' | 'closerequest' | 'none';
    headerClass?: string | undefined;
    class?: string | undefined;
  }>(),
  {
    closeLabel: '关闭对话框',
    closeDisabled: false,
    closedBy: 'any',
  },
);

const emit = defineEmits<{
  close: [];
}>();

const attrs = useAttrs();
const dialogRef = ref<HTMLDialogElement | null>(null);
let pressedOutside = false;

const forwardedAttrs = computed(() => {
  const { class: _c, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function isOutsideDialog(ev: PointerEvent, dialog: HTMLDialogElement): boolean {
  const rect = dialog.getBoundingClientRect();
  return (
    ev.clientX < rect.left ||
    ev.clientX > rect.right ||
    ev.clientY < rect.top ||
    ev.clientY > rect.bottom
  );
}

function handlePointerDown(ev: PointerEvent): void {
  const dialog = dialogRef.value;
  if (!dialog || props.closedBy !== 'any') return;
  pressedOutside = isOutsideDialog(ev, dialog);
}

function handlePointerUp(ev: PointerEvent): void {
  const dialog = dialogRef.value;
  if (!dialog || props.closedBy !== 'any') return;
  if (pressedOutside && isOutsideDialog(ev, dialog)) {
    dialog.close();
  }
  pressedOutside = false;
}

const isCloseBlocked = computed(() => Boolean(props.closeDisabled) || props.closedBy === 'none');

function handleNativeCancel(ev: Event): void {
  if (isCloseBlocked.value) {
    ev.preventDefault();
  }
}

function handleCloseFormSubmit(ev: Event): void {
  if (isCloseBlocked.value) {
    ev.preventDefault();
  }
}

function handleNativeClose(): void {
  const dialog = dialogRef.value;
  if (dialog) {
    dialog.returnValue = '';
  }
  if (isCloseBlocked.value && props.open) {
    syncDialogState(true);
    return;
  }
  if (props.open) {
    emit('close');
  }
}

function syncDialogState(shouldOpen: boolean): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  const isNativeOpen = dialog.open || dialog.hasAttribute('open');
  if (shouldOpen && !isNativeOpen) {
    if (typeof dialog.showModal === 'function') {
      dialog.showModal();
    } else {
      dialog.setAttribute('open', '');
    }
  } else if (!shouldOpen && isNativeOpen) {
    if (typeof dialog.close === 'function') {
      dialog.close();
    } else {
      dialog.removeAttribute('open');
    }
  }
}

watch(
  () => props.open,
  (next) => {
    syncDialogState(next);
  },
);

onMounted(() => {
  const dialog = dialogRef.value;
  if (dialog && !('closedBy' in HTMLDialogElement.prototype)) {
    dialog.addEventListener('pointerdown', handlePointerDown);
    dialog.addEventListener('pointerup', handlePointerUp);
  }
  syncDialogState(props.open);
});

onUnmounted(() => {
  const dialog = dialogRef.value;
  if (dialog) {
    dialog.removeEventListener('pointerdown', handlePointerDown);
    dialog.removeEventListener('pointerup', handlePointerUp);
  }
});
</script>

<template>
  <dialog
    ref="dialogRef"
    v-bind="forwardedAttrs"
    :closedby="closedBy"
    :aria-labelledby="titleId"
    :class="
      cn(
        'w-[min(440px,calc(100vw-24px))] p-0 border border-border rounded-lg',
        'bg-surface-elevated text-foreground shadow-window',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @cancel="handleNativeCancel"
    @close="handleNativeClose"
  >
    <div :class="cn('flex items-center justify-between px-4 py-3 border-b border-border shrink-0', props.headerClass)">
      <div class="flex items-center gap-2 min-w-0">
        <slot name="title-icon" />
        <h1 :id="titleId" class="m-0 text-title font-medium text-foreground truncate">
          {{ title }}
        </h1>
      </div>
      <form method="dialog" @submit="handleCloseFormSubmit">
        <button
          type="submit"
          :disabled="isCloseBlocked"
          class="inline-flex items-center justify-center min-w-7 min-h-7 border-0 bg-transparent text-text-secondary rounded-sm cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground disabled:opacity-40 disabled:cursor-not-allowed"
          :aria-label="closeLabel"
          autofocus
          :data-testid="closeTestId"
        >
          <RiCloseLine class="w-4 h-4" aria-hidden="true" />
        </button>
      </form>
    </div>

    <div class="flex flex-col min-h-0 flex-1">
      <slot />
    </div>
  </dialog>
</template>
