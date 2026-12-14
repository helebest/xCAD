<script setup lang="ts">
import {
  TooltipContent,
  TooltipPortal,
  TooltipProvider,
  TooltipRoot,
  TooltipTrigger,
} from 'reka-ui';
import { computed, type PropType } from 'vue';
import { cn } from '../../../lib/utils';

const props = defineProps({
  text: {
    type: String,
    required: true,
  },
  open: {
    type: Boolean as PropType<boolean | undefined>,
    default: undefined,
  },
  side: {
    type: String as PropType<'top' | 'right' | 'bottom' | 'left'>,
    default: 'bottom',
  },
  sideOffset: {
    type: Number,
    default: 6,
  },
  collisionPadding: {
    type: Number,
    default: 12,
  },
  delayDuration: {
    type: Number,
    default: 250,
  },
  contentClass: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
  disabled: {
    type: Boolean,
    default: false,
  },
});

const rootProps = computed(() => (props.open !== undefined ? { open: props.open } : {}));
</script>

<template>
  <TooltipProvider :delay-duration="props.delayDuration">
    <TooltipRoot v-bind="rootProps">
      <TooltipTrigger as-child>
        <slot />
      </TooltipTrigger>
      <TooltipPortal v-if="!props.disabled" :disabled="true" :force-mount="true">
        <TooltipContent
          :side="props.side"
          :side-offset="props.sideOffset"
          :collision-padding="props.collisionPadding"
          :class="
            cn(
              'z-50 px-2 py-1 bg-surface-elevated border border-border rounded-sm shadow-capsule',
              'text-meta text-foreground whitespace-nowrap select-none pointer-events-none',
              props.contentClass,
            )
          "
        >
          {{ props.text }}
        </TooltipContent>
      </TooltipPortal>
    </TooltipRoot>
  </TooltipProvider>
</template>
