<script setup lang="ts">
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../../lib/utils';

const badgeVariants = cva(
  'inline-flex items-center gap-1 rounded-sm text-meta font-normal whitespace-nowrap shrink-0',
  {
    variants: {
      variant: {
        neutral: 'text-text-secondary',
        subtle: 'px-1.5 py-0.5 bg-surface-hover text-foreground border border-border',
        accent: 'px-1.5 py-0.5 bg-accent text-accent-foreground font-medium',
        success: 'px-1.5 py-0.5 border border-status-success text-status-success',
        warning: 'px-1.5 py-0.5 border border-status-warning text-status-warning',
        danger: 'px-1.5 py-0.5 border border-status-danger text-status-danger',
      },
    },
    defaultVariants: {
      variant: 'neutral',
    },
  },
);

export type BadgeVariants = VariantProps<typeof badgeVariants>;

const props = withDefaults(
  defineProps<{
    variant?: BadgeVariants['variant'];
    mono?: boolean;
    class?: string | undefined;
  }>(),
  {
    variant: 'neutral',
    mono: false,
  },
);
</script>

<template>
  <span :class="cn(badgeVariants({ variant }), mono && 'font-mono tabular-nums', props.class)">
    <slot />
  </span>
</template>
