<script setup lang="ts">
import type { AnnotationItem, CadCamera, MarkupSessionManager } from '@xcad/sdk';
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
import {
  drawMarkupOverlay,
  prefersReducedMotion,
  type MarkupDraftOverlay,
  type RemoteCursorState,
  type RemoteGripGhostState,
} from '../markup-overlay';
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
  remoteCursors?: readonly RemoteCursorState[];
  remoteGripGhosts?: readonly RemoteGripGhostState[];
  collabVersion?: number;
}>();

const emit = defineEmits<{
  'update:inlineText': [value: string];
  commitInlineText: [];
  cancelInlineText: [];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
const inlineInputRef = ref<HTMLInputElement | null>(null);
const drawnCount = ref(0);
let interpRafId: number | null = null;
const smoothedCursors = new Map<string, RemoteCursorState>();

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

function syncCursorTargets(): boolean {
  const incoming = props.remoteCursors ?? [];
  const activeIds = new Set<string>();
  const reduceMotion = prefersReducedMotion();
  let needsInterp = false;

  for (const c of incoming) {
    activeIds.add(c.clientId);
    const existing = smoothedCursors.get(c.clientId);
    if (!existing || reduceMotion) {
      smoothedCursors.set(c.clientId, {
        ...c,
        renderX: c.targetX,
        renderY: c.targetY,
      });
    } else {
      existing.displayName = c.displayName;
      existing.role = c.role;
      existing.colorKey = c.colorKey;
      existing.targetX = c.targetX;
      existing.targetY = c.targetY;
      existing.updatedAtMs = c.updatedAtMs;
      const dx = existing.targetX - existing.renderX;
      const dy = existing.targetY - existing.renderY;
      if (Math.hypot(dx, dy) > 1e-4) {
        needsInterp = true;
      }
    }
  }
  for (const cid of Array.from(smoothedCursors.keys())) {
    if (!activeIds.has(cid)) {
      smoothedCursors.delete(cid);
    }
  }
  return needsInterp && !reduceMotion;
}

function stopCursorInterpolation(): void {
  if (interpRafId !== null && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(interpRafId);
    interpRafId = null;
  }
}

function stepCursorInterpolation(): void {
  interpRafId = null;
  if (prefersReducedMotion()) {
    for (const c of smoothedCursors.values()) {
      c.renderX = c.targetX;
      c.renderY = c.targetY;
    }
    redraw();
    return;
  }
  let keepGoing = false;
  const cam = props.camera;
  const snapWorldEps = cam ? Math.max(1e-4, 0.5 / Math.max(1e-6, cam.scale)) : 1e-3;
  for (const c of smoothedCursors.values()) {
    const dx = c.targetX - c.renderX;
    const dy = c.targetY - c.renderY;
    if (Math.hypot(dx, dy) <= snapWorldEps) {
      c.renderX = c.targetX;
      c.renderY = c.targetY;
    } else {
      c.renderX += dx * 0.35;
      c.renderY += dy * 0.35;
      keepGoing = true;
    }
  }
  redraw();
  if (keepGoing && typeof requestAnimationFrame === 'function') {
    interpRafId = requestAnimationFrame(stepCursorInterpolation);
  }
}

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
    {
      remoteCursors: Array.from(smoothedCursors.values()),
      remoteGripGhosts: props.remoteGripGhosts ?? [],
    },
  );
}

watch(
  () => [props.remoteCursors, props.collabVersion],
  () => {
    const needsInterp = syncCursorTargets();
    redraw();
    if (needsInterp && interpRafId === null && typeof requestAnimationFrame === 'function') {
      interpRafId = requestAnimationFrame(stepCursorInterpolation);
    } else if (!needsInterp) {
      stopCursorInterpolation();
    }
  },
  { immediate: true, deep: true },
);

watch(
  () => [
    props.camera,
    props.cameraVersion,
    props.items,
    props.selectedId,
    props.visible,
    props.draft,
    props.markupVersion,
    props.remoteGripGhosts,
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

onUnmounted(() => {
  stopCursorInterpolation();
  smoothedCursors.clear();
});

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

function getCanvasElement(): HTMLCanvasElement | null {
  return canvasRef.value;
}

defineExpose({ redraw, getCanvasElement });
</script>

<template>
  <div class="absolute inset-0 pointer-events-none overflow-hidden" data-testid="markup-overlay-root">
    <canvas
      ref="canvasRef"
      class="absolute inset-0 w-full h-full pointer-events-none z-[12]"
      :data-markup-count="drawnCount"
      :data-markup-visible="visible ? 'true' : 'false'"
      :data-remote-cursor-count="(remoteCursors ?? []).length"
      :data-remote-ghost-count="(remoteGripGhosts ?? []).length"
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
