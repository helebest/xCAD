<script setup lang="ts">
import {
  RiAlertLine,
  RiChat3Line,
  RiCheckDoubleLine,
  RiDeleteBin2Line,
  RiDeleteBinLine,
  RiFilter3Line,
  RiFocus3Line,
  RiImage2Line,
  RiLinksLine,
  RiRefreshLine,
  RiSendPlane2Line,
} from '@remixicon/vue';
import type {
  AnnotationAttachment,
  AnnotationItem,
  DriftState,
  MarkupSeverity,
  MarkupStatus,
  XCadClient,
} from '@xcad/sdk';
import { computed, nextTick, ref, watch } from 'vue';
import { MARKUP_KIND_LABELS } from '../markup-overlay';
import type { SnapshotBlobLruCache } from '../snapshot-blob-cache';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { Input } from './ui/input';
import { ScrollArea } from './ui/scroll-area';

const STATUS_LABELS: Readonly<Record<MarkupStatus, string>> = {
  open: '待处理',
  replied: '已回复',
  resolved: '已改待核',
  closed: '已关闭',
  reopened: '已重开',
};

const SEVERITY_LABELS: Readonly<Record<MarkupSeverity, string>> = {
  info: '提示',
  minor: '一般',
  major: '重要',
  critical: '严重',
};

const DRIFT_LABELS: Readonly<Record<DriftState, string>> = {
  intact: '正常',
  moved: '已平移',
  reshaped: '已改形',
  missing_entity: '图元已删',
  manual_wcs: '空间锚点',
};

export interface MarkupListFilterState {
  status: 'all' | MarkupStatus;
  severity: 'all' | MarkupSeverity;
  drift: 'all' | DriftState;
  assignee: string;
}

const props = withDefaults(
  defineProps<{
    open: boolean;
    embedded?: boolean;
    quickStatusGroup?: 'all' | 'open' | 'resolved';
    filters?: MarkupListFilterState | undefined;
    replyDrafts?: Record<string, string> | undefined;
    items: readonly AnnotationItem[];
    selectedId: string | null;
    canReplyAnnotation?: boolean;
    canManageAnnotation?: boolean;
    reviewerSub?: string;
    submittingReplyIds?: readonly string[];
    client: XCadClient;
    snapshotCache: SnapshotBlobLruCache;
    activeDocId: string | null;
    activeRevNo: number | null;
  }>(),
  {
    embedded: false,
    canReplyAnnotation: true,
    canManageAnnotation: true,
    reviewerSub: '',
    submittingReplyIds: () => [],
  },
);

const emit = defineEmits<{
  close: [];
  focus: [item: AnnotationItem];
  select: [annotationId: string];
  deleteItem: [annotationId: string];
  requestClearAll: [];
  'update:quickStatusGroup': [group: 'all' | 'open' | 'resolved'];
  'update:filters': [next: MarkupListFilterState];
  'update:replyDraft': [payload: { annotationId: string; value: string }];
  addReply: [
    payload: {
      annotationId: string;
      body: string;
      statusTransition?: MarkupStatus | null;
      onSuccess?: () => void;
      onSettled?: () => void;
    },
  ];
  transitionStatus: [payload: { annotationId: string; status: MarkupStatus }];
  reanchorSingle: [annotationId: string];
  reanchorBatchMoved: [];
  openPhotoLightbox: [payload: { item: AnnotationItem; index: number }];
}>();

const localStatusFilter = ref<'all' | MarkupStatus>('all');
const localSeverityFilter = ref<'all' | MarkupSeverity>('all');
const localDriftFilter = ref<'all' | DriftState>('all');
const localAssigneeFilter = ref('');
const localQuickGroup = ref<'all' | 'open' | 'resolved'>('all');
const filtersExpanded = ref<boolean>(false);

const activeQuickGroup = computed<'all' | 'open' | 'resolved'>({
  get: () => props.quickStatusGroup ?? localQuickGroup.value,
  set: (group) => {
    localQuickGroup.value = group;
    emit('update:quickStatusGroup', group);
  },
});

function updateFilterField<K extends keyof MarkupListFilterState>(
  key: K,
  value: MarkupListFilterState[K],
): void {
  if (props.filters !== undefined) {
    emit('update:filters', { ...props.filters, [key]: value });
    return;
  }
  if (key === 'status') localStatusFilter.value = value as MarkupListFilterState['status'];
  else if (key === 'severity') localSeverityFilter.value = value as MarkupListFilterState['severity'];
  else if (key === 'drift') localDriftFilter.value = value as MarkupListFilterState['drift'];
  else if (key === 'assignee') localAssigneeFilter.value = value as string;
}

const statusFilter = computed<'all' | MarkupStatus>({
  get: () => props.filters?.status ?? localStatusFilter.value,
  set: (value) => updateFilterField('status', value),
});
const severityFilter = computed<'all' | MarkupSeverity>({
  get: () => props.filters?.severity ?? localSeverityFilter.value,
  set: (value) => updateFilterField('severity', value),
});
const driftFilter = computed<'all' | DriftState>({
  get: () => props.filters?.drift ?? localDriftFilter.value,
  set: (value) => updateFilterField('drift', value),
});
const assigneeFilter = computed<string>({
  get: () => props.filters?.assignee ?? localAssigneeFilter.value,
  set: (value) => updateFilterField('assignee', value),
});

const hasActiveAdvancedFilters = computed<boolean>(
  () =>
    statusFilter.value !== 'all' ||
    severityFilter.value !== 'all' ||
    driftFilter.value !== 'all' ||
    assigneeFilter.value.trim().length > 0,
);

const localReplyDrafts = ref<Record<string, string>>({});
const submittingReplyIds = ref<Set<string>>(new Set());
const snapshotTick = ref(0);
const inspectingSnapshotId = ref<string | null>(null);
const listElRef = ref<HTMLUListElement | null>(null);

const OPEN_GROUP_STATUSES = new Set<MarkupStatus>(['open', 'replied', 'reopened']);
const RESOLVED_GROUP_STATUSES = new Set<MarkupStatus>(['resolved', 'closed']);
let syncingStatusFilter = false;

watch(
  () => activeQuickGroup.value,
  (group) => {
    if (statusFilter.value === 'all') return;
    if (
      group === 'all' ||
      (group === 'open' && !OPEN_GROUP_STATUSES.has(statusFilter.value)) ||
      (group === 'resolved' && !RESOLVED_GROUP_STATUSES.has(statusFilter.value))
    ) {
      syncingStatusFilter = true;
      statusFilter.value = 'all';
    }
  },
);

watch(statusFilter, (nextStatus) => {
  if (syncingStatusFilter) {
    syncingStatusFilter = false;
    return;
  }
  if (nextStatus === 'all') {
    if (activeQuickGroup.value !== 'all') {
      activeQuickGroup.value = 'all';
    }
    return;
  }
  if (OPEN_GROUP_STATUSES.has(nextStatus) && activeQuickGroup.value !== 'open') {
    activeQuickGroup.value = 'open';
  } else if (RESOLVED_GROUP_STATUSES.has(nextStatus) && activeQuickGroup.value !== 'resolved') {
    activeQuickGroup.value = 'resolved';
  }
});

const canReply = computed(() => props.canReplyAnnotation || props.canManageAnnotation);
const canClearAll = computed(() => props.canManageAnnotation);
const canCloseOrReopen = computed(() => props.canManageAnnotation);
const canResolve = computed(() => props.canReplyAnnotation || props.canManageAnnotation);
const canReanchor = computed(() => props.canManageAnnotation);

function canEditOrDeleteItem(item: AnnotationItem): boolean {
  if (props.canManageAnnotation) {
    return true;
  }
  if (props.canReplyAnnotation) {
    return Boolean(props.reviewerSub) && item.authorSub === props.reviewerSub;
  }
  return false;
}

const driftPendingCount = computed(
  () => props.items.filter((a) => Boolean(a.drift?.driftPending)).length,
);

const movedAnnotations = computed(() =>
  props.items.filter((a) => a.drift?.state === 'moved' && !a.drift.driftPending),
);

const reanchorableMovedAnnotations = computed(() =>
  canReanchor.value ? movedAnnotations.value : [],
);

const filteredItems = computed(() => {
  const assigneeNeedle = assigneeFilter.value.trim().toLowerCase();
  return props.items.filter((item) => {
    if (activeQuickGroup.value === 'open') {
      if (item.status !== 'open' && item.status !== 'replied' && item.status !== 'reopened') {
        return false;
      }
    } else if (activeQuickGroup.value === 'resolved') {
      if (item.status !== 'resolved' && item.status !== 'closed') {
        return false;
      }
    }
    if (statusFilter.value !== 'all' && item.status !== statusFilter.value) return false;
    if (severityFilter.value !== 'all' && item.severity !== severityFilter.value) return false;
    if (driftFilter.value !== 'all') {
      const state = item.drift?.state ?? (item.anchor.mode === 'entity' ? 'intact' : 'manual_wcs');
      if (state !== driftFilter.value) return false;
    }
    if (assigneeNeedle) {
      const hay = `${item.assignee} ${item.authorName}`.toLowerCase();
      if (!hay.includes(assigneeNeedle)) return false;
    }
    return true;
  });
});

const panelClass = computed<string>(() => {
  return 'max-w-[328px] w-[min(328px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(328px,calc(100vw-88px))] max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-168px))] min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-222px))] min-[640px]:max-[860px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-190px)] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-198px)] max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,148px)-64px)]';
});

function driftBadgeClass(item: AnnotationItem): string {
  const d = item.drift;
  if (!d) return 'text-text-secondary';
  if (d.driftPending) return 'text-text-secondary';
  if (d.state === 'moved' || d.state === 'reshaped') return 'text-status-warning';
  if (d.state === 'missing_entity') return 'text-status-danger';
  if (d.state === 'intact') return 'text-status-success';
  return 'text-text-secondary';
}

function driftBadgeText(item: AnnotationItem): string {
  const d = item.drift;
  if (!d) return item.anchor.mode === 'entity' ? '实体锚定' : '空间锚点';
  if (d.driftPending) return '漂移计算中';
  return DRIFT_LABELS[d.state] ?? d.state;
}

function statusBadgeClass(status: MarkupStatus): string {
  if (status === 'closed') return 'text-status-success';
  if (status === 'resolved' || status === 'replied') return 'text-foreground';
  if (status === 'reopened') return 'text-status-warning';
  return 'text-focus-accent';
}

const MAX_PREFETCH_MEDIA_BLOBS = 12;

async function ensureSnapshotLoaded(item: AnnotationItem, maxAttachmentBlobs = 12): Promise<number> {
  if (!props.activeDocId) return 0;
  let loaded = 0;
  if (item.snapshotHashHex && !props.snapshotCache.getCachedUrl(item.docId, item.snapshotHashHex)) {
    await props.snapshotCache.getOrFetch(props.client, item.docId, item.snapshotHashHex);
    loaded += 1;
  }
  if (item.attachments && item.attachments.length > 0 && maxAttachmentBlobs > 0) {
    let attFetched = 0;
    for (const att of item.attachments) {
      if (attFetched >= maxAttachmentBlobs) break;
      if (att.snapshotHashHex && !props.snapshotCache.getCachedUrl(item.docId, att.snapshotHashHex)) {
        await props.snapshotCache.getOrFetch(props.client, item.docId, att.snapshotHashHex);
        attFetched += 1;
        loaded += 1;
      }
    }
  }
  if (loaded > 0) {
    snapshotTick.value += 1;
  }
  return loaded;
}

function getSnapshotBlobUrl(item: AnnotationItem): string | null {
  void snapshotTick.value;
  if (!item.snapshotHashHex) return null;
  return props.snapshotCache.getCachedUrl(item.docId, item.snapshotHashHex);
}

function getAttachmentImageSrc(item: AnnotationItem, att: AnnotationAttachment): string | null {
  void snapshotTick.value;
  if (att.snapshotHashHex) {
    return props.snapshotCache.getCachedUrl(item.docId, att.snapshotHashHex);
  }
  return att.imageUrl ?? null;
}

watch(
  () => [props.open, props.selectedId, props.activeDocId, props.items] as const,
  ([isOpen, selId, _docId, items]) => {
    snapshotTick.value += 1;
    if (!isOpen) return;
    let remainingBudget = MAX_PREFETCH_MEDIA_BLOBS;
    if (selId) {
      const sel = items.find((i) => i.annotationId === selId);
      if (sel && (sel.snapshotHashHex || (sel.attachments && sel.attachments.length > 0))) {
        const cap = Math.min(remainingBudget, 8);
        remainingBudget = Math.max(0, remainingBudget - cap);
        void ensureSnapshotLoaded(sel, cap);
      }
    }
    for (const item of items) {
      if (remainingBudget <= 0) break;
      if (item.annotationId === selId) continue;
      const hasMedia = Boolean(item.snapshotHashHex || (item.attachments && item.attachments.length > 0));
      if (!hasMedia) continue;
      const perItemCap = Math.min(remainingBudget, 2);
      remainingBudget -= perItemCap;
      void ensureSnapshotLoaded(item, perItemCap);
    }
  },
  { immediate: true, deep: true },
);

const isSelectedItemVisible = computed<boolean>(
  () =>
    props.selectedId !== null &&
    filteredItems.value.some((item) => item.annotationId === props.selectedId),
);

watch(
  [() => props.open, () => props.selectedId, isSelectedItemVisible],
  async ([isOpen, selId, inFiltered]) => {
    if (!isOpen || !selId || !inFiltered) return;
    await nextTick();
    if (!props.open || props.selectedId !== selId || !isSelectedItemVisible.value) return;
    const listEl = listElRef.value;
    if (!listEl) return;
    const targetTestId = `markup-list-row-${selId}`;
    for (const child of Array.from(listEl.children)) {
      if (child instanceof HTMLElement && child.dataset.testid === targetTestId) {
        child.scrollIntoView?.({ block: 'nearest' });
        break;
      }
    }
  },
  { immediate: true },
);

function handleRowClick(item: AnnotationItem): void {
  emit('select', item.annotationId);
  emit('focus', item);
  if (item.snapshotHashHex || (item.attachments && item.attachments.length > 0)) {
    void ensureSnapshotLoaded(item);
  }
}

function getReplyDraft(annotationId: string): string {
  const source = props.replyDrafts ?? localReplyDrafts.value;
  return source[annotationId] ?? '';
}

function setReplyDraft(annotationId: string, value: string): void {
  if (props.replyDrafts !== undefined) {
    emit('update:replyDraft', { annotationId, value });
    return;
  }
  if (!value) {
    const next = { ...localReplyDrafts.value };
    delete next[annotationId];
    localReplyDrafts.value = next;
  } else {
    localReplyDrafts.value = { ...localReplyDrafts.value, [annotationId]: value };
  }
}

function isReplyComposerDisabled(item: AnnotationItem): boolean {
  return (
    item.annotationId.startsWith('local-ann-') ||
    submittingReplyIds.value.has(item.annotationId) ||
    Boolean(props.submittingReplyIds?.includes(item.annotationId))
  );
}

function handleSubmitReply(item: AnnotationItem): void {
  if (!canReply.value || isReplyComposerDisabled(item)) return;
  const text = getReplyDraft(item.annotationId).trim();
  if (!text) return;
  const annId = item.annotationId;
  const nextSubmitting = new Set(submittingReplyIds.value);
  nextSubmitting.add(annId);
  submittingReplyIds.value = nextSubmitting;
  const shouldTransitionReplied = item.status === 'open' || item.status === 'reopened';
  emit('addReply', {
    annotationId: annId,
    body: text,
    ...(shouldTransitionReplied ? { statusTransition: 'replied' as const } : {}),
    onSuccess: () => {
      if (getReplyDraft(annId).trim() === text) {
        setReplyDraft(annId, '');
      }
    },
    onSettled: () => {
      if (submittingReplyIds.value.has(annId)) {
        const updated = new Set(submittingReplyIds.value);
        updated.delete(annId);
        submittingReplyIds.value = updated;
      }
    },
  });
}
</script>

<template>
  <component
    :is="embedded ? 'div' : FloatingPanel"
    v-bind="
      embedded
        ? {
            class: 'flex flex-col flex-1 min-h-[140px]',
            'data-testid': 'markup-list-panel',
          }
        : {
            open,
            title: '批注台账',
            titleId: 'markup-list-panel-title',
            closeLabel: '关闭批注台账',
            closeTestId: 'btn-close-markup-list',
            placement: 'top-right',
            class: panelClass,
            'data-testid': 'markup-list-panel',
          }
    "
    @close="emit('close')"
  >
    <template v-if="!embedded" #icon>
      <RiChat3Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>
    <template v-if="!embedded" #title-meta>
      <Badge mono data-testid="markup-list-count">{{ items.length }}</Badge>
    </template>

    <!-- Streamlined Stitch Top Row: 全部 / 待处理 / 已解决 + 筛选 toggle + 清空 -->
    <div
      class="flex items-center justify-between gap-1.5 px-3 py-2 border-b border-border bg-surface-dim shrink-0"
    >
      <div class="inline-flex items-center gap-1" role="group" aria-label="批注状态筛选">
        <button
          type="button"
          class="min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
          :class="
            activeQuickGroup === 'all'
              ? 'bg-surface-container border-outline text-foreground'
              : 'bg-transparent border-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground'
          "
          :aria-pressed="activeQuickGroup === 'all'"
          data-testid="markup-quick-filter-all"
          @click="activeQuickGroup = 'all'"
        >
          全部
        </button>
        <button
          type="button"
          class="min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
          :class="
            activeQuickGroup === 'open'
              ? 'bg-surface-container border-outline text-foreground'
              : 'bg-transparent border-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground'
          "
          :aria-pressed="activeQuickGroup === 'open'"
          data-testid="markup-quick-filter-open"
          @click="activeQuickGroup = 'open'"
        >
          待处理
        </button>
        <button
          type="button"
          class="min-h-6 px-2 rounded-sm border text-meta font-medium cursor-pointer transition-colors duration-150 ease-out"
          :class="
            activeQuickGroup === 'resolved'
              ? 'bg-surface-container border-outline text-foreground'
              : 'bg-transparent border-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground'
          "
          :aria-pressed="activeQuickGroup === 'resolved'"
          data-testid="markup-quick-filter-resolved"
          @click="activeQuickGroup = 'resolved'"
        >
          已解决
        </button>
      </div>

      <div class="inline-flex items-center gap-1 shrink-0">
        <IconButton
          label="展开或收起高级筛选"
          :pressed="filtersExpanded || hasActiveAdvancedFilters"
          :aria-expanded="filtersExpanded"
          class="min-w-6 min-h-6"
          data-testid="btn-markup-toggle-filters"
          @click="filtersExpanded = !filtersExpanded"
        >
          <RiFilter3Line class="w-3.5 h-3.5" aria-hidden="true" />
        </IconButton>

        <Button
          v-if="canClearAll"
          variant="subtle"
          size="sm"
          class="min-h-6 px-2 gap-1 text-meta text-text-secondary hover:text-status-danger"
          :disabled="items.length === 0"
          aria-label="清空全部批注"
          data-testid="btn-markup-clear-all"
          @click="emit('requestClearAll')"
        >
          <RiDeleteBin2Line class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span>清空</span>
        </Button>
      </div>
    </div>

    <!-- Collapsible Multi-Dimensional Advanced Filters (hidden by default for clean Stitch view) -->
    <div
      v-show="filtersExpanded"
      :data-expanded="filtersExpanded ? 'true' : 'false'"
      class="flex flex-col gap-1.5 px-3 py-2 border-b border-border shrink-0"
      data-testid="markup-advanced-filters"
    >
      <div class="grid grid-cols-3 gap-1">
        <select
          v-model="statusFilter"
          aria-label="按流转状态筛选"
          class="min-h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground text-meta outline-none focus:outline-none focus:border-focus-accent-border"
          data-testid="markup-filter-status"
        >
          <option value="all">全部状态</option>
          <option value="open">待处理</option>
          <option value="replied">已回复</option>
          <option value="resolved">已改待核</option>
          <option value="closed">已关闭</option>
          <option value="reopened">已重开</option>
        </select>

        <select
          v-model="severityFilter"
          aria-label="按严重度筛选"
          class="min-h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground text-meta outline-none focus:outline-none focus:border-focus-accent-border"
          data-testid="markup-filter-severity"
        >
          <option value="all">全部等级</option>
          <option value="info">提示</option>
          <option value="minor">一般</option>
          <option value="major">重要</option>
          <option value="critical">严重</option>
        </select>

        <select
          v-model="driftFilter"
          aria-label="按五态漂移筛选"
          class="min-h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground text-meta outline-none focus:outline-none focus:border-focus-accent-border"
          data-testid="markup-filter-drift"
        >
          <option value="all">全部漂移</option>
          <option value="intact">正常</option>
          <option value="moved">已平移</option>
          <option value="reshaped">已改形</option>
          <option value="missing_entity">图元已删</option>
          <option value="manual_wcs">空间锚点</option>
        </select>
      </div>

      <Input
        v-model="assigneeFilter"
        placeholder="筛选责任人或提出人..."
        data-testid="markup-filter-assignee"
      />
    </div>

    <!-- Drift pending & batch re-snap action bar -->
    <div
      v-if="driftPendingCount > 0 || movedAnnotations.length > 0"
      class="flex items-center justify-between gap-2 px-3 py-1.5 border-b border-border bg-surface shrink-0"
      data-testid="markup-drift-action-bar"
    >
      <span
        v-if="driftPendingCount > 0"
        class="inline-flex items-center gap-1 text-meta text-text-secondary"
        data-testid="drift-pending-indicator"
      >
        <RiRefreshLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
        <span>{{ driftPendingCount }} 条漂移计算中...</span>
      </span>
      <span v-else class="inline-flex items-center gap-1 text-meta text-status-warning">
        <RiLinksLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
        <span>{{ movedAnnotations.length }} 条图元已平移</span>
      </span>

      <Button
        v-if="reanchorableMovedAnnotations.length > 0"
        variant="primary"
        size="sm"
        class="shrink-0"
        data-testid="btn-batch-reanchor-moved"
        @click="emit('reanchorBatchMoved')"
      >
        一键跟随吸附 ({{ reanchorableMovedAnnotations.length }})
      </Button>
    </div>

    <component :is="embedded ? 'div' : ScrollArea" :class="embedded ? 'flex-1' : 'flex-1 min-h-0'">
      <div
        v-if="filteredItems.length === 0"
        class="px-3 py-6 text-center text-control text-text-secondary"
        data-testid="markup-list-empty"
      >
        暂无批注记录，可在左侧选择批注类型绘制
      </div>

      <ul v-else ref="listElRef" class="m-0 p-0 list-none divide-y divide-border" data-testid="markup-list-items">
        <li
          v-for="(item, idx) in filteredItems"
          :key="item.annotationId"
          class="flex flex-col transition-colors duration-150 ease-out"
          :class="selectedId === item.annotationId ? 'bg-surface-hover' : 'hover:bg-surface-hover'"
          :data-testid="`markup-list-row-${item.annotationId}`"
          :data-drift-state="item.drift?.state ?? (item.anchor.mode === 'entity' ? 'intact' : 'manual_wcs')"
          :data-status="item.status"
        >
          <!-- Flat summary row (zero nested bordered cards) -->
          <div class="flex items-start justify-between gap-2 px-3 py-2">
            <button
              type="button"
              class="flex-1 min-w-0 flex flex-col items-start gap-1 border-0 bg-transparent p-0 text-left cursor-pointer text-foreground"
              :data-testid="`markup-row-focus-${item.annotationId}`"
              @click="handleRowClick(item)"
            >
              <div class="flex items-center gap-1.5 w-full min-w-0">
                <span class="font-mono text-meta text-focus-accent tabular-nums shrink-0">
                  #{{ idx + 1 }}
                </span>
                <span class="text-control font-medium text-foreground truncate">
                  {{ item.contentText || MARKUP_KIND_LABELS[item.kind] }}
                </span>
                <span
                  class="text-meta shrink-0 ml-auto"
                  :class="statusBadgeClass(item.status)"
                  data-testid="markup-row-status"
                >
                  {{ STATUS_LABELS[item.status] }}
                </span>
              </div>

              <div class="flex items-center gap-1.5 flex-wrap text-meta text-text-secondary">
                <span>{{ MARKUP_KIND_LABELS[item.kind] }}</span>
                <span v-if="item.attachments && item.attachments.length > 0" class="font-mono text-focus-accent">
                  {{ item.attachments.length }}张照片
                </span>
                <span>{{ SEVERITY_LABELS[item.severity] }}</span>
                <span>{{ item.authorName }}</span>
                <span v-if="item.replies && item.replies.length > 0" class="font-mono text-foreground">
                  {{ item.replies.length }}条回复
                </span>
                <span v-if="item.assignee">指派: {{ item.assignee }}</span>
                <span
                  class="font-mono"
                  :class="driftBadgeClass(item)"
                  :data-testid="`markup-drift-badge-${item.annotationId}`"
                >
                  {{ driftBadgeText(item) }}
                </span>
              </div>
            </button>

            <div class="flex items-center gap-0.5 shrink-0">
              <IconButton
                label="飞行聚焦至该批注"
                class="min-w-6 min-h-6"
                :data-testid="`btn-focus-markup-${item.annotationId}`"
                @click="handleRowClick(item)"
              >
                <RiFocus3Line class="w-3.5 h-3.5" aria-hidden="true" />
              </IconButton>
              <IconButton
                v-if="canEditOrDeleteItem(item)"
                label="删除该批注"
                class="min-w-6 min-h-6 text-text-secondary hover:text-status-danger"
                :data-testid="`btn-delete-markup-${item.annotationId}`"
                @click.stop="emit('deleteItem', item.annotationId)"
              >
                <RiDeleteBinLine class="w-3.5 h-3.5" aria-hidden="true" />
              </IconButton>
            </div>
          </div>

          <!-- Per-item drift guidance & single re-snap button -->
          <div
            v-if="item.drift && !item.drift.driftPending && (item.drift.state === 'moved' || item.drift.state === 'reshaped' || item.drift.state === 'missing_entity')"
            class="flex items-center justify-between gap-2 px-3 pb-2"
          >
            <span
              class="inline-flex items-center gap-1 text-meta min-w-0 truncate"
              :class="item.drift.state === 'missing_entity' ? 'text-status-danger' : 'text-status-warning'"
            >
              <RiAlertLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
              <span v-if="item.drift.state === 'moved'" class="truncate">锚定构件已平移</span>
              <span v-else-if="item.drift.state === 'reshaped'" class="truncate">构件已改形，请对照快照复核</span>
              <span v-else class="truncate">锚定构件已删除，请核查快照</span>
            </span>

            <Button
              v-if="item.drift.state === 'moved' && canReanchor"
              variant="outline"
              size="sm"
              class="shrink-0"
              :data-testid="`btn-reanchor-${item.annotationId}`"
              @click.stop="emit('reanchorSingle', item.annotationId)"
            >
              一键跟随吸附
            </Button>
            <Button
              v-else-if="item.snapshotHashHex"
              variant="outline"
              size="sm"
              class="shrink-0"
              :data-testid="`btn-inspect-v1-snapshot-${item.annotationId}`"
              @click.stop="
                emit('select', item.annotationId);
                inspectingSnapshotId =
                  inspectingSnapshotId === item.annotationId ? null : item.annotationId;
                void ensureSnapshotLoaded(item);
              "
            >
              <RiImage2Line class="w-3.5 h-3.5" aria-hidden="true" />
              <span>核对快照</span>
            </Button>
          </div>

          <!-- Expanded detail & workflow thread for selected annotation -->
          <div
            v-if="selectedId === item.annotationId"
            class="flex flex-col gap-2 px-3 pb-2.5 pt-1.5 border-t border-border"
            :data-testid="`markup-detail-${item.annotationId}`"
          >
            <div v-if="item.snapshotHashHex" class="flex flex-col gap-1">
              <div class="flex items-center justify-between text-meta text-text-secondary">
                <span>问题局部快照</span>
                <span class="font-mono">{{ item.snapshotHashHex.slice(0, 8) }}</span>
              </div>
              <img
                v-if="getSnapshotBlobUrl(item)"
                :src="getSnapshotBlobUrl(item)!"
                alt="批注问题局部快照"
                class="w-full rounded-sm border border-border object-contain bg-background"
                :class="inspectingSnapshotId === item.annotationId ? 'max-h-[200px]' : 'max-h-[120px]'"
                :data-testid="`markup-snapshot-img-${item.annotationId}`"
              />
              <span v-else class="text-meta text-text-secondary">快照加载中...</span>
            </div>

            <div
              v-if="item.attachments && item.attachments.length > 0"
              class="flex flex-col gap-1"
              :data-testid="`markup-photo-attachments-${item.annotationId}`"
            >
              <div class="flex items-center justify-between text-meta text-text-secondary">
                <span>现场照片 ({{ item.attachments.length }})</span>
                <span>点击查看大图</span>
              </div>
              <div class="grid grid-cols-3 gap-1.5">
                <button
                  v-for="(att, attIdx) in item.attachments"
                  :key="att.snapshotHashHex || att.imageUrl || attIdx"
                  type="button"
                  class="relative overflow-hidden rounded-sm border border-border bg-background aspect-square p-0 cursor-pointer hover:border-accent"
                  :data-testid="`markup-photo-thumb-${item.annotationId}-${attIdx}`"
                  @click.stop="emit('openPhotoLightbox', { item, index: attIdx })"
                >
                  <img
                    v-if="getAttachmentImageSrc(item, att)"
                    :src="getAttachmentImageSrc(item, att)!"
                    :alt="att.caption || `现场照片 ${attIdx + 1}`"
                    class="w-full h-full object-cover block"
                  />
                  <span v-else class="text-meta text-text-secondary">加载中</span>
                </button>
              </div>
            </div>

            <div v-if="canReply" class="flex items-center gap-1 flex-wrap">
              <Button
                v-if="canResolve && item.status !== 'resolved' && item.status !== 'closed'"
                variant="outline"
                size="sm"
                :data-testid="`btn-status-resolved-${item.annotationId}`"
                @click="emit('transitionStatus', { annotationId: item.annotationId, status: 'resolved' })"
              >
                <RiCheckDoubleLine class="w-3.5 h-3.5" aria-hidden="true" />
                <span>标记已改</span>
              </Button>
              <Button
                v-if="canCloseOrReopen && item.status !== 'closed'"
                variant="primary"
                size="sm"
                :data-testid="`btn-status-closed-${item.annotationId}`"
                @click="emit('transitionStatus', { annotationId: item.annotationId, status: 'closed' })"
              >
                复核关闭
              </Button>
              <Button
                v-if="canCloseOrReopen && (item.status === 'closed' || item.status === 'resolved')"
                variant="outline"
                size="sm"
                :data-testid="`btn-status-reopened-${item.annotationId}`"
                @click="emit('transitionStatus', { annotationId: item.annotationId, status: 'reopened' })"
              >
                驳回重开
              </Button>
            </div>

            <div
              v-if="item.replies && item.replies.length > 0"
              class="flex flex-col divide-y divide-border border-t border-border pt-1"
              :data-testid="`markup-replies-${item.annotationId}`"
            >
              <div
                v-for="rep in item.replies"
                :key="rep.replyId"
                class="py-1.5 flex flex-col gap-0.5"
              >
                <div class="flex items-center justify-between gap-1 text-meta text-text-secondary">
                  <span class="font-medium text-foreground">{{ rep.authorName }}</span>
                  <span v-if="rep.statusTransition">{{ STATUS_LABELS[rep.statusTransition] }}</span>
                </div>
                <p class="m-0 text-control text-foreground break-words">{{ rep.body }}</p>
              </div>
            </div>

            <div v-if="canReply" class="flex items-center gap-1 pt-0.5">
              <Input
                :model-value="getReplyDraft(item.annotationId)"
                :disabled="isReplyComposerDisabled(item)"
                :placeholder="
                  item.annotationId.startsWith('local-ann-')
                    ? '批注保存中，请稍候...'
                    : '输入校审回复...'
                "
                :data-testid="`markup-reply-input-${item.annotationId}`"
                @update:model-value="setReplyDraft(item.annotationId, String($event))"
                @keydown.enter.prevent="handleSubmitReply(item)"
              />
              <IconButton
                label="发送回复"
                :disabled="isReplyComposerDisabled(item) || !getReplyDraft(item.annotationId).trim()"
                :data-testid="`btn-send-reply-${item.annotationId}`"
                @click="handleSubmitReply(item)"
              >
                <RiSendPlane2Line class="w-3.5 h-3.5" aria-hidden="true" />
              </IconButton>
            </div>
          </div>
        </li>
      </ul>
    </component>
  </component>
</template>
