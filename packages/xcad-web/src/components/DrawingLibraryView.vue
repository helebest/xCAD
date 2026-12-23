<script setup lang="ts">
import {
  RiAddLine,
  RiArrowDownSLine,
  RiArrowLeftSLine,
  RiArrowRightSLine,
  RiArrowUpSLine,
  RiCheckLine,
  RiCloseLine,
  RiDeleteBinLine,
  RiEraserLine,
  RiErrorWarningLine,
  RiFileTextLine,
  RiImageAddLine,
  RiLayoutGridLine,
  RiListCheck,
  RiMoreLine,
  RiRefreshLine,
  RiSearchLine,
  RiUploadCloud2Line,
} from '@remixicon/vue';
import { computed, nextTick, ref, watch } from 'vue';
import {
  DEFAULT_GRID_PAGE_SIZE,
  DEFAULT_LIST_PAGE_SIZE,
  LIBRARY_PAGE_SIZE_OPTIONS,
  LIBRARY_STORAGE_PAGE_SIZE_KEY,
  filterLibraryDrawings,
  formatDrawingFileSize,
  formatRelativeTimeZh,
  paginateLibraryDrawings,
  readSavedLibraryPageSize,
  readSavedLibraryViewMode,
  saveLibraryPageSize,
  saveLibraryViewMode,
  type LibraryDrawingItem,
  type LibraryPageSize,
  type LibraryViewMode,
} from '../lib/drawing-library-store';
import MiddleEllipsisText from './MiddleEllipsisText.vue';
import XCadLogo from './XCadLogo.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { Dialog } from './ui/dialog';
import { Popover } from './ui/popover';

const props = withDefaults(
  defineProps<{
    items: readonly LibraryDrawingItem[];
    loading?: boolean;
    loadError?: string | null;
    hasCachedServerItems?: boolean;
    openingDocId?: string | null;
    unsavedDocIds?: ReadonlySet<string> | readonly string[];
    deleteDrawing?: (docId: string) => Promise<void>;
    canUploadDrawing?: boolean;
    canDeleteDrawing?: boolean;
  }>(),
  {
    loading: false,
    loadError: null,
    hasCachedServerItems: false,
    openingDocId: null,
    unsavedDocIds: () => [],
    canUploadDrawing: true,
    canDeleteDrawing: true,
  },
);

const emit = defineEmits<{
  openDrawing: [item: LibraryDrawingItem];
  closeDrawing: [docId: string];
  updateVersion: [item: LibraryDrawingItem];
  deleteDrawing: [docId: string];
  uploadCompanion: [docId: string];
  openUpload: [];
  refresh: [];
}>();

function hasStoredPageSize(): boolean {
  try {
    return localStorage.getItem(LIBRARY_STORAGE_PAGE_SIZE_KEY) !== null;
  } catch {
    return false;
  }
}

const librarySectionRef = ref<HTMLElement | null>(null);
const gridTabRef = ref<HTMLButtonElement | null>(null);
const listTabRef = ref<HTMLButtonElement | null>(null);
const pageSizeTriggerRef = ref<HTMLButtonElement | null>(null);
const pageSizeListboxRef = ref<HTMLUListElement | null>(null);
const searchKeyword = ref<string>('');
const viewMode = ref<LibraryViewMode>(readSavedLibraryViewMode());
const hasManualPageSize = ref<boolean>(hasStoredPageSize());
const pageSize = ref<LibraryPageSize>(readSavedLibraryPageSize(viewMode.value));
const pageSizeOpen = ref<boolean>(false);
const activePageSizeOptionIdx = ref<number>(
  Math.max(0, LIBRARY_PAGE_SIZE_OPTIONS.indexOf(pageSize.value)),
);
const currentPage = ref<number>(1);
const openMoreDocId = ref<string | null>(null);
const pendingClearCacheItem = ref<LibraryDrawingItem | null>(null);
const pendingDeleteItem = ref<LibraryDrawingItem | null>(null);
const isDeletingDrawing = ref<boolean>(false);
const deleteDrawingError = ref<string | null>(null);

const unsavedDocIdSet = computed<ReadonlySet<string>>(() =>
  props.unsavedDocIds instanceof Set ? props.unsavedDocIds : new Set(props.unsavedDocIds ?? []),
);

const filteredItems = computed(() => filterLibraryDrawings(props.items, searchKeyword.value));

const pagination = computed(() =>
  paginateLibraryDrawings(filteredItems.value, currentPage.value, pageSize.value),
);

const isFiltered = computed(() => searchKeyword.value.trim().length > 0);

type PaginationToken = number | 'ellipsis-left' | 'ellipsis-right';

const paginationTokens = computed<PaginationToken[]>(() => {
  const total = pagination.value.totalPages;
  const cur = pagination.value.currentPage;
  if (total <= 7) {
    return Array.from({ length: total }, (_, idx) => idx + 1);
  }
  const tokens: PaginationToken[] = [1];
  const winStart = cur <= 3 ? 2 : cur >= total - 2 ? Math.max(2, total - 2) : Math.max(2, cur - 1);
  const winEnd = cur <= 3 ? Math.min(total - 1, 3) : cur >= total - 2 ? total - 1 : Math.min(total - 1, cur + 1);
  if (winStart === 3) {
    tokens.push(2);
  } else if (winStart > 3) {
    tokens.push('ellipsis-left');
  }
  for (let p = winStart; p <= winEnd; p += 1) {
    tokens.push(p);
  }
  if (winEnd === total - 2) {
    tokens.push(total - 1);
  } else if (winEnd < total - 2) {
    tokens.push('ellipsis-right');
  }
  tokens.push(total);
  return tokens;
});

watch(
  [pageSizeOpen, pageSizeListboxRef],
  ([isOpen, listboxEl], [prevOpen]) => {
    if (!isOpen) return;
    if (!prevOpen) {
      const idx = LIBRARY_PAGE_SIZE_OPTIONS.indexOf(pageSize.value);
      activePageSizeOptionIdx.value = idx >= 0 ? idx : 0;
    }
    if (listboxEl) {
      focusPageSizeOption(activePageSizeOptionIdx.value);
    }
  },
  { flush: 'post' },
);

watch(searchKeyword, () => {
  currentPage.value = 1;
});

watch(
  () => pagination.value.totalPages,
  (nextTotalPages) => {
    if (currentPage.value > nextTotalPages) {
      currentPage.value = nextTotalPages;
    }
  },
);

function resetScrollTop(): void {
  if (librarySectionRef.value) {
    librarySectionRef.value.scrollTop = 0;
  }
}

function setViewMode(next: LibraryViewMode): void {
  if (viewMode.value === next) return;
  openMoreDocId.value = null;
  viewMode.value = next;
  saveLibraryViewMode(next);
  if (!hasManualPageSize.value) {
    pageSize.value = next === 'list' ? DEFAULT_LIST_PAGE_SIZE : DEFAULT_GRID_PAGE_SIZE;
  }
  currentPage.value = 1;
  resetScrollTop();
}

function handleViewSwitchKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  let next: LibraryViewMode | null = null;
  if (ev.key === 'ArrowRight' || ev.key === 'ArrowLeft') {
    next = viewMode.value === 'grid' ? 'list' : 'grid';
  } else if (ev.key === 'Home') {
    next = 'grid';
  } else if (ev.key === 'End') {
    next = 'list';
  }
  if (!next) return;
  ev.preventDefault();
  setViewMode(next);
  if (next === 'grid') {
    gridTabRef.value?.focus({ preventScroll: true });
  } else {
    listTabRef.value?.focus({ preventScroll: true });
  }
}

function handleMoreOpenChange(docId: string, open: boolean): void {
  if (open) {
    openMoreDocId.value = docId;
  } else if (openMoreDocId.value === docId) {
    openMoreDocId.value = null;
  }
}

function requestClearCache(item: LibraryDrawingItem): void {
  openMoreDocId.value = null;
  if (unsavedDocIdSet.value.has(item.docId)) {
    pendingClearCacheItem.value = item;
    return;
  }
  emit('closeDrawing', item.docId);
}

function cancelClearCacheConfirm(): void {
  pendingClearCacheItem.value = null;
}

function confirmClearCache(): void {
  const item = pendingClearCacheItem.value;
  pendingClearCacheItem.value = null;
  if (!item) return;
  emit('closeDrawing', item.docId);
}

function requestUpdateVersion(item: LibraryDrawingItem): void {
  openMoreDocId.value = null;
  emit('updateVersion', item);
}

function requestDeleteDrawing(item: LibraryDrawingItem): void {
  openMoreDocId.value = null;
  deleteDrawingError.value = null;
  pendingDeleteItem.value = item;
}

function cancelDeleteDrawingConfirm(): void {
  if (isDeletingDrawing.value) return;
  pendingDeleteItem.value = null;
  deleteDrawingError.value = null;
}

async function confirmDeleteDrawing(): Promise<void> {
  const item = pendingDeleteItem.value;
  if (!item || isDeletingDrawing.value) return;
  if (!props.deleteDrawing) {
    pendingDeleteItem.value = null;
    deleteDrawingError.value = null;
    emit('deleteDrawing', item.docId);
    return;
  }
  isDeletingDrawing.value = true;
  deleteDrawingError.value = null;
  try {
    await props.deleteDrawing(item.docId);
    pendingDeleteItem.value = null;
  } catch (err) {
    deleteDrawingError.value = err instanceof Error ? err.message : String(err);
  } finally {
    isDeletingDrawing.value = false;
  }
}

function focusPageSizeOption(index: number): void {
  const listbox = pageSizeListboxRef.value;
  if (!listbox) return;
  const opts = Array.from(listbox.querySelectorAll<HTMLElement>('[role="option"]'));
  opts[index]?.focus({ preventScroll: true });
}

function selectPageSize(next: LibraryPageSize): void {
  hasManualPageSize.value = true;
  pageSize.value = next;
  saveLibraryPageSize(next);
  currentPage.value = 1;
  pageSizeOpen.value = false;
  resetScrollTop();
  void nextTick(() => {
    pageSizeTriggerRef.value?.focus({ preventScroll: true });
  });
}

function handlePageSizeTriggerKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault();
    if (pageSizeOpen.value && pageSizeListboxRef.value) {
      handlePageSizeListboxKeyDown(ev);
      return;
    }
    pageSizeOpen.value = true;
  }
}

function handlePageSizeListboxKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  const total: number = LIBRARY_PAGE_SIZE_OPTIONS.length;
  if (total === 0) return;

  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    pageSizeOpen.value = false;
    void nextTick(() => {
      pageSizeTriggerRef.value?.focus({ preventScroll: true });
    });
    return;
  }

  let nextIdx: number | null = null;
  if (ev.key === 'ArrowDown') {
    nextIdx = (activePageSizeOptionIdx.value + 1) % total;
  } else if (ev.key === 'ArrowUp') {
    nextIdx = (activePageSizeOptionIdx.value - 1 + total) % total;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = total - 1;
  } else if (ev.key === 'Enter' || ev.key === ' ') {
    ev.preventDefault();
    const chosen = LIBRARY_PAGE_SIZE_OPTIONS[activePageSizeOptionIdx.value];
    if (chosen !== undefined) {
      selectPageSize(chosen);
    }
    return;
  }

  if (nextIdx !== null) {
    ev.preventDefault();
    activePageSizeOptionIdx.value = nextIdx;
    focusPageSizeOption(nextIdx);
  }
}

function handlePageSizeEscapeClose(): void {
  void nextTick(() => {
    pageSizeTriggerRef.value?.focus({ preventScroll: true });
  });
}

function goToPage(page: number): void {
  const clamped = Math.min(Math.max(1, page), pagination.value.totalPages);
  if (clamped !== currentPage.value) {
    currentPage.value = clamped;
    resetScrollTop();
  }
}

function clearFilters(): void {
  searchKeyword.value = '';
  currentPage.value = 1;
  resetScrollTop();
}

function goPrevPage(): void {
  if (pagination.value.currentPage > 1) {
    currentPage.value = pagination.value.currentPage - 1;
    resetScrollTop();
  }
}

function goNextPage(): void {
  if (pagination.value.currentPage < pagination.value.totalPages) {
    currentPage.value = pagination.value.currentPage + 1;
    resetScrollTop();
  }
}

function formatItemTime(timestampMs: number): string {
  return formatRelativeTimeZh(timestampMs);
}
</script>

<template>
  <section
    ref="librarySectionRef"
    class="fixed inset-0 z-30 bg-background pt-[var(--xcad-topbar-offset,60px)] px-6 pb-6 overflow-y-auto xcad-scroller max-[640px]:px-3"
    aria-label="图纸库"
    data-testid="drawing-library-view"
  >
    <div class="mx-auto max-w-[1360px] flex flex-col gap-4">
      <h1 class="sr-only">图纸库</h1>

      <!-- Single-Row Compact Search & View Switcher Toolbar -->
      <div
        class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-surface p-2.5"
        data-testid="library-toolbar"
      >
        <div class="flex flex-wrap items-center gap-2.5 flex-1 min-w-0">
          <!-- Search box (320px desktop, full width mobile) -->
          <div class="relative flex items-center w-80 max-[640px]:w-full">
            <RiSearchLine
              class="w-[15px] h-[15px] text-text-muted absolute left-2.5 pointer-events-none"
              aria-hidden="true"
            />
            <input
              v-model="searchKeyword"
              type="search"
              placeholder="搜索图纸名称或编号…"
              aria-label="搜索图纸名称或编号"
              class="w-full h-8 pl-8 pr-7 bg-surface-container border border-border rounded-md text-control text-foreground placeholder:text-text-muted transition-colors duration-150 ease-out hover:border-outline focus:border-outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-ring"
              data-testid="library-search-input"
            />
            <button
              v-if="isFiltered"
              type="button"
              class="absolute right-1.5 inline-flex items-center justify-center w-6 h-6 border-0 bg-transparent text-text-secondary rounded-sm cursor-pointer hover:bg-surface-hover hover:text-foreground transition-colors duration-150 ease-out"
              aria-label="清空搜索"
              data-testid="library-search-clear"
              @click="clearFilters"
            >
              <RiCloseLine class="w-[14px] h-[14px]" aria-hidden="true" />
            </button>
          </div>
        </div>

        <div class="flex items-center gap-2 shrink-0">
          <!-- Refresh button -->
          <IconButton
            label="刷新图纸列表"
            :disabled="Boolean(loading)"
            :aria-busy="Boolean(loading)"
            class="min-w-8 min-h-8 border border-border bg-surface-dim hover:bg-surface-container"
            data-testid="library-refresh-btn"
            @click="emit('refresh')"
          >
            <RiRefreshLine
              class="w-[15px] h-[15px]"
              :class="loading ? 'animate-spin motion-reduce:animate-none' : ''"
              aria-hidden="true"
            />
          </IconButton>

          <!-- Pure-Neutral Grid | List View Switcher -->
          <div
            class="inline-flex items-center p-0.5 gap-0.5 bg-surface-dim border border-border rounded-md"
            role="tablist"
            aria-label="图纸查看方式"
            @keydown="handleViewSwitchKeyDown"
          >
            <button
              ref="gridTabRef"
              type="button"
              role="tab"
              :aria-selected="viewMode === 'grid'"
              :tabindex="viewMode === 'grid' ? 0 : -1"
              class="inline-flex items-center gap-1.5 min-h-7 px-2.5 rounded-sm border text-control cursor-pointer transition-colors duration-150 ease-out"
              :class="
                viewMode === 'grid'
                  ? 'bg-surface-container border-outline text-foreground font-medium'
                  : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
              "
              data-testid="library-view-grid"
              @click="setViewMode('grid')"
            >
              <RiLayoutGridLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
              <span>宫格</span>
            </button>
            <button
              ref="listTabRef"
              type="button"
              role="tab"
              :aria-selected="viewMode === 'list'"
              :tabindex="viewMode === 'list' ? 0 : -1"
              class="inline-flex items-center gap-1.5 min-h-7 px-2.5 rounded-sm border text-control cursor-pointer transition-colors duration-150 ease-out"
              :class="
                viewMode === 'list'
                  ? 'bg-surface-container border-outline text-foreground font-medium'
                  : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
              "
              data-testid="library-view-list"
              @click="setViewMode('list')"
            >
              <RiListCheck class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
              <span>列表</span>
            </button>
          </div>
        </div>
      </div>

      <!-- Non-blocking Server Load Error Banner -->
      <div
        v-if="loadError"
        class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 bg-surface-elevated border border-status-warning rounded-md"
        role="status"
        data-testid="library-load-error"
      >
        <div class="flex items-center gap-2 min-w-0">
          <RiErrorWarningLine class="w-[15px] h-[15px] text-status-warning shrink-0" aria-hidden="true" />
          <span class="text-control text-foreground">
            云端图纸列表同步失败（{{ loadError }}），{{
              hasCachedServerItems ? '当前展示已缓存及本地会话图纸' : '当前仅展示本地会话图纸'
            }}
          </span>
        </div>
        <Button variant="outline" size="sm" @click="emit('refresh')">重试同步</Button>
      </div>

      <!-- Loading State -->
      <div
        v-if="loading && items.length === 0"
        class="flex flex-col items-center justify-center gap-2 py-16 px-6 border border-border rounded-lg bg-surface text-center"
        aria-busy="true"
        data-testid="library-loading-state"
      >
        <RiRefreshLine
          class="w-5 h-5 text-text-secondary animate-spin motion-reduce:animate-none"
          aria-hidden="true"
        />
        <p class="m-0 text-body text-text-secondary">正在加载图纸库…</p>
      </div>

      <!-- Empty Library State -->
      <div
        v-else-if="items.length === 0"
        class="flex flex-col items-center justify-center gap-3 py-16 px-6 border border-border rounded-lg bg-surface text-center"
        data-testid="library-empty-state"
      >
        <XCadLogo variant="stacked" :size="52" />
        <div class="flex flex-col items-center gap-1 max-w-[440px]">
          <p class="m-0 text-section font-medium text-foreground">图纸库暂无图纸</p>
          <p class="m-0 text-body text-text-secondary">
            添加 DWG、DXF、DWS 或 DWT 工程图纸，即可在此按宫格或列表管理并快速进入审阅台
          </p>
        </div>
        <Button
          v-if="canUploadDrawing"
          variant="primary"
          size="lg"
          data-testid="library-empty-open-btn"
          @click="emit('openUpload')"
        >
          <RiAddLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span>添加图纸</span>
        </Button>
      </div>

      <!-- Search Empty State -->
      <div
        v-else-if="filteredItems.length === 0"
        class="flex flex-col items-center justify-center gap-3 py-14 px-6 border border-border rounded-lg bg-surface text-center"
        role="status"
        aria-live="polite"
        data-testid="library-search-empty"
      >
        <RiSearchLine class="w-6 h-6 text-text-muted" aria-hidden="true" />
        <div class="flex flex-col items-center gap-1">
          <p class="m-0 text-section font-medium text-foreground">未找到匹配的图纸</p>
          <p class="m-0 text-body text-text-secondary">
            请尝试调整搜索关键词，或清空筛选查看全部 {{ items.length }} 份图纸
          </p>
        </div>
        <Button
          variant="outline"
          size="md"
          data-testid="library-clear-filters-btn"
          @click="clearFilters"
        >
          清空筛选
        </Button>
      </div>

      <!-- Grid View (default 12/page) -->
      <div v-else-if="viewMode === 'grid'" data-testid="library-grid-view">
        <div
          class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-4"
          role="list"
          aria-label="图纸宫格列表"
          data-testid="library-drawing-list"
        >
          <article
            v-for="item in pagination.items"
            :key="item.docId"
            role="listitem"
            class="flex flex-col bg-surface border rounded-lg overflow-hidden transition-colors duration-150 ease-out"
            :class="
              item.isActive
                ? 'border-focus-accent-border'
                : 'border-border hover:border-outline'
            "
            :data-testid="`library-row-${item.docId}`"
          >
            <!-- 16:10 Preview Area -->
            <button
              type="button"
              :disabled="openingDocId === item.docId"
              class="relative aspect-[16/10] w-full p-0 border-0 border-b border-border-subtle bg-surface-dim overflow-hidden flex items-center justify-center cursor-pointer text-left disabled:cursor-wait disabled:opacity-80"
              :aria-label="`打开图纸 ${item.title}`"
              @click="emit('openDrawing', item)"
            >
              <img
                v-if="item.thumbnailDataUrl"
                :src="item.thumbnailDataUrl"
                :alt="item.title"
                class="w-full h-full object-contain p-1"
              />
              <div
                v-else
                class="flex flex-col items-center justify-center gap-1.5 px-3 text-center text-text-muted"
              >
                <RiFileTextLine class="w-7 h-7 opacity-75" aria-hidden="true" />
                <span class="text-meta">打开后自动生成预览</span>
              </div>

              <div
                v-if="item.revNo !== null"
                class="absolute top-2 left-2 flex items-center gap-1 bg-surface/90 backdrop-blur-sm rounded-sm"
              >
                <Badge mono>V{{ item.revNo }}</Badge>
              </div>
              <div v-if="item.isActive" class="absolute top-2 right-2">
                <span
                  class="inline-flex items-center px-1.5 py-0.5 rounded-sm border text-meta font-medium bg-focus-accent-surface border-focus-accent-border text-focus-accent"
                >
                  当前审阅
                </span>
              </div>
            </button>

            <!-- Card Metadata & Footer -->
            <div class="flex flex-col gap-2.5 p-3 flex-1 justify-between">
              <div class="flex flex-col gap-1 min-w-0">
                <div class="flex items-center justify-between gap-2 min-w-0">
                  <h2 class="m-0 min-w-0 flex-1 flex items-center">
                    <button
                      type="button"
                      :disabled="openingDocId === item.docId"
                      class="inline-flex items-center min-w-0 max-w-full p-0 border-0 bg-transparent text-left cursor-pointer disabled:cursor-wait rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-ring"
                      :aria-label="`打开图纸 ${item.title}`"
                      @click="emit('openDrawing', item)"
                    >
                      <MiddleEllipsisText
                        :text="item.title"
                        class="text-body font-medium text-foreground"
                        :data-testid="`library-title-${item.docId}`"
                      />
                    </button>
                  </h2>
                  <span
                    v-if="item.fileSizeBytes !== null"
                    class="shrink-0 font-sans text-meta leading-none tabular-nums text-text-secondary whitespace-nowrap"
                    :data-testid="`library-size-${item.docId}`"
                  >
                    {{ formatDrawingFileSize(item.fileSizeBytes) }}
                  </span>
                </div>
                <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-meta font-sans tabular-nums text-text-secondary">
                  <span>{{ formatItemTime(item.updatedAtMs) }}</span>
                  <span v-if="item.layoutCount !== null">· {{ item.layoutCount }} 布局</span>
                  <span v-if="item.annotationCount !== null">· {{ item.annotationCount }} 批注</span>
                </div>
              </div>

              <div class="flex items-center justify-between gap-1.5 pt-2 border-t border-border-subtle">
                <div class="flex items-center gap-1 min-w-0">
                  <Button
                    variant="outline"
                    active-tone="neutral"
                    size="sm"
                    :class="
                      item.isActive
                        ? 'border-outline bg-surface-container text-foreground font-medium'
                        : ''
                    "
                    :disabled="openingDocId === item.docId"
                    :data-testid="`library-open-${item.docId}`"
                    @click="emit('openDrawing', item)"
                  >
                    {{
                      openingDocId === item.docId
                        ? '打开中…'
                        : item.isActive
                          ? '继续审阅'
                          : '打开审阅'
                    }}
                  </Button>
                  <Button
                    v-if="canUploadDrawing && item.missingImages.length > 0"
                    variant="outline"
                    size="sm"
                    class="border-status-warning text-status-warning"
                    :aria-label="`为 ${item.title} 补传 ${item.missingImages.length} 张缺失配图`"
                    :data-testid="`library-missing-images-${item.docId}`"
                    @click="emit('uploadCompanion', item.docId)"
                  >
                    <RiImageAddLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                    <span>{{ item.missingImages.length }}</span>
                  </Button>
                </div>

                <div v-if="item.isInSession || canUploadDrawing || canDeleteDrawing" class="flex items-center shrink-0">
                  <Popover
                    :open="openMoreDocId === item.docId"
                    side="bottom"
                    align="end"
                    portal-to="body"
                    content-class="z-[45] min-w-[148px] p-1"
                    @update:open="handleMoreOpenChange(item.docId, $event)"
                  >
                    <template #trigger>
                      <Button
                        variant="subtle"
                        size="icon"
                        :aria-label="`更多操作 ${item.title}`"
                        :aria-expanded="openMoreDocId === item.docId"
                        aria-haspopup="menu"
                        :data-in-session="item.isInSession ? 'true' : 'false'"
                        class="min-w-7 min-h-7"
                        :data-testid="`library-more-${item.docId}`"
                      >
                        <RiMoreLine class="w-[15px] h-[15px]" aria-hidden="true" />
                      </Button>
                    </template>
                    <div role="menu" :aria-label="`${item.title} 更多操作`" class="flex flex-col">
                      <button
                        v-if="item.isInSession"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-foreground hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-clear-cache-${item.docId}`"
                        @click="requestClearCache(item)"
                      >
                        <RiEraserLine
                          class="w-[14px] h-[14px] text-text-secondary shrink-0"
                          aria-hidden="true"
                        />
                        <span>清空审阅缓存</span>
                      </button>
                      <button
                        v-if="canUploadDrawing"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-foreground hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-update-version-${item.docId}`"
                        @click="requestUpdateVersion(item)"
                      >
                        <RiUploadCloud2Line
                          class="w-[14px] h-[14px] text-text-secondary shrink-0"
                          aria-hidden="true"
                        />
                        <span>更新版本</span>
                      </button>
                      <div
                        v-if="canDeleteDrawing && (item.isInSession || canUploadDrawing)"
                        class="my-1 h-px bg-border-subtle"
                        role="separator"
                      ></div>
                      <button
                        v-if="canDeleteDrawing"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-status-danger hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-delete-drawing-${item.docId}`"
                        @click="requestDeleteDrawing(item)"
                      >
                        <RiDeleteBinLine
                          class="w-[14px] h-[14px] text-status-danger shrink-0"
                          aria-hidden="true"
                        />
                        <span>删除图纸</span>
                      </button>
                    </div>
                  </Popover>
                </div>
              </div>
            </div>
          </article>
        </div>
      </div>

      <!-- List View (default 20/page, 7 honest columns) -->
      <div
        v-else
        class="border border-border rounded-lg bg-surface overflow-x-auto xcad-scroller"
        data-testid="library-list-view"
      >
        <table class="w-full min-w-[760px] border-collapse text-left">
          <thead>
            <tr class="bg-surface-dim border-b border-border text-meta text-text-secondary">
              <th class="py-2.5 px-4 font-medium">图纸名称</th>
              <th class="py-2.5 px-3 font-medium w-[96px]">图纸大小</th>
              <th class="py-2.5 px-3 font-medium w-[76px]">版本</th>
              <th class="py-2.5 px-3 font-medium w-[80px]">布局数</th>
              <th class="py-2.5 px-3 font-medium w-[80px]">批注数</th>
              <th class="py-2.5 px-3 font-medium w-[124px]">更新时间</th>
              <th class="py-2.5 px-4 font-medium text-right w-[200px]">操作</th>
            </tr>
          </thead>
          <tbody
            class="divide-y divide-border-subtle"
            data-testid="library-drawing-list"
          >
            <tr
              v-for="item in pagination.items"
              :key="item.docId"
              class="transition-colors duration-150 ease-out"
              :class="
                item.isActive
                  ? 'bg-surface-container hover:bg-surface-container'
                  : 'hover:bg-surface-hover'
              "
              :data-testid="`library-row-${item.docId}`"
            >
              <td class="py-2.5 px-4 max-w-[380px]">
                <button
                  type="button"
                  :disabled="openingDocId === item.docId"
                  class="flex items-center gap-2.5 min-w-0 w-full p-0 border-0 bg-transparent text-left cursor-pointer disabled:cursor-wait rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-ring"
                  :aria-label="`打开图纸 ${item.title}`"
                  :data-testid="`library-list-open-${item.docId}`"
                  @click="emit('openDrawing', item)"
                >
                  <img
                    v-if="item.thumbnailDataUrl"
                    :src="item.thumbnailDataUrl"
                    alt=""
                    class="w-10 h-[30px] rounded-sm border border-border object-contain shrink-0 bg-surface-dim"
                  />
                  <div
                    v-else
                    class="w-10 h-[30px] rounded-sm border border-border-subtle bg-surface-dim flex items-center justify-center shrink-0 text-text-muted"
                  >
                    <RiFileTextLine class="w-4 h-4" aria-hidden="true" />
                  </div>
                  <div class="flex items-center gap-2 min-w-0 flex-1">
                    <MiddleEllipsisText
                      :text="item.title"
                      class="text-body font-medium text-foreground"
                      :data-testid="`library-title-${item.docId}`"
                    />
                    <span
                      v-if="item.isActive"
                      class="inline-flex items-center px-1.5 py-0.5 rounded-sm border text-meta font-medium bg-focus-accent-surface border-focus-accent-border text-focus-accent shrink-0"
                    >
                      当前审阅
                    </span>
                  </div>
                </button>
              </td>
              <td
                class="py-2.5 px-3 font-sans tabular-nums text-control text-text-secondary whitespace-nowrap"
                :data-testid="`library-size-${item.docId}`"
              >
                <span v-if="item.fileSizeBytes !== null">
                  {{ formatDrawingFileSize(item.fileSizeBytes) }}
                </span>
                <span v-else class="text-text-muted">—</span>
              </td>
              <td class="py-2.5 px-3 font-sans tabular-nums text-control">
                <Badge v-if="item.revNo !== null" mono>V{{ item.revNo }}</Badge>
                <span v-else class="text-text-muted">—</span>
              </td>
              <td class="py-2.5 px-3 font-sans tabular-nums text-control">
                <span v-if="item.layoutCount !== null" class="text-foreground">
                  {{ item.layoutCount }}
                </span>
                <span v-else class="text-text-muted">—</span>
              </td>
              <td class="py-2.5 px-3 font-sans tabular-nums text-control">
                <span v-if="item.annotationCount !== null" class="text-foreground">
                  {{ item.annotationCount }}
                </span>
                <span v-else class="text-text-muted">—</span>
              </td>
              <td class="py-2.5 px-3 font-sans tabular-nums text-meta text-text-secondary whitespace-nowrap">
                {{ formatItemTime(item.updatedAtMs) }}
              </td>
              <td class="py-2.5 px-4">
                <div class="flex items-center justify-end gap-1.5">
                  <Button
                    v-if="canUploadDrawing && item.missingImages.length > 0"
                    variant="outline"
                    size="sm"
                    class="border-status-warning text-status-warning"
                    :aria-label="`为 ${item.title} 补传 ${item.missingImages.length} 张缺失配图`"
                    :data-testid="`library-missing-images-${item.docId}`"
                    @click="emit('uploadCompanion', item.docId)"
                  >
                    <RiImageAddLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                    <span>补传 ({{ item.missingImages.length }})</span>
                  </Button>
                  <Button
                    variant="outline"
                    active-tone="neutral"
                    size="sm"
                    :class="
                      item.isActive
                        ? 'border-outline bg-surface-container text-foreground font-medium'
                        : ''
                    "
                    :disabled="openingDocId === item.docId"
                    :data-testid="`library-open-${item.docId}`"
                    @click="emit('openDrawing', item)"
                  >
                    {{
                      openingDocId === item.docId
                        ? '打开中…'
                        : item.isActive
                          ? '继续审阅'
                          : '打开审阅'
                    }}
                  </Button>
                  <Popover
                    v-if="item.isInSession || canUploadDrawing || canDeleteDrawing"
                    :open="openMoreDocId === item.docId"
                    side="bottom"
                    align="end"
                    portal-to="body"
                    content-class="z-[45] min-w-[148px] p-1"
                    @update:open="handleMoreOpenChange(item.docId, $event)"
                  >
                    <template #trigger>
                      <Button
                        variant="subtle"
                        size="icon"
                        :aria-label="`更多操作 ${item.title}`"
                        :aria-expanded="openMoreDocId === item.docId"
                        aria-haspopup="menu"
                        :data-in-session="item.isInSession ? 'true' : 'false'"
                        class="min-w-7 min-h-7"
                        :data-testid="`library-more-${item.docId}`"
                      >
                        <RiMoreLine class="w-[15px] h-[15px]" aria-hidden="true" />
                      </Button>
                    </template>
                    <div role="menu" :aria-label="`${item.title} 更多操作`" class="flex flex-col">
                      <button
                        v-if="item.isInSession"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-foreground hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-clear-cache-${item.docId}`"
                        @click="requestClearCache(item)"
                      >
                        <RiEraserLine
                          class="w-[14px] h-[14px] text-text-secondary shrink-0"
                          aria-hidden="true"
                        />
                        <span>清空审阅缓存</span>
                      </button>
                      <button
                        v-if="canUploadDrawing"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-foreground hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-update-version-${item.docId}`"
                        @click="requestUpdateVersion(item)"
                      >
                        <RiUploadCloud2Line
                          class="w-[14px] h-[14px] text-text-secondary shrink-0"
                          aria-hidden="true"
                        />
                        <span>更新版本</span>
                      </button>
                      <div
                        v-if="canDeleteDrawing && (item.isInSession || canUploadDrawing)"
                        class="my-1 h-px bg-border-subtle"
                        role="separator"
                      ></div>
                      <button
                        v-if="canDeleteDrawing"
                        type="button"
                        role="menuitem"
                        class="flex items-center gap-2 w-full px-2.5 py-1.5 rounded-sm border-0 bg-transparent text-left text-control text-status-danger hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
                        :data-testid="`library-delete-drawing-${item.docId}`"
                        @click="requestDeleteDrawing(item)"
                      >
                        <RiDeleteBinLine
                          class="w-[14px] h-[14px] text-status-danger shrink-0"
                          aria-hidden="true"
                        />
                        <span>删除图纸</span>
                      </button>
                    </div>
                  </Popover>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- Stitch Pagination Bar (Custom Upward Listbox + Windowed Page Nav) -->
      <section
        v-if="filteredItems.length > 0"
        aria-label="图纸分页"
        class="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-border-subtle text-control text-text-secondary"
        data-testid="library-pagination"
      >
        <div class="flex flex-wrap items-center gap-3">
          <span
            class="text-meta text-text-secondary tabular-nums whitespace-nowrap"
            aria-live="polite"
            data-testid="library-total-count"
          >
            <template v-if="isFiltered">
              匹配 {{ filteredItems.length }} / 共 {{ items.length }} 份图纸
            </template>
            <template v-else>共 {{ items.length }} 份图纸</template>
          </span>
          <div class="h-3.5 w-px bg-border" aria-hidden="true"></div>
          <div class="flex items-center gap-2">
            <span class="text-meta text-text-secondary whitespace-nowrap">每页展示</span>
            <Popover
              v-model:open="pageSizeOpen"
              side="top"
              align="start"
              :side-offset="6"
              portal-to="body"
              :prevent-open-auto-focus="true"
              content-class="z-[45] min-w-[128px] w-32 p-1 rounded-md border border-border bg-surface-elevated shadow-window"
              @escape-close="handlePageSizeEscapeClose"
            >
              <template #trigger>
                <button
                  ref="pageSizeTriggerRef"
                  type="button"
                  aria-haspopup="listbox"
                  :aria-expanded="pageSizeOpen ? 'true' : 'false'"
                  aria-controls="library-page-size-listbox"
                  aria-label="每页展示记录数"
                  class="inline-flex h-8 items-center justify-between gap-2 rounded-md border px-2.5 text-control tabular-nums cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-ring"
                  :class="
                    pageSizeOpen
                      ? 'border-outline bg-surface-container text-foreground font-medium'
                      : 'border-border bg-surface text-foreground hover:border-outline hover:bg-surface-container'
                  "
                  data-testid="library-page-size-trigger"
                  @keydown="handlePageSizeTriggerKeyDown"
                >
                  <span>{{ pageSize }} 条/页</span>
                  <RiArrowUpSLine
                    v-if="pageSizeOpen"
                    class="w-4 h-4 text-foreground shrink-0"
                    aria-hidden="true"
                  />
                  <RiArrowDownSLine
                    v-else
                    class="w-4 h-4 text-text-secondary shrink-0"
                    aria-hidden="true"
                  />
                </button>
              </template>

              <ul
                id="library-page-size-listbox"
                ref="pageSizeListboxRef"
                role="listbox"
                aria-label="每页展示条数"
                class="m-0 p-0 list-none flex flex-col gap-0.5"
                @keydown="handlePageSizeListboxKeyDown"
              >
                <li
                  v-for="(opt, idx) in LIBRARY_PAGE_SIZE_OPTIONS"
                  :key="opt"
                  role="option"
                  :aria-selected="pageSize === opt ? 'true' : 'false'"
                  :tabindex="activePageSizeOptionIdx === idx ? 0 : -1"
                  class="flex cursor-pointer items-center justify-between rounded-sm px-2.5 py-1.5 text-control tabular-nums transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-focus-ring"
                  :class="
                    pageSize === opt
                      ? 'bg-surface-container text-foreground font-medium'
                      : 'text-foreground hover:bg-surface-hover'
                  "
                  :data-testid="`library-page-size-option-${opt}`"
                  @click="selectPageSize(opt)"
                >
                  <span>{{ opt }} 条/页</span>
                  <RiCheckLine
                    v-if="pageSize === opt"
                    class="w-3.5 h-3.5 text-foreground shrink-0"
                    aria-hidden="true"
                  />
                </li>
              </ul>
            </Popover>
          </div>
        </div>

        <nav aria-label="图纸分页导航" class="flex items-center gap-1.5">
          <span class="sr-only" data-testid="library-page-indicator">
            {{ pagination.currentPage }} / {{ pagination.totalPages }}
          </span>
          <Button
            variant="outline"
            active-tone="neutral"
            size="sm"
            class="h-8 min-h-8 px-2.5 gap-1"
            :disabled="pagination.currentPage <= 1"
            aria-label="上一页"
            data-testid="library-page-prev"
            @click="goPrevPage"
          >
            <RiArrowLeftSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
            <span>上一页</span>
          </Button>

          <template v-for="token in paginationTokens" :key="String(token)">
            <span
              v-if="typeof token !== 'number'"
              class="inline-flex h-8 w-6 items-center justify-center text-meta text-text-muted select-none"
              aria-hidden="true"
            >
              …
            </span>
            <button
              v-else
              type="button"
              :aria-current="token === pagination.currentPage ? 'page' : undefined"
              :aria-label="`第 ${token} 页`"
              class="inline-flex h-8 min-w-8 px-2 items-center justify-center rounded-md border text-control tabular-nums cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-ring"
              :class="
                token === pagination.currentPage
                  ? 'bg-surface-container border-outline text-foreground font-medium'
                  : 'bg-transparent border-transparent text-text-secondary hover:bg-surface-container hover:text-foreground'
              "
              :data-testid="`library-page-btn-${token}`"
              @click="goToPage(token)"
            >
              {{ token }}
            </button>
          </template>

          <Button
            variant="outline"
            active-tone="neutral"
            size="sm"
            class="h-8 min-h-8 px-2.5 gap-1"
            :disabled="pagination.currentPage >= pagination.totalPages"
            aria-label="下一页"
            data-testid="library-page-next"
            @click="goNextPage"
          >
            <span>下一页</span>
            <RiArrowRightSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          </Button>
        </nav>
      </section>
    </div>

    <!-- Unsaved Local State Protection Dialog for 清空审阅缓存 -->
    <Dialog
      :open="pendingClearCacheItem !== null"
      title="清空本地审阅缓存"
      title-id="library-clear-cache-confirm-title"
      close-label="关闭清空审阅缓存确认框"
      close-test-id="library-clear-cache-close-btn"
      data-testid="library-clear-cache-confirm-dialog"
      @close="cancelClearCacheConfirm"
    >
      <div class="flex flex-col gap-3 px-4 py-3.5 text-body text-foreground">
        <p class="m-0 leading-relaxed">
          图纸「<span class="font-medium">{{ pendingClearCacheItem?.title }}</span>」包含未保存的本地测量记录、未发送的批注回复草稿或仅存于本地会话的数据。
        </p>
        <p class="m-0 text-control text-text-secondary">
          清空审阅缓存仅释放本地临时状态，不会删除已同步至云端的图纸记录。确认继续？
        </p>
      </div>
      <div class="flex items-center justify-end gap-2 px-4 py-3 border-t border-border">
        <Button
          variant="outline"
          size="md"
          data-testid="library-clear-cache-cancel-btn"
          @click="cancelClearCacheConfirm"
        >
          取消
        </Button>
        <Button
          variant="danger"
          size="md"
          data-testid="library-clear-cache-confirm-btn"
          @click="confirmClearCache"
        >
          确认清空
        </Button>
      </div>
    </Dialog>

    <!-- Permanent Delete Drawing Confirmation Dialog -->
    <Dialog
      :open="pendingDeleteItem !== null"
      title="删除图纸"
      title-id="library-delete-drawing-confirm-title"
      close-label="关闭删除图纸确认框"
      close-test-id="library-delete-drawing-close-btn"
      :close-disabled="isDeletingDrawing"
      data-testid="library-delete-drawing-confirm-dialog"
      @close="cancelDeleteDrawingConfirm"
    >
      <div class="flex flex-col gap-3 px-4 py-3.5 text-body text-foreground">
        <p class="m-0 leading-relaxed">
          确定永久删除图纸「<span class="font-medium">{{ pendingDeleteItem?.title }}</span>」及其全部历史版本与云端批注记录吗？
        </p>
        <p class="m-0 text-control text-text-secondary">
          此操作不可恢复，删除后该图纸将从云端图纸库永久移除。
        </p>
        <p
          v-if="pendingDeleteItem?.isActive"
          class="m-0 flex items-center gap-1.5 text-control text-status-warning"
          data-testid="library-delete-drawing-active-warning"
        >
          <RiErrorWarningLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span>该图纸正在当前审阅会话中打开，删除后将同步退出该图纸的审阅状态。</span>
        </p>
        <div
          v-if="deleteDrawingError"
          class="rounded-md border border-status-danger bg-surface-dim px-3 py-2 text-control text-status-danger"
          role="alert"
          data-testid="library-delete-drawing-error"
        >
          删除失败：{{ deleteDrawingError }}
        </div>
      </div>
      <div class="flex items-center justify-end gap-2 px-4 py-3 border-t border-border">
        <Button
          variant="outline"
          size="md"
          :disabled="isDeletingDrawing"
          data-testid="library-delete-drawing-cancel-btn"
          @click="cancelDeleteDrawingConfirm"
        >
          取消
        </Button>
        <Button
          variant="danger"
          size="md"
          :disabled="isDeletingDrawing"
          :aria-busy="isDeletingDrawing"
          data-testid="library-delete-drawing-confirm-btn"
          @click="confirmDeleteDrawing"
        >
          {{ isDeletingDrawing ? '删除中…' : '确认删除' }}
        </Button>
      </div>
    </Dialog>
  </section>
</template>
