<script setup lang="ts">
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue: boolean;
    disabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    disabled: false,
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: boolean];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, onChange: _oc, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleChange(ev: Event): void {
  emit('update:modelValue', (ev.target as HTMLInputElement).checked);
}
</script>

<template>
  <input
    v-bind="forwardedAttrs"
    type="checkbox"
    role="switch"
    switch
    :checked="modelValue"
    :aria-checked="modelValue ? 'true' : 'false'"
    :disabled="disabled"
    :class="
      cn(
        'w-[18px] h-[18px] m-0 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @change="handleChange"
  />
</template>
