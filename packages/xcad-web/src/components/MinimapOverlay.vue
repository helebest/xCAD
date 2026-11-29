<script setup lang="ts">
import { CadCamera, type BackgroundTheme } from '@xcad/sdk';
import { onMounted, ref, watch } from 'vue';
import { readSemanticTokenColor } from '../search-highlight';

const MINIMAP_WIDTH = 192;
const MINIMAP_HEIGHT = 144;

const props = defineProps<{
  visible: boolean;
  thumbnailUrl: string | null;
  sceneExtents: readonly [number, number, number, number] | null;
  cameraViewBounds: readonly [number, number, number, number] | null;
  theme: BackgroundTheme;
}>();

const emit = defineEmits<{
  navigate: [worldX: number, worldY: number];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
let isDragging = false;
let activePointerId: number | null = null;

function buildMinimapCamera(width: number, height: number): CadCamera | null {
  if (!props.sceneExtents) return null;
  const cam = new CadCamera();
  cam.setViewport(Math.max(1, width), Math.max(1, height), 1);
  cam.fitExtents(props.sceneExtents, 0.06);
  return cam;
}

function drawViewportRect(): void {
  const canvas = canvasRef.value;
  if (!canvas || !props.visible) return;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
  const cssW = Math.max(1, canvas.clientWidth || MINIMAP_WIDTH);
  const cssH = Math.max(1, canvas.clientHeight || MINIMAP_HEIGHT);
  const pxW = Math.round(cssW * dpr);
  const pxH = Math.round(cssH * dpr);

  if (canvas.width !== pxW) canvas.width = pxW;
  if (canvas.height !== pxH) canvas.height = pxH;

  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, pxW, pxH);

  if (!props.sceneExtents || !props.cameraViewBounds) {
    ctx.restore();
    return;
  }

  const thumbCam = buildMinimapCamera(cssW, cssH);
  if (!thumbCam) {
    ctx.restore();
    return;
  }

  const [vMinX, vMinY, vMaxX, vMaxY] = props.cameraViewBounds;
  const [x0, y0] = thumbCam.worldToScreen(vMinX, vMaxY);
  const [x1, y1] = thumbCam.worldToScreen(vMaxX, vMinY);

  // Intersect both projected viewport corners against the minimap frame before sizing.
  const minX = Math.max(1, Math.min(cssW - 1, Math.min(x0, x1)));
  const maxX = Math.max(1, Math.min(cssW - 1, Math.max(x0, x1)));
  const minY = Math.max(1, Math.min(cssH - 1, Math.min(y0, y1)));
  const maxY = Math.max(1, Math.min(cssH - 1, Math.max(y0, y1)));

  const rw = Math.max(6, Math.min(cssW - 2, maxX - minX));
  const rh = Math.max(6, Math.min(cssH - 2, maxY - minY));
  const rx = Math.max(1, Math.min(cssW - rw - 1, minX));
  const ry = Math.max(1, Math.min(cssH - rh - 1, minY));

  const accent = readSemanticTokenColor('--color-accent');
  ctx.scale(dpr, dpr);
  ctx.strokeStyle = accent;
  ctx.fillStyle = accent;
  ctx.lineWidth = 1.5;

  ctx.globalAlpha = 0.14;
  ctx.fillRect(rx, ry, rw, rh);
  ctx.globalAlpha = 0.95;
  ctx.strokeRect(rx, ry, rw, rh);
  ctx.restore();
}

function projectEventToWorld(ev: PointerEvent): [number, number] | null {
  const canvas = canvasRef.value;
  if (!canvas || !props.sceneExtents) return null;
  const rect = canvas.getBoundingClientRect();
  const w = Math.max(1, rect.width || MINIMAP_WIDTH);
  const h = Math.max(1, rect.height || MINIMAP_HEIGHT);
  const localX = Math.max(0, Math.min(w, ev.clientX - rect.left));
  const localY = Math.max(0, Math.min(h, ev.clientY - rect.top));
  const thumbCam = buildMinimapCamera(w, h);
  if (!thumbCam) return null;
  const world = thumbCam.screenToWorld(localX, localY);
  return [world.x, world.y];
}

function handlePointerDown(ev: PointerEvent): void {
  if (ev.button !== 0) return;
  const world = projectEventToWorld(ev);
  if (!world) return;
  isDragging = true;
  activePointerId = ev.pointerId;
  try {
    canvasRef.value?.setPointerCapture(ev.pointerId);
  } catch {
    // Synthetic pointer events in unit tests may not have an active pointer id.
  }
  emit('navigate', world[0], world[1]);
}

function handlePointerMove(ev: PointerEvent): void {
  if (!isDragging) return;
  const world = projectEventToWorld(ev);
  if (!world) return;
  emit('navigate', world[0], world[1]);
}

function handlePointerEnd(): void {
  if (!isDragging) return;
  isDragging = false;
  if (activePointerId !== null) {
    try {
      canvasRef.value?.releasePointerCapture(activePointerId);
    } catch {
      // Ignore synthetic capture release errors.
    }
    activePointerId = null;
  }
}

watch(
  () => [props.visible, props.sceneExtents, props.cameraViewBounds, props.theme, props.thumbnailUrl],
  () => {
    drawViewportRect();
  },
  { deep: true, flush: 'post' },
);

onMounted(() => {
  drawViewportRect();
});
</script>

<template>
  <aside
    v-if="visible"
    class="minimap-capsule"
    aria-label="小地图导航"
    data-testid="minimap-overlay"
  >
    <div class="minimap-viewport">
      <img
        v-if="thumbnailUrl"
        :src="thumbnailUrl"
        alt="全图缩略图"
        class="minimap-thumb"
        draggable="false"
      />
      <canvas
        ref="canvasRef"
        class="minimap-canvas"
        width="192"
        height="144"
        data-testid="minimap-canvas"
        @pointerdown="handlePointerDown"
        @pointermove="handlePointerMove"
        @pointerup="handlePointerEnd"
        @pointercancel="handlePointerEnd"
      ></canvas>
    </div>
  </aside>
</template>

<style scoped>
.minimap-capsule {
  position: fixed;
  right: 12px;
  bottom: 12px;
  z-index: 20;
  width: 192px;
  aspect-ratio: 4 / 3;
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-capsule);
  overflow: hidden;
}

.minimap-viewport {
  position: relative;
  width: 100%;
  height: 100%;
  background: var(--color-background);
}

.minimap-thumb {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: contain;
  pointer-events: none;
  user-select: none;
}

.minimap-canvas {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: block;
  cursor: crosshair;
  touch-action: none;
}

@media (max-width: 640px) {
  .minimap-capsule {
    width: 136px;
    right: 8px;
    bottom: 50px;
  }
}
</style>
