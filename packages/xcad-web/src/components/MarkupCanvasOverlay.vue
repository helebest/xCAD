<script setup lang="ts">
import type {
  AnnotationItem,
  CadCamera,
  MarkupKind,
  MarkupSessionManager,
  MarkupTextBorderStyle,
} from '@xcad/sdk';
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
import {
  drawMarkupOverlay,
  prefersReducedMotion,
  type MarkupDraftOverlay,
  type RemoteCursorState,
  type RemoteGripGhostState,
} from '../markup-overlay';

export interface InlineMarkupTextEditorState {
  kind?: MarkupKind;
  worldPos: [number, number];
  value: string;
  placeholder: string;
  borderStyle?: MarkupTextBorderStyle;
  strokeCssColor?: string;
  textCssColor?: string;
  fontPx?: number;
  anchorAlign?: 'center' | 'left' | 'right' | 'top-left';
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
const inlineInputRef = ref<HTMLTextAreaElement | null>(null);
const drawnCount = ref(0);
let interpRafId: number | null = null;
const smoothedCursors = new Map<string, RemoteCursorState>();

const effectiveFontPx = computed<number>(() => {
  const raw = props.inlineEditor?.fontPx ?? 14;
  return Math.max(12, Math.min(28, Math.round(raw)));
});

const effectiveBorderStyle = computed<MarkupTextBorderStyle>(() => {
  const ed = props.inlineEditor;
  if (!ed) return 'all-border';
  if (ed.borderStyle) return ed.borderStyle;
  return ed.kind === 'text' ? 'no-border' : 'all-border';
});

const effectiveAnchorAlign = computed<'center' | 'left' | 'right' | 'top-left'>(() => {
  const ed = props.inlineEditor;
  if (!ed) return 'top-left';
  if (ed.anchorAlign) return ed.anchorAlign;
  if (ed.kind === 'rev-cloud-leader') return 'center';
  return 'top-left';
});

function estimateLineWidthPx(line: string, fontPx: number): number {
  let width = 0;
  for (const ch of line) {
    width += ch.charCodeAt(0) > 0x7f ? fontPx * 1.05 : fontPx * 0.64;
  }
  return Math.ceil(width);
}

const editorMetrics = computed<{ widthPx: number; lineCount: number; estHeightPx: number }>(() => {
  const ed = props.inlineEditor;
  const fontPx = effectiveFontPx.value;
  const source = ed ? (ed.value.length > 0 ? ed.value : ed.placeholder) : '';
  const lines = source.split(/\r?\n/);
  let maxLineW = 0;
  for (const line of lines) {
    maxLineW = Math.max(maxLineW, estimateLineWidthPx(line, fontPx));
  }
  const padX = effectiveBorderStyle.value === 'no-border' ? 14 : 20;
  const vw = props.camera ? Math.max(360, props.camera.viewportWidth) : 1280;
  const maxWidthPx = Math.max(360, vw - 120);
  const widthPx = Math.min(maxWidthPx, Math.max(120, maxLineW + padX + 14));
  const lineCount = Math.max(1, lines.length);
  const lineHeightPx = Math.max(18, Math.round(fontPx * 1.35));
  const estHeightPx = lineCount * lineHeightPx + 12;
  return { widthPx, lineCount, estHeightPx };
});

const inlineScreenPos = computed<{
  leftPx: number;
  topPx: number;
  transform: string;
} | null>(() => {
  void props.cameraVersion;
  if (!props.camera || !props.inlineEditor) return null;
  const [sx, sy] = props.camera.worldToScreen(
    props.inlineEditor.worldPos[0],
    props.inlineEditor.worldPos[1],
  );
  const vw = Math.max(320, props.camera.viewportWidth);
  const vh = Math.max(240, props.camera.viewportHeight);
  const { widthPx, estHeightPx } = editorMetrics.value;
  const align = effectiveAnchorAlign.value;
  const padSide = 12;
  const minTop = 64;
  const bottomReserve = 64;

  if (align === 'center') {
    const halfW = widthPx * 0.5;
    const halfH = estHeightPx * 0.5;
    const clampedX = Math.min(Math.max(padSide + halfW, sx), Math.max(padSide + halfW, vw - padSide - halfW));
    const clampedY = Math.min(
      Math.max(minTop + halfH, sy),
      Math.max(minTop + halfH, vh - bottomReserve - halfH),
    );
    return {
      leftPx: Math.round(clampedX),
      topPx: Math.round(clampedY),
      transform: 'translate(-50%, -50%)',
    };
  }

  if (align === 'left') {
    const halfH = estHeightPx * 0.5;
    const clampedX = Math.min(Math.max(padSide, sx + 4), Math.max(padSide, vw - padSide - widthPx));
    const clampedY = Math.min(
      Math.max(minTop + halfH, sy),
      Math.max(minTop + halfH, vh - bottomReserve - halfH),
    );
    return {
      leftPx: Math.round(clampedX),
      topPx: Math.round(clampedY),
      transform: 'translate(0, -50%)',
    };
  }

  if (align === 'right') {
    const halfH = estHeightPx * 0.5;
    const clampedX = Math.min(
      Math.max(padSide + widthPx, sx - 4),
      Math.max(padSide + widthPx, vw - padSide),
    );
    const clampedY = Math.min(
      Math.max(minTop + halfH, sy),
      Math.max(minTop + halfH, vh - bottomReserve - halfH),
    );
    return {
      leftPx: Math.round(clampedX),
      topPx: Math.round(clampedY),
      transform: 'translate(-100%, -50%)',
    };
  }

  // top-left (plain text tool)
  const clampedX = Math.min(Math.max(padSide, sx), Math.max(padSide, vw - padSide - widthPx));
  const clampedY = Math.min(
    Math.max(minTop, sy),
    Math.max(minTop, vh - bottomReserve - estHeightPx),
  );
  return {
    leftPx: Math.round(clampedX),
    topPx: Math.round(clampedY),
    transform: 'none',
  };
});

const textareaClass = computed<string>(() => {
  const base =
    'block font-sans font-medium leading-[1.35] whitespace-pre resize-none overflow-hidden outline-none focus:outline-none focus-visible:outline-none placeholder:text-text-muted transition-colors duration-150 ease-out';
  if (effectiveBorderStyle.value === 'bottom-border') {
    return `${base} border-0 border-b-[1.5px] border-solid bg-surface px-2 py-1`;
  }
  if (effectiveBorderStyle.value === 'no-border') {
    return `${base} rounded-sm border border-dashed bg-surface/60 px-1.5 py-0.5`;
  }
  return `${base} rounded-sm border-[1.5px] border-solid bg-surface-elevated px-2 py-1`;
});

const textareaInlineStyle = computed<Record<string, string>>(() => {
  const strokeColor = props.inlineEditor?.strokeCssColor || 'var(--color-focus-accent-border)';
  const textColor = props.inlineEditor?.textCssColor || 'var(--color-foreground)';
  const style: Record<string, string> = {
    width: `${editorMetrics.value.widthPx}px`,
    fontSize: `${effectiveFontPx.value}px`,
    color: textColor,
    caretColor: strokeColor,
  };
  if (effectiveBorderStyle.value === 'bottom-border') {
    style.borderBottomColor = strokeColor;
  } else {
    style.borderColor = strokeColor;
  }
  return style;
});

function syncTextareaHeight(): void {
  const el = inlineInputRef.value;
  if (!el) return;
  el.style.height = 'auto';
  const nextHeight = Math.max(24, el.scrollHeight);
  el.style.height = `${nextHeight}px`;
}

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
      existing.roleLabel = c.roleLabel ?? null;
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
    {
      suppressDraftTextBox: props.inlineEditor !== null,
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
    props.inlineEditor,
    props.remoteGripGhosts,
  ],
  async () => {
    await nextTick();
    redraw();
  },
  { immediate: true, deep: true },
);

watch(
  () => [props.inlineEditor !== null, props.inlineEditor?.worldPos?.[0], props.inlineEditor?.worldPos?.[1]],
  async ([open]) => {
    if (open) {
      await nextTick();
      syncTextareaHeight();
      inlineInputRef.value?.focus();
    }
  },
);

watch(
  () => [props.inlineEditor?.value, props.inlineEditor?.borderStyle, props.inlineEditor?.fontPx],
  async () => {
    if (!props.inlineEditor) return;
    await nextTick();
    syncTextareaHeight();
  },
);

onUnmounted(() => {
  stopCursorInterpolation();
  smoothedCursors.clear();
});

function handleInlineInput(ev: Event): void {
  const target = ev.target as HTMLTextAreaElement;
  emit('update:inlineText', target.value);
  syncTextareaHeight();
}

function handleInlineKeyDown(ev: KeyboardEvent): void {
  if (ev.isComposing || ev.keyCode === 229) {
    if (ev.key === 'Escape') {
      ev.stopPropagation();
    }
    return;
  }
  if (ev.key === 'Enter' && !ev.shiftKey) {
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

function focusInlineInput(): void {
  inlineInputRef.value?.focus();
}

defineExpose({ redraw, getCanvasElement, focusInlineInput });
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
      class="pointer-events-auto absolute z-[35]"
      :style="{
        left: `${inlineScreenPos.leftPx}px`,
        top: `${inlineScreenPos.topPx}px`,
        transform: inlineScreenPos.transform,
      }"
      :data-border-style="effectiveBorderStyle"
      data-testid="markup-inline-text-editor"
    >
      <textarea
        ref="inlineInputRef"
        wrap="off"
        :rows="editorMetrics.lineCount"
        :value="inlineEditor.value"
        :placeholder="inlineEditor.placeholder"
        aria-label="批注文字内容"
        :class="textareaClass"
        :style="textareaInlineStyle"
        data-testid="markup-inline-text-input"
        @input="handleInlineInput"
        @keydown="handleInlineKeyDown"
      ></textarea>
    </div>
  </div>
</template>
