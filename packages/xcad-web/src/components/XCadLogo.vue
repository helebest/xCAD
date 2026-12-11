<script setup lang="ts">
import { computed } from 'vue';

export type XCadLogoVariant = 'icon' | 'wordmark' | 'horizontal' | 'stacked';

const props = withDefaults(
  defineProps<{
    variant?: XCadLogoVariant;
    size?: number | undefined;
  }>(),
  {
    variant: 'horizontal',
  },
);

const effectiveSize = computed<number>(() => {
  if (props.size !== undefined && Number.isFinite(props.size) && props.size > 0) {
    return props.size;
  }
  if (props.variant === 'stacked') return 64;
  if (props.variant === 'wordmark') return 18;
  return 24;
});

const isCompact = computed<boolean>(() => effectiveSize.value <= 24);
const showIcon = computed<boolean>(() => props.variant !== 'wordmark');
const showWordmark = computed<boolean>(() => props.variant !== 'icon');

const wordmarkHeightPx = computed<number>(() => {
  if (props.variant === 'wordmark') {
    return Math.max(18, Math.round(effectiveSize.value));
  }
  if (props.variant === 'stacked') {
    return Math.max(18, Math.round(effectiveSize.value * 0.36));
  }
  return Math.max(18, Math.round(effectiveSize.value * 0.78));
});

const wordmarkWidthPx = computed<number>(() => Math.round((wordmarkHeightPx.value * 176) / 52));
</script>

<template>
  <span
    :class="
      variant === 'stacked'
        ? 'inline-flex flex-col items-center justify-center gap-2 shrink-0 select-none'
        : 'inline-flex items-center gap-2 shrink-0 select-none'
    "
    :data-variant="variant"
    :data-compact="isCompact ? 'true' : 'false'"
    data-testid="xcad-logo"
    role="img"
    aria-label="xCAD"
  >
    <!-- Precision crosshair geometric X monogram -->
    <svg
      v-if="showIcon"
      :viewBox="isCompact ? '160 110 192 192' : '140 90 232 232'"
      :width="effectiveSize"
      :height="effectiveSize"
      :style="{ width: `${effectiveSize}px`, height: `${effectiveSize}px` }"
      class="shrink-0"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      data-testid="xcad-logo-icon"
      aria-hidden="true"
    >
      <!-- Full drafting construction geometry (> 24px only) -->
      <template v-if="!isCompact">
        <path
          d="M154 116 H358 M154 296 H358 M166 104 V308 M346 104 V308 M146 206 H366 M256 96 V316 M156 106 L356 306 M356 106 L156 306"
          stroke="var(--color-text-secondary)"
          stroke-opacity="0.35"
          stroke-width="1"
          data-testid="xcad-logo-construction-lines"
        />
        <path
          d="M256 106 V126 M246 116 H266 M256 286 V306 M246 296 H266 M156 206 H176 M166 196 V216 M336 206 H356 M346 196 V216 M174 124 L236 186 M338 124 L276 186 M174 288 L236 226 M338 288 L276 226 M278 206 A22 22 0 1 0 234 206 A22 22 0 1 0 278 206 M269 206 A13 13 0 1 0 243 206 A13 13 0 1 0 269 206"
          stroke="var(--color-text-secondary)"
          stroke-opacity="0.55"
          stroke-width="1.2"
        />
        <path
          d="M210 124 L256 170 L302 124 L338 124 L338 160 L292 206 L338 252 L338 288 L302 288 L256 242 L210 288 L174 288 L174 252 L220 206 L174 160 L174 124 Z"
          stroke="var(--color-foreground)"
          stroke-width="2.75"
          stroke-linejoin="miter"
        />
        <path
          d="M256 170 L292 206 L256 242 L220 206 Z M256 177 V191 M256 221 V235 M227 206 H241 M271 206 H285"
          stroke="var(--color-foreground)"
          stroke-width="1.6"
          fill="var(--color-background)"
          fill-opacity="0.88"
        />
        <circle
          cx="256"
          cy="206"
          r="6.5"
          fill="var(--color-focus-accent)"
          data-testid="xcad-logo-snap-vertex"
        />
      </template>

      <!-- Compact <= 24px optical simplification: crisp X + amber snap vertex only -->
      <template v-else>
        <path
          d="M210 124 L256 170 L302 124 L338 124 L338 160 L292 206 L338 252 L338 288 L302 288 L256 242 L210 288 L174 288 L174 252 L220 206 L174 160 L174 124 Z"
          stroke="var(--color-foreground)"
          stroke-width="8"
          stroke-linejoin="miter"
        />
        <circle
          cx="256"
          cy="206"
          r="16"
          fill="var(--color-focus-accent)"
          data-testid="xcad-logo-snap-vertex"
        />
      </template>
    </svg>

    <!-- 45-degree chamfered geometric xCAD wordmark -->
    <svg
      v-if="showWordmark"
      viewBox="168 346 176 52"
      :width="wordmarkWidthPx"
      :height="wordmarkHeightPx"
      :style="{ height: `${wordmarkHeightPx}px`, width: 'auto' }"
      class="shrink-0"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      data-testid="xcad-logo-wordmark"
      aria-hidden="true"
    >
      <path
        fill="var(--color-focus-accent)"
        d="M174 361 H182.5 L203 392 H194.5 Z M194.5 361 H203 L182.5 392 H174 Z"
      />
      <path
        fill="var(--color-foreground)"
        d="M247 352 H222 L213 361 V383 L222 392 H247 V385 H225 L220 380 V364 L225 359 H247 Z M257 392 L271.5 352 H280.5 L295 392 H287.5 L276 360 L264.5 392 Z M266.5 377 H285.5 V383.5 H266.5 Z M304 352 H329 L338 361 V383 L329 392 H304 Z M311 359 V385 H326 L331 380 V364 L326 359 Z"
        fill-rule="evenodd"
      />
    </svg>
  </span>
</template>
