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
import { IconButton } from './ui/button';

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
    class="pointer-events-auto inline-flex items-center gap-0.5 p-1 min-w-0 max-w-[min(46vw,620px)] max-[1024px]:max-w-[min(40vw,380px)] max-[640px]:max-w-full max-[640px]:order-3 bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule"
    data-testid="drawing-tab-strip"
  >
    <IconButton
      label="向左滚动页签"
      class="min-w-6 min-h-7"
      data-testid="tab-scroll-left"
      @click="scrollTrack(-1)"
    >
      <RiArrowLeftDoubleLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
    </IconButton>

    <div
      ref="trackRef"
      class="tab-scroll-track flex items-center gap-0.5 overflow-x-auto min-w-0"
      role="tablist"
      aria-label="已打开图纸"
    >
      <div
        v-for="doc in drawings"
        :key="doc.docId"
        class="tab-item relative inline-flex items-center shrink-0 rounded-sm transition-colors duration-150 ease-out"
        :class="
          doc.docId === activeDocId
            ? 'bg-accent text-accent-foreground'
            : 'hover:bg-surface-hover'
        "
      >
        <button
          type="button"
          role="tab"
          class="tab-btn relative inline-flex items-center gap-1.5 min-h-7 max-w-[184px] max-[1024px]:max-w-[132px] py-1 pr-1.5 pl-2 border-0 bg-transparent text-control rounded-sm cursor-pointer whitespace-nowrap transition-colors duration-150 ease-out"
          :class="
            doc.docId === activeDocId
              ? 'text-accent-foreground font-medium'
              : 'text-foreground'
          "
          :aria-selected="doc.docId === activeDocId ? 'true' : 'false'"
          :title="doc.title"
          :data-testid="`doc-tab-${doc.docId}`"
          @click="emit('select', doc)"
        >
          <RiFile3Line class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span class="overflow-hidden text-ellipsis whitespace-nowrap">{{ doc.title }}</span>
          <span
            v-if="doc.revNo != null && doc.revNo > 0"
            class="font-mono text-meta opacity-80 shrink-0 tabular-nums"
            :data-testid="`doc-tab-rev-${doc.docId}`"
          >
            V{{ doc.revNo }}
          </span>
          <span
            v-if="
              doc.docId === activeDocId &&
              tileProgress &&
              tileProgress.totalTiles > 0 &&
              tileProgress.mountedTiles < tileProgress.totalTiles
            "
            class="font-mono text-meta opacity-80 shrink-0 tabular-nums"
            data-testid="tab-tile-progress"
          >
            {{ tileProgress.mountedTiles }}/{{ tileProgress.totalTiles }}
          </span>
        </button>

        <button
          v-if="(doc.missingImages?.length ?? 0) > 0"
          type="button"
          class="inline-flex items-center gap-0.5 min-h-[22px] px-1.5 border-0 bg-transparent text-status-warning font-mono text-meta rounded-sm cursor-pointer shrink-0 tabular-nums transition-colors duration-150 ease-out"
          :class="
            doc.docId === activeDocId
              ? 'hover:bg-surface-elevated'
              : 'hover:bg-surface-hover'
          "
          :title="`缺失 ${doc.missingImages?.length ?? 0} 张关联配图，点击补传`"
          :aria-label="`为 ${doc.title} 补传 ${doc.missingImages?.length ?? 0} 张缺失配图`"
          :data-testid="`missing-images-btn-${doc.docId}`"
          @click.stop="emit('uploadMissingImages', doc.docId)"
        >
          <RiImageAddLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
          <span>{{ doc.missingImages?.length ?? 0 }}</span>
        </button>

        <button
          type="button"
          class="inline-flex items-center justify-center w-[22px] h-[22px] mr-0.5 border-0 bg-transparent rounded-sm cursor-pointer shrink-0 transition-colors duration-150 ease-out hover:bg-surface-hover hover:text-foreground"
          :class="
            doc.docId === activeDocId
              ? 'text-accent-foreground opacity-80 hover:opacity-100'
              : 'text-text-secondary'
          "
          :aria-label="`关闭 ${doc.title}`"
          :data-testid="`doc-tab-close-${doc.docId}`"
          @click.stop="emit('close', doc.docId)"
        >
          <RiCloseLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
        </button>
      </div>
    </div>

    <IconButton
      label="向右滚动页签"
      class="min-w-6 min-h-7"
      data-testid="tab-scroll-right"
      @click="scrollTrack(1)"
    >
      <RiArrowRightDoubleLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
    </IconButton>
  </div>
</template>

<style scoped>
.tab-scroll-track {
  scrollbar-width: none;
  scroll-snap-type: inline proximity;
}

.tab-scroll-track::-webkit-scrollbar {
  display: none;
}

.tab-item {
  scroll-snap-align: start;
}

.tab-btn[aria-selected='true']::after {
  content: '';
  position: absolute;
  inset: auto 8px 2px;
  border-block-end: 2px solid var(--color-accent-foreground);
}
</style>
