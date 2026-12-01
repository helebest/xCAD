<script setup lang="ts">
import { computed, provide } from 'vue';
import { cn } from '../../../lib/utils';
import { TOGGLE_GROUP_KEY } from './context';

const props = defineProps<{
  modelValue: string;
  label: string;
  class?: string | undefined;
}>();

const emit = defineEmits<{
  'update:modelValue': [value: string];
}>();

const currentValue = computed(() => props.modelValue);

provide(TOGGLE_GROUP_KEY, {
  modelValue: currentValue,
  select: (val: string) => {
    emit('update:modelValue', val);
  },
});
</script>

<template>
  <div
    role="group"
    :aria-label="label"
    :class="
      cn(
        'inline-flex items-center gap-0.5 p-0.5 border border-border rounded-sm',
        props.class,
      )
    "
  >
    <slot />
  </div>
</template>
