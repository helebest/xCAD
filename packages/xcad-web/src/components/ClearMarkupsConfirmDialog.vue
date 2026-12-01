<script setup lang="ts">
import { RiCloseLine, RiErrorWarningLine } from '@remixicon/vue';
import type { ReviewerRole } from '@xcad/sdk';
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { Button } from './ui/button';

const props = defineProps<{
  open: boolean;
  layoutName: string;
  markupCount: number;
  reviewerRole: ReviewerRole;
}>();

const emit = defineEmits<{
  cancel: [];
  confirm: [];
}>();

const dialogRef = ref<HTMLDialogElement | null>(null);
const cancelButtonRef = ref<HTMLButtonElement | null>(null);

const canClearByRole = computed(
  () => props.reviewerRole === 'reviewer' || props.reviewerRole === 'admin',
);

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
  // Reset returnValue per modern-web-guidance `dialog` so stale choices never leak across opens.
  dialog.returnValue = '';
  if (choice === 'confirm' && canClearByRole.value) {
    emit('confirm');
  } else if (props.open) {
    emit('cancel');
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
    aria-labelledby="clear-markups-dialog-title"
    class="w-[min(420px,calc(100vw-24px))] p-0 border border-border rounded-lg bg-surface-elevated text-foreground shadow-window"
    data-testid="clear-markups-dialog"
    @close="handleNativeClose"
  >
    <div class="flex items-center justify-between px-4 py-3 border-b border-border">
      <div class="flex items-center gap-2 min-w-0">
        <RiErrorWarningLine class="w-[18px] h-[18px] text-status-danger shrink-0" aria-hidden="true" />
        <h1 id="clear-markups-dialog-title" class="m-0 text-title font-medium text-foreground truncate">
          清空当前布局全部批注
        </h1>
      </div>
      <form method="dialog">
        <button
          type="submit"
          value="cancel"
          aria-label="关闭清空确认框"
          class="inline-flex items-center justify-center min-w-7 min-h-7 border-0 bg-transparent text-text-secondary rounded-sm cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground"
          data-testid="btn-close-clear-markups"
        >
          <RiCloseLine class="w-4 h-4" aria-hidden="true" />
        </button>
      </form>
    </div>

    <div class="flex flex-col gap-3 px-4 py-3.5 text-body text-foreground">
      <p class="m-0 leading-relaxed">
        即将清空布局「<span class="font-medium">{{ layoutName || 'Model' }}</span>」中的
        <span class="font-mono tabular-nums font-medium">{{ markupCount }}</span>
        条批注。清空后将从当前画布移除，确认继续？
      </p>

      <p
        v-if="!canClearByRole"
        class="m-0 px-2.5 py-2 rounded-sm border border-border bg-surface-hover text-control text-status-warning"
        data-testid="clear-markups-role-warning"
      >
        当前角色为「{{ reviewerRole === 'designer' ? '设计师' : '只读访客' }}」，仅审图员或管理员可执行一键清空。
      </p>
    </div>

    <form
      method="dialog"
      class="flex items-center justify-end gap-2 px-4 py-3 border-t border-border"
    >
      <button
        ref="cancelButtonRef"
        type="submit"
        value="cancel"
        autofocus
        class="inline-flex items-center justify-center min-h-8 px-3 py-1 rounded-sm border border-border bg-surface text-foreground text-control font-medium cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover"
        data-testid="btn-cancel-clear-markups"
      >
        取消
      </button>
      <Button
        type="submit"
        value="confirm"
        variant="danger"
        size="md"
        :disabled="!canClearByRole || markupCount === 0"
        data-testid="btn-confirm-clear-markups"
      >
        确认清空
      </Button>
    </form>
  </dialog>
</template>
