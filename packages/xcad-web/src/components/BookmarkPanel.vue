<script setup lang="ts">
import {
  RiBookmarkLine,
  RiCheckLine,
  RiCloseLine,
  RiDeleteBinLine,
  RiEditLine,
} from '@remixicon/vue';
import type { BookmarkItem } from '@xcad/sdk';
import { nextTick, ref, watch } from 'vue';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

const props = withDefaults(
  defineProps<{
    open: boolean;
    bookmarks: readonly BookmarkItem[];
    canManageBookmarks?: boolean;
    suppressOpenFocus?: boolean;
  }>(),
  {
    canManageBookmarks: true,
    suppressOpenFocus: false,
  },
);

const emit = defineEmits<{
  close: [];
  create: [title: string];
  rename: [bookmarkId: string, title: string];
  remove: [bookmarkId: string];
  jump: [bookmark: BookmarkItem];
}>();

const createInputRef = ref<InstanceType<typeof Input> | null>(null);
const renameInputRef = ref<InstanceType<typeof Input> | null>(null);
const renameButtonEls = new Map<string, HTMLElement>();
const newTitle = ref('');
const editingId = ref<string | null>(null);
const editingTitle = ref('');

function setRenameInputRef(el: unknown): void {
  renameInputRef.value = (el as InstanceType<typeof Input> | null) ?? null;
}

function setRenameButtonRef(bookmarkId: string, el: unknown): void {
  const domEl =
    el && typeof el === 'object' && '$el' in el
      ? ((el as { $el?: unknown }).$el as HTMLElement | null)
      : (el as HTMLElement | null);
  if (domEl instanceof HTMLElement) {
    renameButtonEls.set(bookmarkId, domEl);
  } else {
    renameButtonEls.delete(bookmarkId);
  }
}

function restoreRenameFocus(bookmarkId: string): void {
  void nextTick(() => {
    renameButtonEls.get(bookmarkId)?.focus();
  });
}

function handleCreate(): void {
  const title = newTitle.value.trim() || `书签 ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
  emit('create', title);
  newTitle.value = '';
}

function handleCreateKeyDown(ev: KeyboardEvent): void {
  if (ev.isComposing) return;
  if (ev.key === 'Enter') {
    ev.preventDefault();
    handleCreate();
  } else if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    if (newTitle.value.length > 0) {
      newTitle.value = '';
      createInputRef.value?.focus();
    } else {
      emit('close');
    }
  }
}

function beginRename(bm: BookmarkItem): void {
  editingId.value = bm.bookmarkId;
  editingTitle.value = bm.title;
  void nextTick(() => {
    renameInputRef.value?.focus();
    renameInputRef.value?.select();
  });
}

function cancelRename(restoreFocus = false): void {
  const prevId = editingId.value;
  editingId.value = null;
  editingTitle.value = '';
  if (restoreFocus && prevId) {
    restoreRenameFocus(prevId);
  }
}

function commitRename(bookmarkId: string): void {
  const trimmed = editingTitle.value.trim();
  if (trimmed) {
    emit('rename', bookmarkId, trimmed);
  }
  cancelRename(true);
}

function handleRenameKeyDown(ev: KeyboardEvent, bookmarkId: string): void {
  if (ev.isComposing) return;
  if (ev.key === 'Enter') {
    ev.preventDefault();
    commitRename(bookmarkId);
  } else if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    cancelRename(true);
  }
}

watch(
  () => props.open,
  async (isOpen) => {
    if (!isOpen) {
      newTitle.value = '';
      editingId.value = null;
      editingTitle.value = '';
      return;
    }
    if (!props.canManageBookmarks || props.suppressOpenFocus) return;
    if (
      typeof document !== 'undefined' &&
      document.querySelector('[data-popover-content="true"][data-state="open"]')
    ) {
      return;
    }
    await nextTick();
    if (
      typeof document !== 'undefined' &&
      document.querySelector('[data-popover-content="true"][data-state="open"]')
    ) {
      return;
    }
    createInputRef.value?.focus();
  },
  { immediate: true },
);
</script>

<template>
  <FloatingPanel
    :open="open"
    title="书签管理"
    title-id="bookmark-panel-title"
    close-label="关闭书签面板"
    close-test-id="btn-close-bookmarks"
    placement="left-rail"
    data-testid="bookmark-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiBookmarkLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <div
      v-if="canManageBookmarks"
      class="flex items-center gap-1.5 px-3 py-2 border-b border-border shrink-0"
    >
      <Input
        ref="createInputRef"
        v-model="newTitle"
        clearable
        clear-label="清空书签名称"
        clear-test-id="bookmark-title-clear"
        aria-label="书签名称"
        placeholder="输入书签名称"
        data-testid="bookmark-title-input"
        @keydown="handleCreateKeyDown"
      />
      <Button
        variant="primary"
        size="sm"
        class="shrink-0"
        data-testid="btn-save-bookmark"
        @click="handleCreate"
      >
        创建
      </Button>
    </div>

    <ScrollArea class="flex-1 min-h-0">
      <div
        v-if="bookmarks.length === 0"
        class="px-3 py-5 text-center text-meta text-text-secondary"
        data-testid="bookmark-empty-state"
      >
        暂无书签
      </div>

      <ul v-else class="m-0 p-0 list-none divide-y divide-border" data-testid="bookmark-list">
        <li
          v-for="bm in bookmarks"
          :key="bm.bookmarkId"
          class="flex items-center justify-between gap-2 px-3 py-2 hover:bg-surface-hover transition-colors duration-150 ease-out"
          :data-testid="`bookmark-row-${bm.bookmarkId}`"
        >
          <template v-if="editingId === bm.bookmarkId">
            <div class="flex items-center gap-1 flex-1 min-w-0">
              <Input
                :ref="setRenameInputRef"
                v-model="editingTitle"
                aria-label="重命名书签"
                placeholder="输入书签名称"
                data-testid="bookmark-rename-input"
                @keydown="handleRenameKeyDown($event, bm.bookmarkId)"
              />
              <IconButton
                label="确认重命名"
                data-testid="btn-confirm-bookmark-rename"
                @click="commitRename(bm.bookmarkId)"
              >
                <RiCheckLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
              <IconButton label="取消重命名" @click="cancelRename(true)">
                <RiCloseLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
            </div>
          </template>

          <template v-else>
            <button
              type="button"
              class="flex-1 min-w-0 flex flex-col items-start gap-0.5 border-0 bg-transparent p-0 text-left cursor-pointer text-foreground"
              :data-testid="`bookmark-jump-${bm.bookmarkId}`"
              @click="emit('jump', bm)"
            >
              <span class="font-sans text-control font-medium tabular-nums truncate w-full">
                {{ bm.title }}
              </span>
              <span class="font-sans text-meta text-text-secondary tabular-nums truncate w-full">
                {{ bm.layoutName }} · {{ bm.authorName }}
              </span>
            </button>
            <div class="flex items-center gap-0.5 shrink-0">
              <IconButton
                v-if="canManageBookmarks"
                :ref="(el) => setRenameButtonRef(bm.bookmarkId, el)"
                label="重命名书签"
                :data-testid="`btn-rename-bookmark-${bm.bookmarkId}`"
                @click="beginRename(bm)"
              >
                <RiEditLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
              <IconButton
                v-if="canManageBookmarks"
                label="删除书签"
                :data-testid="`btn-delete-bookmark-${bm.bookmarkId}`"
                @click="emit('remove', bm.bookmarkId)"
              >
                <RiDeleteBinLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
            </div>
          </template>
        </li>
      </ul>
    </ScrollArea>
  </FloatingPanel>
</template>
