<script setup lang="ts">
import {
  computeUcsIconGeometry,
  type BackgroundTheme,
  type Point2D,
  type UcsIconGeometry,
} from '@xcad/sdk';
import { computed, onMounted, ref, watch } from 'vue';
import { readSemanticTokenColor } from '../search-highlight';

const HUD_CSS_WIDTH = 128;
const HUD_CSS_HEIGHT = 128;

const props = withDefaults(
  defineProps<{
    visible: boolean;
    isPaper: boolean;
    rotationRad?: number;
    theme: BackgroundTheme;
  }>(),
  {
    rotationRad: 0,
  },
);

const canvasRef = ref<HTMLCanvasElement | null>(null);

const geometry = computed<UcsIconGeometry | null>(() => {
  if (!props.visible) return null;
  return computeUcsIconGeometry({
    isPaper: props.isPaper,
    rotationRad: props.rotationRad,
    widthPx: HUD_CSS_WIDTH,
    heightPx: HUD_CSS_HEIGHT,
  });
});

const rotationDegAttr = computed(() =>
  String(Math.round(((props.rotationRad ?? 0) * 180) / Math.PI)),
);
const colorTokenAttr = computed(() =>
  props.isPaper ? '--color-markup-blue' : '--color-text-secondary',
);

function traceClosedPolygon(ctx: CanvasRenderingContext2D, pts: readonly Point2D[]): void {
  if (pts.length === 0) return;
  ctx.moveTo(pts[0]![0], pts[0]![1]);
  for (let i = 1; i < pts.length; i += 1) {
    ctx.lineTo(pts[i]![0], pts[i]![1]);
  }
  ctx.closePath();
}

function drawUcsIcon(): void {
  const canvas = canvasRef.value;
  const geom = geometry.value;
  if (!canvas || !geom) return;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
  const pxW = Math.round(HUD_CSS_WIDTH * dpr);
  const pxH = Math.round(HUD_CSS_HEIGHT * dpr);
  if (canvas.width !== pxW) canvas.width = pxW;
  if (canvas.height !== pxH) canvas.height = pxH;

  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, pxW, pxH);
  ctx.scale(dpr, dpr);
  ctx.lineCap = 'round';
  ctx.lineJoin = 'miter';

  if (geom.kind === 'paper') {
    const paperColor = readSemanticTokenColor('--color-markup-blue');

    // Subtle translucent blueprint fill between outer and inner 30°-60°-90° triangles.
    ctx.beginPath();
    traceClosedPolygon(ctx, geom.outerTriangle);
    traceClosedPolygon(ctx, geom.innerTriangle);
    ctx.fillStyle = paperColor;
    ctx.globalAlpha = 0.14;
    ctx.fill('evenodd');

    // Crisp outer triangle, inner cutout, and 6x6 corner square.
    ctx.globalAlpha = 0.96;
    ctx.strokeStyle = paperColor;
    ctx.lineWidth = 1.35;
    ctx.beginPath();
    traceClosedPolygon(ctx, geom.outerTriangle);
    traceClosedPolygon(ctx, geom.innerTriangle);
    traceClosedPolygon(ctx, geom.cornerSquare);
    ctx.stroke();
  } else {
    const axisColor = readSemanticTokenColor('--color-text-secondary');
    const labelColor = readSemanticTokenColor('--color-foreground');
    const monoFont = readSemanticTokenColor('--font-mono');

    ctx.strokeStyle = axisColor;
    ctx.lineWidth = 1.35;
    ctx.globalAlpha = 0.96;

    // 7x7 origin square + +X / +Y arms + 6x3 arrowheads.
    ctx.beginPath();
    traceClosedPolygon(ctx, geom.originSquare);
    for (const axis of [geom.xAxis, geom.yAxis]) {
      ctx.moveTo(axis.start[0], axis.start[1]);
      ctx.lineTo(axis.tip[0], axis.tip[1]);
      ctx.moveTo(axis.arrowLeft[0], axis.arrowLeft[1]);
      ctx.lineTo(axis.tip[0], axis.tip[1]);
      ctx.lineTo(axis.arrowRight[0], axis.arrowRight[1]);
    }
    ctx.stroke();

    // Upright horizontal 'X' and 'Y' axis labels (never rotated upside-down).
    ctx.fillStyle = labelColor;
    ctx.font = `500 11px ${monoFont}`;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText(geom.xAxis.label, geom.xAxis.labelPos[0], geom.xAxis.labelPos[1]);
    ctx.fillText(geom.yAxis.label, geom.yAxis.labelPos[0], geom.yAxis.labelPos[1]);
  }

  ctx.restore();
}

onMounted(() => {
  drawUcsIcon();
});

watch(
  () => [props.visible, props.isPaper, props.rotationRad, props.theme],
  () => {
    drawUcsIcon();
  },
  { flush: 'post' },
);
</script>

<template>
  <div
    v-if="visible && geometry"
    class="fixed bottom-3 left-[84px] z-10 pointer-events-none select-none min-[640px]:max-[1280px]:bottom-[58px] min-[640px]:max-[1280px]:[@media(pointer:coarse)]:bottom-[66px] max-[640px]:left-[68px] max-[640px]:bottom-14 max-[640px]:[@media(pointer:coarse)]:bottom-[58px]"
    :style="{ width: `${HUD_CSS_WIDTH}px`, height: `${HUD_CSS_HEIGHT}px` }"
    aria-hidden="true"
    data-testid="ucs-icon-overlay"
    :data-space="geometry.kind"
    :data-rotation-deg="rotationDegAttr"
    :data-color-token="colorTokenAttr"
    :data-origin-x="geometry.origin[0].toFixed(2)"
    :data-origin-y="geometry.origin[1].toFixed(2)"
    :data-x-tip-x="geometry.kind === 'model' ? geometry.xAxis.tip[0].toFixed(2) : undefined"
    :data-x-tip-y="geometry.kind === 'model' ? geometry.xAxis.tip[1].toFixed(2) : undefined"
    :data-y-tip-x="geometry.kind === 'model' ? geometry.yAxis.tip[0].toFixed(2) : undefined"
    :data-y-tip-y="geometry.kind === 'model' ? geometry.yAxis.tip[1].toFixed(2) : undefined"
  >
    <canvas
      ref="canvasRef"
      class="block w-full h-full pointer-events-none"
      data-testid="ucs-icon-canvas"
    />
  </div>
</template>
