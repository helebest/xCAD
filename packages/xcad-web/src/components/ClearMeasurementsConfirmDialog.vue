<script setup lang="ts">
import { RiCloseLine, RiErrorWarningLine } from '@remixicon/vue';
import { nextTick, onMounted, ref, watch } from 'vue';
import { Button } from './ui/button';

const props = defineProps<{
  open: boolean;
  layoutName: string;
  measurementCount: number;
}>();

const emit = defineEmits<{
  cancel: [];
  confirm: [];
}>();

const dialogRef = ref<HTMLDialogElement | null>(null);
const cancelButtonRef = ref<HTMLButtonElement | null>(null);

function syncOpen(shouldOpen: boolean): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  const isOpen = dialog.open || dialog.hasAttribute('open');
  if (shouldOpen && !isOpen) {
    if (typeof dialog.showModal === 'function') {
      dialog.showModal();
    } else {
      dialog.setAttribute('open', '');
    }
    void nextTick(() => {
      cancelButtonRef.value?.focus();
    });
  } else if (!shouldOpen && isOpen) {
    if (typeof dialog.close === 'function') {
      dialog.close();
    } else {
      dialog.removeAttribute('open');
    }
  }
}

function handleNativeClose(): void {
  const dialog = dialogRef.value;
  if (!dialog) return;
  const choice = dialog.returnValue;
  dialog.returnValue = '';
  if (choice === 'confirm' && props.measurementCount > 0) {
    emit('confirm');
  } else if (props.open) {
    emit('cancel');
  }
}

function handleCancelClick(): void {
  const dialog = dialogRef.value;
  if (dialog && typeof dialog.close === 'function' && dialog.open) {
    dialog.close('cancel');
  } else {
    emit('cancel');
  }
}

function handleConfirmClick(): void {
  if (props.measurementCount <= 0) return;
  const dialog = dialogRef.value;
  if (dialog && typeof dialog.close === 'function' && dialog.open) {
    dialog.close('confirm');
  } else {
    emit('confirm');
  }
}

watch(
  () => props.open,
  (next) => {
    syncOpen(next);
  },
);

onMounted(() => {
  syncOpen(props.open);
});
</script>

<template>
  <!-- Native modal <dialog>: no role="dialog" or aria-modal; browser handles top-layer, inert, and Esc -->
  <dialog
    ref="dialogRef"
    closedby="closerequest"
    aria-labelledby="clear-measurements-dialog-title"
    class="w-[min(420px,calc(100vw-24px))] p-0 border border-border rounded-lg bg-surface-elevated text-foreground shadow-window overscroll-contain font-sans tabular-nums"
    data-testid="clear-measurements-dialog"
    @close="handleNativeClose"
  >
    <div class="flex items-center justify-between px-4 py-3 border-b border-border">
      <div class="flex items-center gap-2 min-w-0">
        <RiErrorWarningLine class="w-[18px] h-[18px] text-status-danger shrink-0" aria-hidden="true" />
        <h1
          id="clear-measurements-dialog-title"
          class="m-0 text-title font-medium text-foreground truncate"
        >
          清空当前布局全部测量记录
        </h1>
      </div>
      <button
        type="button"
        aria-label="关闭清空确认框"
        class="inline-flex items-center justify-center min-w-7 min-h-7 border-0 bg-transparent text-text-secondary rounded-sm cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
        data-testid="btn-close-clear-measurements"
        @click="handleCancelClick"
      >
        <RiCloseLine class="w-4 h-4" aria-hidden="true" />
      </button>
    </div>

    <div class="flex flex-col gap-3 px-4 py-3.5 text-body text-foreground">
      <p class="m-0 leading-relaxed">
        即将清空布局「<span class="font-medium">{{ layoutName || 'Model' }}</span>」中的
        <span class="font-sans tabular-nums font-medium">{{ measurementCount }}</span>
        条测量记录。清空后将从当前画布移除，确认继续？
      </p>
    </div>

    <div class="flex items-center justify-end gap-2 px-4 py-3 border-t border-border">
      <button
        ref="cancelButtonRef"
        type="button"
        autofocus
        class="inline-flex items-center justify-center min-h-8 px-3 py-1 rounded-sm border border-border bg-surface text-foreground text-control font-medium cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
        data-testid="btn-cancel-clear-measurements"
        @click="handleCancelClick"
      >
        取消
      </button>
      <Button
        type="button"
        variant="danger"
        size="md"
        :disabled="measurementCount === 0"
        data-testid="btn-confirm-clear-measurements"
        @click="handleConfirmClick"
      >
        确认清空
      </Button>
    </div>
  </dialog>
</template>
