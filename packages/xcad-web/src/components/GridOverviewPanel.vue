<script setup lang="ts">
import { RiCloseLine, RiFile3Line, RiLayoutGridLine } from '@remixicon/vue';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { ScrollArea } from './ui/scroll-area';

export interface GridOverviewItem {
  sceneKey: string;
  docId: string;
  layoutId: string;
  title: string;
  layoutName: string;
  primCount: number;
  isActive: boolean;
  thumbnailUrl: string | null;
}

defineProps<{
  open: boolean;
  items: readonly GridOverviewItem[];
}>();

const emit = defineEmits<{
  select: [item: GridOverviewItem];
  close: [];
}>();
</script>

<template>
  <section
    v-if="open"
    class="fixed inset-x-3 top-[var(--xcad-topbar-offset,60px)] bottom-3 z-[24] flex flex-col overflow-hidden bg-surface-elevated border border-border rounded-lg shadow-window"
    aria-labelledby="grid-overview-title"
    data-testid="grid-overview-panel"
  >
    <div class="flex items-center justify-between gap-2 px-3.5 py-2.5 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5">
        <RiLayoutGridLine class="w-[15px] h-[15px] shrink-0 text-foreground" aria-hidden="true" />
        <h2 id="grid-overview-title" class="m-0 text-section font-medium text-foreground">
          图纸总览
        </h2>
        <Badge mono>{{ items.length }}</Badge>
      </div>
      <Button
        variant="outline"
        size="md"
        aria-label="返回单图精览"
        data-testid="grid-overview-close"
        @click="emit('close')"
      >
        <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        <span>返回单图</span>
      </Button>
    </div>

    <div
      v-if="items.length === 0"
      class="flex-1 flex items-center justify-center p-6 text-body text-text-secondary"
    >
      尚未打开任何图纸，点击左上角「打开图纸」开始浏览
    </div>

    <ScrollArea v-else class="flex-1 p-3.5">
      <div
        class="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3 content-start"
        role="list"
        aria-label="图纸缩略图列表"
      >
        <button
          v-for="item in items"
          :key="item.sceneKey"
          type="button"
          role="listitem"
          class="flex flex-col p-0 border rounded-md bg-background text-foreground text-left overflow-hidden cursor-pointer transition-colors duration-150 ease-out hover:border-accent hover:bg-surface-hover"
          :class="item.isActive ? 'border-accent' : 'border-border'"
          :aria-pressed="item.isActive ? 'true' : 'false'"
          :data-testid="`grid-card-${item.sceneKey}`"
          @click="emit('select', item)"
        >
          <div class="w-full aspect-[4/3] bg-background border-b border-border flex items-center justify-center overflow-hidden">
            <img
              v-if="item.thumbnailUrl"
              :src="item.thumbnailUrl"
              :alt="`${item.title} - ${item.layoutName}`"
              class="block w-full h-full object-contain"
            />
            <div v-else class="flex items-center justify-center text-text-secondary">
              <RiFile3Line class="w-7 h-7 shrink-0" aria-hidden="true" />
            </div>
          </div>
          <div class="flex flex-col gap-0.5 px-2.5 py-2">
            <div class="text-control font-medium text-foreground truncate" :title="item.title">
              {{ item.title }}
            </div>
            <div class="flex items-center justify-between gap-2 text-meta text-text-secondary">
              <span class="truncate">{{ item.layoutName }}</span>
              <span class="font-mono shrink-0 tabular-nums">{{ item.primCount }} 图元</span>
            </div>
          </div>
        </button>
      </div>
    </ScrollArea>
  </section>
</template>
