<script setup lang="ts">
import { computed, ref, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue?: string | number;
    type?: string;
    numeric?: boolean;
    disabled?: boolean;
    class?: string | undefined;
  }>(),
  {
    modelValue: '',
    type: 'text',
    numeric: false,
    disabled: false,
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: string];
  keydown: [ev: KeyboardEvent];
}>();

const inputElRef = ref<HTMLInputElement | null>(null);
const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, onInput: _oi, onKeydown: _ok, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

function handleInput(ev: Event): void {
  emit('update:modelValue', (ev.target as HTMLInputElement).value);
}

defineExpose({
  focus: () => inputElRef.value?.focus(),
  select: () => inputElRef.value?.select(),
  el: inputElRef,
});
</script>

<template>
  <input
    ref="inputElRef"
    v-bind="forwardedAttrs"
    :type="type"
    :value="modelValue"
    :disabled="disabled"
    :class="
      cn(
        'flex-1 min-w-0 min-h-[30px] px-2 py-1 border border-border rounded-sm',
        'bg-background text-foreground text-control placeholder:text-text-secondary',
        'transition-colors duration-150 ease-out focus:outline-none focus:border-focus-accent-border disabled:opacity-50 disabled:cursor-not-allowed',
        numeric && 'font-mono tabular-nums',
        props.class,
        attrs.class as string | undefined,
      )
    "
    @input="handleInput"
    @keydown="emit('keydown', $event)"
  />
</template>
