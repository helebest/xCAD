<script setup lang="ts">
import { cva, type VariantProps } from 'class-variance-authority';
import { computed, useAttrs, type PropType } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const buttonVariants = cva(
  [
    'inline-flex items-center justify-center gap-1.5 whitespace-nowrap shrink-0 cursor-pointer select-none',
    'rounded-sm text-control font-normal transition-colors duration-150 ease-out',
    'active:scale-[0.98] motion-reduce:transition-none motion-reduce:active:scale-100',
    'disabled:opacity-45 disabled:cursor-not-allowed disabled:pointer-events-none',
    'aria-[disabled=true]:opacity-45 aria-[disabled=true]:cursor-not-allowed',
  ],
  {
    variants: {
      variant: {
        ghost: [
          'border border-transparent bg-transparent text-foreground hover:bg-surface-hover',
        ],
        subtle: [
          'border border-transparent bg-transparent text-text-secondary hover:bg-surface-hover hover:text-foreground',
          'aria-[pressed=true]:text-foreground',
        ],
        capsule: [
          'border border-border bg-surface backdrop-blur-md text-foreground rounded-md shadow-capsule',
          'hover:bg-surface-hover',
        ],
        outline: [
          'border border-border bg-transparent text-foreground hover:bg-surface-hover',
        ],
        primary:
          'border border-accent bg-accent text-accent-foreground font-medium hover:opacity-90',
        danger:
          'border border-status-danger bg-transparent text-status-danger hover:bg-surface-hover',
        rail: [
          'flex-col gap-1 border border-transparent bg-transparent text-text-secondary text-meta',
          'hover:bg-surface-hover hover:text-foreground',
        ],
      },
      activeTone: {
        accent: '',
        focus: '',
        neutral: '',
      },
      size: {
        sm: 'min-w-7 min-h-7 px-2 py-1 text-meta',
        md: 'min-w-7 min-h-7 px-2.5 py-1 text-control',
        lg: 'min-w-8 min-h-8 px-3.5 py-1.5 text-control',
        icon: 'min-w-7 min-h-7 p-0',
        rail: 'w-[60px] min-h-[48px] px-1 py-1.5 max-[640px]:w-[56px] max-[640px]:min-h-[44px]',
      },
    },
    compoundVariants: [
      {
        variant: 'ghost',
        activeTone: 'accent',
        class: [
          'aria-[pressed=true]:bg-accent aria-[pressed=true]:text-accent-foreground aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-accent data-[state=on]:text-accent-foreground data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'ghost',
        activeTone: 'focus',
        class: [
          'aria-[pressed=true]:bg-focus-accent-surface aria-[pressed=true]:border-focus-accent-border aria-[pressed=true]:text-focus-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-focus-accent-surface data-[state=on]:border-focus-accent-border data-[state=on]:text-focus-accent data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'ghost',
        activeTone: 'neutral',
        class: [
          'text-text-secondary hover:text-foreground',
          'aria-[pressed=true]:bg-surface-container aria-[pressed=true]:text-foreground aria-[pressed=true]:font-medium',
          'aria-[selected=true]:bg-surface-container aria-[selected=true]:text-foreground aria-[selected=true]:font-medium',
          'data-[state=on]:bg-surface-container data-[state=on]:text-foreground data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'outline',
        activeTone: 'accent',
        class: [
          'aria-[pressed=true]:bg-accent aria-[pressed=true]:text-accent-foreground aria-[pressed=true]:border-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-accent data-[state=on]:text-accent-foreground data-[state=on]:border-accent data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'outline',
        activeTone: 'focus',
        class: [
          'aria-[pressed=true]:bg-focus-accent-surface aria-[pressed=true]:border-focus-accent-border aria-[pressed=true]:text-focus-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-focus-accent-surface data-[state=on]:border-focus-accent-border data-[state=on]:text-focus-accent data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'outline',
        activeTone: 'neutral',
        class: [
          'border-border bg-surface text-text-secondary hover:bg-surface-container hover:text-foreground',
          'aria-[pressed=true]:border-outline aria-[pressed=true]:bg-surface-container aria-[pressed=true]:text-foreground aria-[pressed=true]:font-medium',
          'aria-[selected=true]:border-outline aria-[selected=true]:bg-surface-container aria-[selected=true]:text-foreground aria-[selected=true]:font-medium',
          'data-[state=on]:border-outline data-[state=on]:bg-surface-container data-[state=on]:text-foreground data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'capsule',
        activeTone: 'accent',
        class: [
          'aria-[pressed=true]:bg-accent aria-[pressed=true]:text-accent-foreground aria-[pressed=true]:border-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-accent data-[state=on]:text-accent-foreground data-[state=on]:border-accent data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'capsule',
        activeTone: 'focus',
        class: [
          'aria-[pressed=true]:bg-focus-accent-surface aria-[pressed=true]:border-focus-accent-border aria-[pressed=true]:text-focus-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-focus-accent-surface data-[state=on]:border-focus-accent-border data-[state=on]:text-focus-accent data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'capsule',
        activeTone: 'neutral',
        class: [
          'aria-[pressed=true]:border-outline aria-[pressed=true]:bg-surface-container aria-[pressed=true]:text-foreground aria-[pressed=true]:font-medium',
          'aria-[selected=true]:border-outline aria-[selected=true]:bg-surface-container aria-[selected=true]:text-foreground aria-[selected=true]:font-medium',
          'data-[state=on]:border-outline data-[state=on]:bg-surface-container data-[state=on]:text-foreground data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'rail',
        activeTone: 'accent',
        class: [
          'aria-[pressed=true]:bg-accent aria-[pressed=true]:text-accent-foreground aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-accent data-[state=on]:text-accent-foreground data-[state=on]:font-medium',
        ],
      },
      {
        variant: 'rail',
        activeTone: 'focus',
        class: [
          'aria-[pressed=true]:bg-focus-accent-surface aria-[pressed=true]:border-focus-accent-border aria-[pressed=true]:text-focus-accent aria-[pressed=true]:font-medium',
          'data-[state=on]:bg-focus-accent-surface data-[state=on]:border-focus-accent-border data-[state=on]:text-focus-accent data-[state=on]:font-medium',
        ],
      },
    ],
    defaultVariants: {
      variant: 'ghost',
      activeTone: 'accent',
      size: 'md',
    },
  },
);

export type ButtonVariants = VariantProps<typeof buttonVariants>;

const props = defineProps({
  variant: {
    type: String as PropType<NonNullable<ButtonVariants['variant']>>,
    default: 'ghost',
  },
  activeTone: {
    type: String as PropType<NonNullable<ButtonVariants['activeTone']>>,
    default: 'accent',
  },
  size: {
    type: String as PropType<NonNullable<ButtonVariants['size']>>,
    default: 'md',
  },
  type: {
    type: String as PropType<'button' | 'submit' | 'reset'>,
    default: 'button',
  },
  pressed: {
    type: Boolean as PropType<boolean | undefined>,
    default: undefined,
  },
  disabled: {
    type: Boolean,
    default: false,
  },
  ariaDisabled: {
    type: Boolean,
    default: false,
  },
  class: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
});

const emit = defineEmits<{
  click: [ev: MouseEvent];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, onClick: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleClick(ev: MouseEvent): void {
  if (props.ariaDisabled || props.disabled) {
    ev.preventDefault();
    ev.stopImmediatePropagation();
    return;
  }
  emit('click', ev);
}
</script>

<template>
  <button
    v-bind="forwardedAttrs"
    :type="props.type"
    :disabled="props.disabled || undefined"
    :aria-disabled="props.ariaDisabled ? 'true' : undefined"
    :aria-pressed="props.pressed !== undefined ? (props.pressed ? 'true' : 'false') : undefined"
    :data-state="props.pressed !== undefined ? (props.pressed ? 'on' : 'off') : undefined"
    :data-active-tone="props.activeTone === 'accent' ? undefined : props.activeTone"
    :class="cn(buttonVariants({ variant: props.variant, activeTone: props.activeTone, size: props.size }), props.class, attrs.class as string | undefined)"
    @click="handleClick"
  >
    <slot />
  </button>
</template>
