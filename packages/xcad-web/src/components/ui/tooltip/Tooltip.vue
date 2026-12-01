<script setup lang="ts">
import {
  TooltipContent,
  TooltipPortal,
  TooltipProvider,
  TooltipRoot,
  TooltipTrigger,
} from 'reka-ui';
import { computed } from 'vue';
import { cn } from '../../../lib/utils';

const props = withDefaults(
  defineProps<{
    text: string;
    open?: boolean | undefined;
    side?: 'top' | 'right' | 'bottom' | 'left';
    sideOffset?: number;
    collisionPadding?: number;
    delayDuration?: number;
    contentClass?: string | undefined;
  }>(),
  {
    side: 'bottom',
    sideOffset: 6,
    collisionPadding: 12,
    delayDuration: 250,
  },
);

const rootProps = computed(() => (props.open !== undefined ? { open: props.open } : {}));
</script>

<template>
  <TooltipProvider :delay-duration="props.delayDuration">
    <TooltipRoot v-bind="rootProps">
      <TooltipTrigger as-child>
        <slot />
      </TooltipTrigger>
      <TooltipPortal :disabled="true" :force-mount="true">
        <TooltipContent
          :side="props.side"
          :side-offset="props.sideOffset"
          :collision-padding="props.collisionPadding"
          :class="
            cn(
              'z-50 px-2 py-1 bg-surface-elevated border border-border rounded-sm shadow-capsule',
              'text-meta text-foreground whitespace-nowrap select-none pointer-events-none',
              contentClass,
            )
          "
        >
          {{ text }}
        </TooltipContent>
      </TooltipPortal>
    </TooltipRoot>
  </TooltipProvider>
</template>
