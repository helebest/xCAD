<script setup lang="ts">
import type { AnnotationItem, CadCamera, MarkupSessionManager } from '@xcad/sdk';
import { computed, nextTick, ref, watch } from 'vue';
import { drawMarkupOverlay, type MarkupDraftOverlay } from '../markup-overlay';
import { Button } from './ui/button';

export interface InlineMarkupTextEditorState {
  worldPos: [number, number];
  value: string;
  placeholder: string;
}

const props = defineProps<{
  camera: CadCamera | null;
  cameraVersion: number;
  manager: MarkupSessionManager;
  items: readonly AnnotationItem[];
  selectedId: string | null;
  visible: boolean;
  draft: MarkupDraftOverlay | null;
  markupVersion: number;
  inlineEditor: InlineMarkupTextEditorState | null;
  getViewportClipPolygonWcs?: ((viewportId: number) => readonly [number, number][] | null) | undefined;
}>();

const emit = defineEmits<{
  'update:inlineText': [value: string];
  commitInlineText: [];
  cancelInlineText: [];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
const inlineInputRef = ref<HTMLInputElement | null>(null);
const drawnCount = ref(0);

const inlineScreenPos = computed<{ leftPx: number; topPx: number } | null>(() => {
  void props.cameraVersion;
  if (!props.camera || !props.inlineEditor) return null;
  const [sx, sy] = props.camera.worldToScreen(
    props.inlineEditor.worldPos[0],
    props.inlineEditor.worldPos[1],
  );
  return {
    leftPx: Math.min(Math.max(16, sx), Math.max(16, props.camera.viewportWidth - 260)),
    topPx: Math.min(Math.max(72, sy), Math.max(72, props.camera.viewportHeight - 72)),
  };
});

function redraw(): void {
  const canvas = canvasRef.value;
  if (!canvas || !props.camera) {
    drawnCount.value = 0;
    return;
  }
  drawnCount.value = drawMarkupOverlay(
    canvas,
    props.camera,
    props.manager,
    props.items,
    props.selectedId,
    props.visible,
    props.draft,
    props.getViewportClipPolygonWcs,
  );
}

watch(
  () => [
    props.camera,
    props.cameraVersion,
    props.items,
    props.selectedId,
    props.visible,
    props.draft,
    props.markupVersion,
  ],
  async () => {
    await nextTick();
    redraw();
  },
  { immediate: true, deep: true },
);

watch(
  () => props.inlineEditor !== null,
  async (open) => {
    if (open) {
      await nextTick();
      inlineInputRef.value?.focus();
    }
  },
);

function handleInlineKeyDown(ev: KeyboardEvent): void {
  if (ev.isComposing || ev.keyCode === 229) {
    if (ev.key === 'Escape') {
      ev.stopPropagation();
    }
    return;
  }
  if (ev.key === 'Enter') {
    ev.preventDefault();
    emit('commitInlineText');
  } else if (ev.key === 'Escape') {
    ev.stopPropagation();
    ev.preventDefault();
    emit('cancelInlineText');
  }
}

defineExpose({ redraw });
</script>

<template>
  <div class="absolute inset-0 pointer-events-none overflow-hidden" data-testid="markup-overlay-root">
    <canvas
      ref="canvasRef"
      class="absolute inset-0 w-full h-full pointer-events-none z-[12]"
      :data-markup-count="drawnCount"
      :data-markup-visible="visible ? 'true' : 'false'"
      data-testid="markup-overlay-canvas"
      aria-hidden="true"
    ></canvas>

    <div
      v-if="inlineEditor && inlineScreenPos"
      class="pointer-events-auto absolute z-[25] flex items-center gap-1.5 p-1.5 bg-surface-elevated border border-border rounded-md shadow-window"
      :style="{
        left: `${inlineScreenPos.leftPx}px`,
        top: `${inlineScreenPos.topPx}px`,
      }"
      data-testid="markup-inline-text-editor"
    >
      <input
        ref="inlineInputRef"
        type="text"
        :value="inlineEditor.value"
        :placeholder="inlineEditor.placeholder"
        class="w-[180px] min-h-7 px-2 py-1 rounded-sm border border-border bg-surface text-foreground text-control outline-none focus:border-accent"
        data-testid="markup-inline-text-input"
        @input="emit('update:inlineText', ($event.target as HTMLInputElement).value)"
        @keydown="handleInlineKeyDown"
      />
      <Button variant="primary" size="sm" data-testid="btn-commit-inline-markup-text" @click="emit('commitInlineText')">
        确定
      </Button>
    </div>
  </div>
</template>
