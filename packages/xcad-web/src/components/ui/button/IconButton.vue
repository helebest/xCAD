<script setup lang="ts">
import { useAttrs } from 'vue';
import { cn } from '../../../lib/utils';
import Button, { type ButtonVariants } from './Button.vue';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    label: string;
    title?: string | undefined;
    variant?: ButtonVariants['variant'];
    size?: ButtonVariants['size'];
    type?: 'button' | 'submit' | 'reset';
    pressed?: boolean | undefined;
    disabled?: boolean;
    ariaDisabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    variant: 'subtle',
    size: 'icon',
    type: 'button',
    disabled: false,
    ariaDisabled: false,
  },
);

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
