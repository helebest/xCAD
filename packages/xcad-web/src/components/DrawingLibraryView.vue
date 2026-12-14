<script setup lang="ts">
import {
  RiArrowLeftSLine,
  RiArrowRightSLine,
  RiCloseLine,
  RiDeleteBinLine,
  RiErrorWarningLine,
  RiFileTextLine,
  RiFolderOpenLine,
  RiImageAddLine,
  RiLayoutGridLine,
  RiListCheck,
  RiMoreLine,
  RiRefreshLine,
  RiSearchLine,
} from '@remixicon/vue';
import { computed, ref, watch } from 'vue';
import {
  DEFAULT_GRID_PAGE_SIZE,
  DEFAULT_LIST_PAGE_SIZE,
  LIBRARY_PAGE_SIZE_OPTIONS,
  LIBRARY_STORAGE_PAGE_SIZE_KEY,
  filterLibraryDrawings,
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
import XCadLogo from './XCadLogo.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';

const props = withDefaults(
  defineProps<{
    items: readonly LibraryDrawingItem[];
    loading?: boolean;
    loadError?: string | null;
    hasCachedServerItems?: boolean;
    openingDocId?: string | null;
  }>(),
  {
    loading: false,
    loadError: null,
    hasCachedServerItems: false,
    openingDocId: null,
  },
);

const emit = defineEmits<{
  openDrawing: [item: LibraryDrawingItem];
  closeDrawing: [docId: string];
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
const searchKeyword = ref<string>('');
const viewMode = ref<LibraryViewMode>(readSavedLibraryViewMode());
const hasManualPageSize = ref<boolean>(hasStoredPageSize());
const pageSize = ref<LibraryPageSize>(readSavedLibraryPageSize(viewMode.value));
const currentPage = ref<number>(1);

const filteredItems = computed(() => filterLibraryDrawings(props.items, searchKeyword.value));

const pagination = computed(() =>
  paginateLibraryDrawings(filteredItems.value, currentPage.value, pageSize.value),
);

const isFiltered = computed(() => searchKeyword.value.trim().length > 0);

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
  viewMode.value = next;
  saveLibraryViewMode(next);
  if (!hasManualPageSize.value) {
    pageSize.value = next === 'list' ? DEFAULT_LIST_PAGE_SIZE : DEFAULT_GRID_PAGE_SIZE;
  }
  currentPage.value = 1;
  resetScrollTop();
}

function handlePageSizeChange(event: Event): void {
  const raw = Number((event.target as HTMLSelectElement).value);
  if ((LIBRARY_PAGE_SIZE_OPTIONS as readonly number[]).includes(raw)) {
    const next = raw as LibraryPageSize;
    hasManualPageSize.value = true;
    pageSize.value = next;
    saveLibraryPageSize(next);
    currentPage.value = 1;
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
      <!-- Page header & controls -->
      <div class="flex flex-col gap-3 pb-3 border-b border-border">
        <div class="flex flex-wrap items-center justify-between gap-3">
          <div class="flex items-center gap-2.5 min-w-0">
            <h1 class="m-0 text-title font-medium text-foreground">图纸库</h1>
            <Badge mono data-testid="library-total-count">
              <template v-if="isFiltered">
                匹配 {{ filteredItems.length }} / 共 {{ items.length }} 份图纸
              </template>
              <template v-else> 共 {{ items.length }} 份图纸 </template>
            </Badge>
          </div>

          <div class="flex flex-wrap items-center gap-2">
            <!-- Search box -->
            <div class="relative flex items-center w-[240px] max-[640px]:w-full">
              <RiSearchLine
                class="w-[15px] h-[15px] text-text-muted absolute left-2.5 pointer-events-none"
                aria-hidden="true"
              />
              <input
                v-model="searchKeyword"
                type="search"
                placeholder="搜索图纸名称或编号…"
                aria-label="搜索图纸名称或编号"
                class="w-full h-8 pl-8 pr-7 bg-surface border border-border rounded-md text-control text-foreground placeholder:text-text-muted transition-colors duration-150 ease-out focus:border-outline focus:outline-none"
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

            <!-- Refresh button -->
            <IconButton
              label="刷新图纸列表"
              :disabled="Boolean(loading)"
              class="min-w-8 min-h-8 border border-border bg-surface hover:bg-surface-hover"
              data-testid="library-refresh-btn"
              @click="emit('refresh')"
            >
              <RiRefreshLine class="w-[15px] h-[15px]" aria-hidden="true" />
            </IconButton>

            <!-- Grid | List View Switcher -->
            <div
              class="inline-flex items-center p-0.5 bg-surface-container border border-border rounded-md"
              role="group"
              aria-label="图纸展示视图切换"
            >
              <button
                type="button"
                class="inline-flex items-center gap-1 min-h-7 px-2.5 rounded-sm border text-control font-medium cursor-pointer transition-colors duration-150 ease-out"
                :class="
                  viewMode === 'grid'
                    ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
                    : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
                "
                :aria-pressed="viewMode === 'grid'"
                data-testid="library-view-grid"
                @click="setViewMode('grid')"
              >
                <RiLayoutGridLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                <span>宫格</span>
              </button>
              <button
                type="button"
                class="inline-flex items-center gap-1 min-h-7 px-2.5 rounded-sm border text-control font-medium cursor-pointer transition-colors duration-150 ease-out"
                :class="
                  viewMode === 'list'
                    ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
                    : 'bg-transparent border-transparent text-text-secondary hover:text-foreground'
                "
                :aria-pressed="viewMode === 'list'"
                data-testid="library-view-list"
                @click="setViewMode('list')"
              >
                <RiListCheck class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                <span>列表</span>
              </button>
            </div>
          </div>
        </div>

        <!-- Status Filter Strip (only 全部 active; backend workflow filters honestly disabled) -->
        <div class="flex flex-wrap items-center gap-1.5" role="group" aria-label="图纸状态筛选">
          <button
            type="button"
            class="inline-flex items-center min-h-7 px-2.5 rounded-sm border text-control font-medium cursor-pointer transition-colors duration-150 ease-out bg-focus-accent-surface border-focus-accent-border text-focus-accent"
            aria-pressed="true"
            data-testid="library-filter-all"
          >
            全部
          </button>
          <button
            type="button"
            disabled
            title="待实现：需后端审阅状态字段支持"
            class="inline-flex items-center min-h-7 px-2.5 rounded-sm border border-border-subtle bg-surface-dim text-control text-text-muted opacity-60 cursor-not-allowed"
            data-testid="library-filter-annotating"
          >
            批注中
          </button>
          <button
            type="button"
            disabled
            title="待实现：需后端审阅状态字段支持"
            class="inline-flex items-center min-h-7 px-2.5 rounded-sm border border-border-subtle bg-surface-dim text-control text-text-muted opacity-60 cursor-not-allowed"
            data-testid="library-filter-pending"
          >
            待审核
          </button>
          <button
            type="button"
            disabled
            title="待实现：需后端审阅状态字段支持"
            class="inline-flex items-center min-h-7 px-2.5 rounded-sm border border-border-subtle bg-surface-dim text-control text-text-muted opacity-60 cursor-not-allowed"
            data-testid="library-filter-approved"
          >
            已通过
          </button>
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
        data-testid="library-loading-state"
      >
        <RiRefreshLine class="w-5 h-5 text-text-secondary" aria-hidden="true" />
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
            上传 DWG、DXF、DWS 或 DWT 工程图纸，即可在此按宫格或列表管理并快速进入审阅台
          </p>
        </div>
        <Button
          variant="primary"
          size="lg"
          data-testid="library-empty-open-btn"
          @click="emit('openUpload')"
        >
          <RiFolderOpenLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
          <span>上传图纸</span>
        </Button>
      </div>

      <!-- Search Empty State -->
      <div
        v-else-if="filteredItems.length === 0"
        class="flex flex-col items-center justify-center gap-3 py-14 px-6 border border-border rounded-lg bg-surface text-center"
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
                class="w-full h-full object-cover"
              />
              <div
                v-else
                class="flex flex-col items-center justify-center gap-1.5 px-3 text-center text-text-muted"
              >
                <RiFileTextLine class="w-7 h-7 opacity-75" aria-hidden="true" />
                <span class="text-meta">打开后自动生成预览</span>
              </div>

              <div class="absolute top-2 left-2 flex items-center gap-1 bg-surface/90 backdrop-blur-sm rounded-sm">
                <Badge v-if="item.revNo !== null" mono>V{{ item.revNo }}</Badge>
                <Badge v-else>云端</Badge>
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
                <h2
                  class="m-0 text-body font-medium text-foreground truncate"
                  :title="item.title"
                >
                  {{ item.title }}
                </h2>
                <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-meta font-mono tabular-nums text-text-secondary">
                  <span>{{ formatItemTime(item.updatedAtMs) }}</span>
                  <span v-if="item.layoutCount !== null">· {{ item.layoutCount }} 布局</span>
                  <span v-if="item.annotationCount !== null">· {{ item.annotationCount }} 批注</span>
                </div>
              </div>

              <div class="flex items-center justify-between gap-1.5 pt-2 border-t border-border-subtle">
                <div class="flex items-center gap-1 min-w-0">
                  <Button
                    variant="outline"
                    size="sm"
                    :disabled="openingDocId === item.docId"
                    :data-testid="`library-open-${item.docId}`"
                    @click="emit('openDrawing', item)"
                  >
                    {{ openingDocId === item.docId ? '打开中…' : '打开审阅' }}
                  </Button>
                  <Button
                    v-if="item.missingImages.length > 0"
                    variant="outline"
                    size="sm"
                    class="border-status-warning text-status-warning"
                    :aria-label="`为 ${item.title} 补传 ${item.missingImages.length} 张缺失配图`"
                    :title="`补传 ${item.missingImages.length} 张缺失配图`"
                    :data-testid="`library-missing-images-${item.docId}`"
                    @click="emit('uploadCompanion', item.docId)"
                  >
                    <RiImageAddLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                    <span>{{ item.missingImages.length }}</span>
                  </Button>
                </div>

                <div class="flex items-center gap-0.5 shrink-0">
                  <IconButton
                    v-if="item.isInSession"
                    :label="`移出会话 ${item.title}`"
                    :data-testid="`library-close-${item.docId}`"
                    @click="emit('closeDrawing', item.docId)"
                  >
                    <RiCloseLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </IconButton>
                  <button
                    type="button"
                    disabled
                    title="待实现：需后端删除图纸接口支持"
                    aria-label="删除图纸（待实现）"
                    class="inline-flex items-center justify-center min-w-7 min-h-7 rounded-sm border-0 bg-transparent text-text-muted opacity-50 cursor-not-allowed"
                    :data-testid="`library-delete-disabled-${item.docId}`"
                  >
                    <RiDeleteBinLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    disabled
                    title="待实现：更多图纸管理操作"
                    aria-label="更多操作（待实现）"
                    class="inline-flex items-center justify-center min-w-7 min-h-7 rounded-sm border-0 bg-transparent text-text-muted opacity-50 cursor-not-allowed"
                    :data-testid="`library-more-disabled-${item.docId}`"
                  >
                    <RiMoreLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </button>
                </div>
              </div>
            </div>
          </article>
        </div>
      </div>

      <!-- List View (default 20/page) -->
      <div
        v-else
        class="border border-border rounded-lg bg-surface overflow-x-auto xcad-scroller"
        data-testid="library-list-view"
      >
        <table class="w-full min-w-[760px] border-collapse text-left">
          <thead>
            <tr class="bg-surface-dim border-b border-border text-meta text-text-secondary">
              <th class="py-2.5 px-4 font-medium">图纸名称</th>
              <th class="py-2.5 px-3 font-medium w-[76px]">版本</th>
              <th class="py-2.5 px-3 font-medium w-[84px]">状态</th>
              <th class="py-2.5 px-3 font-medium w-[88px]">审核人</th>
              <th class="py-2.5 px-3 font-medium w-[76px]">批注数</th>
              <th class="py-2.5 px-3 font-medium w-[124px]">更新时间</th>
              <th class="py-2.5 px-4 font-medium text-right w-[220px]">操作</th>
            </tr>
          </thead>
          <tbody
            class="divide-y divide-border-subtle"
            data-testid="library-drawing-list"
          >
            <tr
              v-for="item in pagination.items"
              :key="item.docId"
              class="hover:bg-surface-hover transition-colors duration-150 ease-out"
              :data-testid="`library-row-${item.docId}`"
            >
              <td class="py-2.5 px-4 max-w-[340px]">
                <div class="flex items-center gap-2.5 min-w-0">
                  <img
                    v-if="item.thumbnailDataUrl"
                    :src="item.thumbnailDataUrl"
                    alt=""
                    class="w-10 h-[30px] rounded-sm border border-border object-cover shrink-0 bg-background"
                  />
                  <div
                    v-else
                    class="w-10 h-[30px] rounded-sm border border-border-subtle bg-surface-dim flex items-center justify-center shrink-0 text-text-muted"
                  >
                    <RiFileTextLine class="w-4 h-4" aria-hidden="true" />
                  </div>
                  <div class="flex items-center gap-2 min-w-0">
                    <span class="text-body font-medium text-foreground truncate" :title="item.title">
                      {{ item.title }}
                    </span>
                    <span
                      v-if="item.isActive"
                      class="inline-flex items-center px-1.5 py-0.5 rounded-sm border text-meta font-medium bg-focus-accent-surface border-focus-accent-border text-focus-accent shrink-0"
                    >
                      当前审阅
                    </span>
                    <span
                      v-if="item.layoutCount !== null"
                      class="text-meta font-mono tabular-nums text-text-muted shrink-0"
                    >
                      {{ item.layoutCount }} 布局
                    </span>
                  </div>
                </div>
              </td>
              <td class="py-2.5 px-3 font-mono tabular-nums text-control">
                <Badge v-if="item.revNo !== null" mono>V{{ item.revNo }}</Badge>
                <span v-else class="text-text-muted" title="待实现">--</span>
              </td>
              <td class="py-2.5 px-3 text-control">
                <span class="text-text-muted" title="待实现">--</span>
              </td>
              <td class="py-2.5 px-3 text-control">
                <span class="text-text-muted" title="待实现">--</span>
              </td>
              <td class="py-2.5 px-3 font-mono tabular-nums text-control">
                <span v-if="item.annotationCount !== null" class="text-foreground">
                  {{ item.annotationCount }}
                </span>
                <span v-else class="text-text-muted" title="待实现">--</span>
              </td>
              <td class="py-2.5 px-3 font-mono tabular-nums text-meta text-text-secondary">
                {{ formatItemTime(item.updatedAtMs) }}
              </td>
              <td class="py-2.5 px-4">
                <div class="flex items-center justify-end gap-1">
                  <Button
                    v-if="item.missingImages.length > 0"
                    variant="outline"
                    size="sm"
                    class="border-status-warning text-status-warning"
                    :aria-label="`为 ${item.title} 补传 ${item.missingImages.length} 张缺失配图`"
                    :title="`补传 ${item.missingImages.length} 张缺失配图`"
                    :data-testid="`library-missing-images-${item.docId}`"
                    @click="emit('uploadCompanion', item.docId)"
                  >
                    <RiImageAddLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                    <span>补传 ({{ item.missingImages.length }})</span>
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    :disabled="openingDocId === item.docId"
                    :data-testid="`library-open-${item.docId}`"
                    @click="emit('openDrawing', item)"
                  >
                    {{ openingDocId === item.docId ? '打开中…' : '打开审阅' }}
                  </Button>
                  <IconButton
                    v-if="item.isInSession"
                    :label="`移出会话 ${item.title}`"
                    :data-testid="`library-close-${item.docId}`"
                    @click="emit('closeDrawing', item.docId)"
                  >
                    <RiCloseLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </IconButton>
                  <button
                    type="button"
                    disabled
                    title="待实现：需后端删除图纸接口支持"
                    aria-label="删除图纸（待实现）"
                    class="inline-flex items-center justify-center min-w-7 min-h-7 rounded-sm border-0 bg-transparent text-text-muted opacity-50 cursor-not-allowed"
                    :data-testid="`library-delete-disabled-${item.docId}`"
                  >
                    <RiDeleteBinLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    disabled
                    title="待实现：更多图纸管理操作"
                    aria-label="更多操作（待实现）"
                    class="inline-flex items-center justify-center min-w-7 min-h-7 rounded-sm border-0 bg-transparent text-text-muted opacity-50 cursor-not-allowed"
                    :data-testid="`library-more-disabled-${item.docId}`"
                  >
                    <RiMoreLine class="w-[15px] h-[15px]" aria-hidden="true" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- Pagination Footer -->
      <div
        v-if="filteredItems.length > 0"
        class="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-border-subtle text-control text-text-secondary"
        data-testid="library-pagination"
      >
        <span class="font-mono tabular-nums text-meta">
          显示第 {{ pagination.startIndex + 1 }}–{{ pagination.endIndex }} 份，共 {{ pagination.totalItems }} 份
        </span>

        <div class="flex flex-wrap items-center gap-3">
          <label class="inline-flex items-center gap-1.5 text-meta">
            <span>每页</span>
            <select
              :value="pageSize"
              aria-label="每页显示数量"
              class="h-7 px-2 bg-surface border border-border rounded-sm text-control font-mono tabular-nums text-foreground cursor-pointer"
              data-testid="library-page-size-select"
              @change="handlePageSizeChange"
            >
              <option v-for="opt in LIBRARY_PAGE_SIZE_OPTIONS" :key="opt" :value="opt">
                {{ opt }} 条
              </option>
            </select>
          </label>

          <div class="inline-flex items-center gap-1">
            <Button
              variant="outline"
              size="sm"
              :disabled="pagination.currentPage <= 1"
              aria-label="上一页"
              data-testid="library-page-prev"
              @click="goPrevPage"
            >
              <RiArrowLeftSLine class="w-[15px] h-[15px]" aria-hidden="true" />
            </Button>
            <span
              class="min-w-[54px] text-center font-mono tabular-nums text-control text-foreground"
              data-testid="library-page-indicator"
            >
              {{ pagination.currentPage }} / {{ pagination.totalPages }}
            </span>
            <Button
              variant="outline"
              size="sm"
              :disabled="pagination.currentPage >= pagination.totalPages"
              aria-label="下一页"
              data-testid="library-page-next"
              @click="goNextPage"
            >
              <RiArrowRightSLine class="w-[15px] h-[15px]" aria-hidden="true" />
            </Button>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>
