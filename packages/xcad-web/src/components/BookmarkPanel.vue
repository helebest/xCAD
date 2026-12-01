<script setup lang="ts">
import {
  RiAddLine,
  RiBookmarkLine,
  RiCheckLine,
  RiCloseLine,
  RiDeleteBinLine,
  RiEditLine,
  RiFocus3Line,
} from '@remixicon/vue';
import type { BookmarkItem } from '@xcad/sdk';
import { ref } from 'vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

defineProps<{
  open: boolean;
  bookmarks: readonly BookmarkItem[];
  activeLayoutName: string;
  canWrite?: boolean;
}>();

const emit = defineEmits<{
  close: [];
  create: [title: string];
  rename: [bookmarkId: string, title: string];
  remove: [bookmarkId: string];
  jump: [bookmark: BookmarkItem];
}>();

const newTitle = ref('');
const editingId = ref<string | null>(null);
const editingTitle = ref('');

function handleCreate(): void {
  const title = newTitle.value.trim() || `书签 ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
  emit('create', title);
  newTitle.value = '';
}

function beginRename(bm: BookmarkItem): void {
  editingId.value = bm.bookmarkId;
  editingTitle.value = bm.title;
}

function cancelRename(): void {
  editingId.value = null;
  editingTitle.value = '';
}

function commitRename(bookmarkId: string): void {
  const trimmed = editingTitle.value.trim();
  if (trimmed) {
    emit('rename', bookmarkId, trimmed);
  }
  cancelRename();
}
</script>

<template>
  <FloatingPanel
    :open="open"
    title="书签管理"
    title-id="bookmark-panel-title"
    close-label="关闭书签面板"
    close-test-id="btn-close-bookmarks"
    placement="top-right"
    data-testid="bookmark-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiBookmarkLine class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
    </template>
    <template #title-meta>
      <Badge mono>{{ bookmarks.length }}</Badge>
    </template>

    <div class="flex flex-col gap-2 px-3 py-2.5 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5">
        <Input
          v-model="newTitle"
          placeholder="输入书签名称（回车保存当前视口）"
          :disabled="canWrite === false"
          data-testid="bookmark-title-input"
          @keydown.enter.prevent="handleCreate"
        />
        <Button
          variant="primary"
          size="sm"
          :disabled="canWrite === false"
          class="shrink-0 gap-1"
          data-testid="btn-save-bookmark"
          @click="handleCreate"
        >
          <RiAddLine class="w-[14px] h-[14px]" aria-hidden="true" />
          <span>保存</span>
        </Button>
      </div>
      <div class="flex items-center justify-between text-meta text-text-secondary">
        <span class="truncate">当前布局：{{ activeLayoutName || 'Model' }}</span>
        <span v-if="canWrite === false" class="text-status-warning shrink-0">只读</span>
      </div>
    </div>

    <ScrollArea class="flex-1 min-h-0">
      <div
        v-if="bookmarks.length === 0"
        class="px-3 py-6 text-center text-control text-text-secondary"
        data-testid="bookmark-empty-state"
      >
        暂无视口书签，缩放定位后点击「保存」记录常用区域。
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
                v-model="editingTitle"
                data-testid="bookmark-rename-input"
                @keydown.enter.prevent="commitRename(bm.bookmarkId)"
                @keydown.escape.prevent="cancelRename"
              />
              <IconButton
                label="确认重命名"
                data-testid="btn-confirm-bookmark-rename"
                @click="commitRename(bm.bookmarkId)"
              >
                <RiCheckLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
              <IconButton label="取消重命名" @click="cancelRename">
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
              <span class="text-control font-medium truncate w-full">{{ bm.title }}</span>
              <span class="text-meta text-text-secondary font-mono tabular-nums truncate w-full">
                {{ bm.layoutName }} · {{ bm.authorName }}
              </span>
            </button>
            <div class="flex items-center gap-0.5 shrink-0">
              <IconButton
                label="跳转到该书签"
                :data-testid="`btn-focus-bookmark-${bm.bookmarkId}`"
                @click="emit('jump', bm)"
              >
                <RiFocus3Line class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
              <IconButton
                v-if="canWrite !== false"
                label="重命名书签"
                :data-testid="`btn-rename-bookmark-${bm.bookmarkId}`"
                @click="beginRename(bm)"
              >
                <RiEditLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </IconButton>
              <IconButton
                v-if="canWrite !== false"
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
