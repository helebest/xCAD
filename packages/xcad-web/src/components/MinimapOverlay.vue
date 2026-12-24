<script setup lang="ts">
import { CadCamera, type BackgroundTheme } from '@xcad/sdk';
import { computed, onMounted, ref, watch } from 'vue';
import { readSemanticTokenColor } from '../search-highlight';

const MINIMAP_WIDTH = 192;
const MINIMAP_HEIGHT = 144;

const props = withDefaults(
  defineProps<{
    visible: boolean;
    thumbnailUrl: string | null;
    sceneExtents: readonly [number, number, number, number] | null;
    cameraViewBounds: readonly [number, number, number, number] | null;
    theme: BackgroundTheme;
    viewRotationDeg?: number;
  }>(),
  {
    viewRotationDeg: 0,
  },
);

const emit = defineEmits<{
  navigate: [worldX: number, worldY: number];
}>();

const canvasRef = ref<HTMLCanvasElement | null>(null);
let isDragging = false;
let activePointerId: number | null = null;

const normalizedRotationDeg = computed(() => {
  const raw = Number.isFinite(props.viewRotationDeg) ? props.viewRotationDeg : 0;
  return ((raw % 360) + 360) % 360;
});

const thumbnailTransformStyle = computed<Record<string, string> | undefined>(() => {
  const deg = normalizedRotationDeg.value;
  if (deg === 0) return undefined;
  let scaleRatio = 1;
  if (deg === 90 || deg === 270) {
    if (props.sceneExtents) {
      const cam0 = new CadCamera();
      cam0.setViewport(MINIMAP_WIDTH, MINIMAP_HEIGHT, 1);
      cam0.fitExtents(props.sceneExtents, 0.06);
      const camRot = new CadCamera();
      camRot.setViewport(MINIMAP_WIDTH, MINIMAP_HEIGHT, 1);
      camRot.setRotationRad((deg * Math.PI) / 180);
      camRot.fitExtents(props.sceneExtents, 0.06);
      if (cam0.scale > 0 && Number.isFinite(camRot.scale / cam0.scale)) {
        scaleRatio = camRot.scale / cam0.scale;
      }
    } else {
      scaleRatio = MINIMAP_HEIGHT / MINIMAP_WIDTH;
    }
  }
  return {
    transform: `rotate(${-deg}deg) scale(${scaleRatio.toFixed(6)})`,
  };
});

function buildMinimapCamera(width: number, height: number): CadCamera | null {
  if (!props.sceneExtents) return null;
  const cam = new CadCamera();
  cam.setViewport(Math.max(1, width), Math.max(1, height), 1);
  cam.setRotationRad((normalizedRotationDeg.value * Math.PI) / 180);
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
  const corners: Array<[number, number]> = [
    thumbCam.worldToScreen(vMinX, vMinY),
    thumbCam.worldToScreen(vMaxX, vMinY),
    thumbCam.worldToScreen(vMaxX, vMaxY),
    thumbCam.worldToScreen(vMinX, vMaxY),
  ];
  const xs = corners.map((c) => c[0]);
  const ys = corners.map((c) => c[1]);

  const minX = Math.max(1, Math.min(cssW - 1, Math.min(...xs)));
  const maxX = Math.max(1, Math.min(cssW - 1, Math.max(...xs)));
  const minY = Math.max(1, Math.min(cssH - 1, Math.min(...ys)));
  const maxY = Math.max(1, Math.min(cssH - 1, Math.max(...ys)));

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
  () => [
    props.visible,
    props.sceneExtents,
    props.cameraViewBounds,
    props.theme,
    props.thumbnailUrl,
    normalizedRotationDeg.value,
  ],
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
    class="fixed right-3 bottom-3 z-20 w-[192px] aspect-[4/3] bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule overflow-hidden min-[640px]:max-[1280px]:bottom-[58px] min-[640px]:max-[1280px]:[@media(pointer:coarse)]:bottom-[66px] min-[640px]:max-[900px]:w-[160px] max-[640px]:w-[136px] max-[640px]:right-2 max-[640px]:bottom-[50px] max-[640px]:[@media(pointer:coarse)]:bottom-[58px]"
    aria-label="小地图导航"
    data-testid="minimap-overlay"
  >
    <div class="relative w-full h-full bg-background">
      <img
        v-if="thumbnailUrl"
        :src="thumbnailUrl"
        alt="全图缩略图"
        :style="thumbnailTransformStyle"
        class="absolute inset-0 w-full h-full object-contain pointer-events-none select-none"
        draggable="false"
      />
      <canvas
        ref="canvasRef"
        class="absolute inset-0 w-full h-full block cursor-crosshair touch-none"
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
