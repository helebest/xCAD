<script setup lang="ts">
import {
  RiArrowLeftDoubleLine,
  RiArrowRightDoubleLine,
  RiCloseLine,
  RiFile3Line,
  RiImageAddLine,
} from '@remixicon/vue';
import type { DrawingDetailDto, TileStreamProgress } from '@xcad/sdk';
import { nextTick, ref, watch } from 'vue';

const props = defineProps<{
  drawings: readonly DrawingDetailDto[];
  activeDocId: string | null;
  tileProgress: TileStreamProgress | null;
}>();

const emit = defineEmits<{
  select: [doc: DrawingDetailDto];
  close: [docId: string];
  uploadMissingImages: [docId: string];
}>();

const trackRef = ref<HTMLDivElement | null>(null);

function scrollTrack(direction: -1 | 1): void {
  const el = trackRef.value;
  if (!el) return;
  const delta = Math.max(140, Math.round(el.clientWidth * 0.6)) * direction;
  if (typeof el.scrollBy === 'function') {
    el.scrollBy({ left: delta, behavior: 'smooth' });
  } else {
    el.scrollLeft += delta;
  }
}

watch(
  () => props.activeDocId,
  async (activeId) => {
    if (!activeId) return;
    await nextTick();
    const activeBtn = trackRef.value?.querySelector<HTMLButtonElement>(
      `[data-testid="doc-tab-${activeId}"]`,
    );
    activeBtn?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  },
);
</script>

<template>
  <div
    v-if="drawings.length > 0"
    class="tab-strip-capsule"
    data-testid="drawing-tab-strip"
  >
    <button
      type="button"
      class="scroll-nav-btn"
      aria-label="向左滚动页签"
      data-testid="tab-scroll-left"
      @click="scrollTrack(-1)"
    >
      <RiArrowLeftDoubleLine class="icon-sm" aria-hidden="true" />
    </button>

    <div
      ref="trackRef"
      class="tab-scroll-track"
      role="tablist"
      aria-label="已打开图纸"
    >
      <div
        v-for="doc in drawings"
        :key="doc.docId"
        class="tab-item"
        :class="{ 'is-active': doc.docId === activeDocId }"
      >
        <button
          type="button"
          role="tab"
          class="tab-btn"
          :class="{ 'is-active': doc.docId === activeDocId }"
          :aria-selected="doc.docId === activeDocId"
          :title="doc.title"
          :data-testid="`doc-tab-${doc.docId}`"
          @click="emit('select', doc)"
        >
          <RiFile3Line class="icon-sm" aria-hidden="true" />
          <span class="tab-label">{{ doc.title }}</span>
          <span
            v-if="
              doc.docId === activeDocId &&
              tileProgress &&
              tileProgress.totalTiles > 0 &&
              tileProgress.mountedTiles < tileProgress.totalTiles
            "
            class="tile-micro-progress tabular-nums"
            data-testid="tab-tile-progress"
          >
            {{ tileProgress.mountedTiles }}/{{ tileProgress.totalTiles }}
          </span>
        </button>

        <button
          v-if="(doc.missingImages?.length ?? 0) > 0"
          type="button"
          class="missing-raster-btn tabular-nums"
          :title="`缺失 ${doc.missingImages?.length ?? 0} 张关联配图，点击补传`"
          :aria-label="`为 ${doc.title} 补传 ${doc.missingImages?.length ?? 0} 张缺失配图`"
          :data-testid="`missing-images-btn-${doc.docId}`"
          @click.stop="emit('uploadMissingImages', doc.docId)"
        >
          <RiImageAddLine class="icon-xs" aria-hidden="true" />
          <span>{{ doc.missingImages?.length ?? 0 }}</span>
        </button>

        <button
          type="button"
          class="tab-close-btn"
          :aria-label="`关闭 ${doc.title}`"
          :data-testid="`doc-tab-close-${doc.docId}`"
          @click.stop="emit('close', doc.docId)"
        >
          <RiCloseLine class="icon-xs" aria-hidden="true" />
        </button>
      </div>
    </div>

    <button
      type="button"
      class="scroll-nav-btn"
      aria-label="向右滚动页签"
      data-testid="tab-scroll-right"
      @click="scrollTrack(1)"
    >
      <RiArrowRightDoubleLine class="icon-sm" aria-hidden="true" />
    </button>
  </div>
</template>

<style scoped>
.tab-strip-capsule {
  pointer-events: auto;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 4px;
  min-width: 0;
  max-width: min(46vw, 620px);
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-capsule);
}

.scroll-nav-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 24px;
  min-height: 28px;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  border-radius: var(--radius-sm);
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.scroll-nav-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.tab-scroll-track {
  display: flex;
  align-items: center;
  gap: 2px;
  overflow-x: auto;
  min-width: 0;
  scrollbar-width: none;
  scroll-snap-type: inline proximity;
}

.tab-scroll-track::-webkit-scrollbar {
  display: none;
}

.tab-item {
  position: relative;
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
  border-radius: var(--radius-sm);
  scroll-snap-align: start;
  transition: background-color var(--transition-fast);
}

.tab-item:hover {
  background: var(--color-surface-hover);
}

.tab-item.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
}

.tab-btn {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-height: 28px;
  max-width: 184px;
  padding: 4px 6px 4px 8px;
  border: none;
  background: transparent;
  color: var(--color-foreground);
  font-size: var(--text-control);
  border-radius: var(--radius-sm);
  cursor: pointer;
  white-space: nowrap;
  transition: color var(--transition-fast);
}

.tab-btn[aria-selected='true'] {
  color: var(--color-accent-foreground);
  font-weight: var(--weight-medium);
}

.tab-btn[aria-selected='true']::after {
  content: '';
  position: absolute;
  inset: auto 8px 2px;
  border-block-end: 2px solid var(--color-accent-foreground);
}

.tab-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.tile-micro-progress {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  opacity: 0.82;
  flex-shrink: 0;
}

.missing-raster-btn {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  min-height: 22px;
  padding: 0 5px;
  border: none;
  background: transparent;
  color: var(--color-status-warning);
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  border-radius: var(--radius-sm);
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color var(--transition-fast);
}

.missing-raster-btn:hover {
  background: var(--color-surface-hover);
}

.tab-item.is-active .missing-raster-btn:hover {
  background: var(--color-surface-elevated);
}

.tab-close-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  margin-right: 3px;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  border-radius: var(--radius-sm);
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.tab-close-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.tab-item.is-active .tab-close-btn {
  color: var(--color-accent-foreground);
  opacity: 0.82;
}

.tab-item.is-active .tab-close-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
  opacity: 1;
}

.icon-sm {
  width: 14px;
  height: 14px;
  flex-shrink: 0;
}

.icon-xs {
  width: 13px;
  height: 13px;
  flex-shrink: 0;
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}

@media (max-width: 1024px) {
  .tab-strip-capsule {
    max-width: min(40vw, 380px);
  }
  .tab-btn {
    max-width: 132px;
  }
}

@media (max-width: 640px) {
  .tab-strip-capsule {
    max-width: 100%;
    order: 3;
  }
}
</style>
