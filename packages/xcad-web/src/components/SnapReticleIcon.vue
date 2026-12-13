<script setup lang="ts">
import type { SnapKindName } from '@xcad/sdk';

defineProps<{
  kind: SnapKindName | 'tangent';
}>();
</script>

<template>
  <svg
    viewBox="0 0 16 16"
    fill="none"
    stroke="currentColor"
    stroke-width="1.5"
    stroke-linecap="square"
    stroke-linejoin="miter"
    class="w-[14px] h-[14px] shrink-0"
    aria-hidden="true"
    :data-snap-reticle-icon="kind"
  >
    <rect v-if="kind === 'endpoint'" x="2.5" y="2.5" width="11" height="11" />
    <polygon v-else-if="kind === 'midpoint'" points="8,2 14,13.5 2,13.5" />
    <path v-else-if="kind === 'intersection'" d="M2.5 2.5L13.5 13.5M13.5 2.5L2.5 13.5" />
    <path v-else-if="kind === 'perpendicular'" d="M2.5 2.5V13.5H13.5M2.5 8H8V13.5" />
    <template v-else-if="kind === 'center'">
      <circle cx="8" cy="8" r="5.5" />
      <circle cx="8" cy="8" r="1.25" fill="currentColor" stroke="none" />
    </template>
    <polygon v-else-if="kind === 'quadrant'" points="8,1.75 14.25,8 8,14.25 1.75,8" />
    <polygon v-else-if="kind === 'nearest'" points="2.5,2.5 13.5,2.5 2.5,13.5 13.5,13.5" />
    <template v-else-if="kind === 'tangent'">
      <circle cx="8" cy="9.5" r="4.25" />
      <line x1="2.25" y1="3.5" x2="13.75" y2="3.5" />
    </template>
  </svg>
</template>
