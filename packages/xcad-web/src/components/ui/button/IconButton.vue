<script setup lang="ts">
import { useAttrs, type PropType } from 'vue';
import { cn } from '../../../lib/utils';
import Button, { type ButtonVariants } from './Button.vue';

defineOptions({ inheritAttrs: false });

const props = defineProps({
  label: {
    type: String,
    required: true,
  },
  title: {
    type: String as PropType<string | undefined>,
    default: undefined,
  },
  variant: {
    type: String as PropType<NonNullable<ButtonVariants['variant']>>,
    default: 'subtle',
  },
  size: {
    type: String as PropType<NonNullable<ButtonVariants['size']>>,
    default: 'icon',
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
</script>

<template>
  <Button
    v-bind="attrs"
    :variant="props.variant"
    :size="props.size"
    :type="props.type"
    :pressed="props.pressed"
    :disabled="props.disabled"
    :aria-disabled="props.ariaDisabled"
    :aria-label="props.label"
    :title="props.title ?? props.label"
    :class="cn('min-w-7 min-h-7', props.class)"
    @click="emit('click', $event)"
  >
    <slot />
  </Button>
</template>
