<script setup lang="ts">
import { RiCloseCircleLine } from '@remixicon/vue';
import { computed, ref, useAttrs, useSlots } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue?: string | number;
    type?: string;
    numeric?: boolean;
    disabled?: boolean;
    clearable?: boolean;
    clearLabel?: string;
    clearTestId?: string | undefined;
    class?: string | undefined;
  }>(),
  {
    modelValue: '',
    type: 'text',
    numeric: false,
    disabled: false,
    clearable: false,
    clearLabel: '清空输入',
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: string];
  keydown: [ev: KeyboardEvent];
  clear: [];
}>();

const inputElRef = ref<HTMLInputElement | null>(null);
const attrs = useAttrs();
const slots = useSlots();

const forwardedAttrs = computed(() => {
  const { class: _c, onInput: _oi, onKeydown: _ok, ...rest } = attrs as Record<string, unknown>;
  return rest;
});

const hasPrefix = computed(() => Boolean(slots.prefix));
const isWrapped = computed(() => props.clearable || hasPrefix.value);
const showClearButton = computed(
  () => props.clearable && !props.disabled && String(props.modelValue ?? '').length > 0,
);

const inputClasses = computed(() =>
  cn(
    'flex-1 min-w-0 min-h-[30px] px-2 py-1 border border-border rounded-sm',
    'bg-surface-container text-foreground text-control placeholder:text-text-muted',
    'transition-colors duration-150 ease-out focus:outline-none focus:border-focus-accent-border disabled:opacity-50 disabled:cursor-not-allowed',
    props.numeric && 'font-sans tabular-nums',
    isWrapped.value && 'w-full',
    hasPrefix.value && 'pl-7',
    showClearButton.value && 'pr-7',
    props.class,
    attrs.class as string | undefined,
  ),
);

function handleInput(ev: Event): void {
  emit('update:modelValue', (ev.target as HTMLInputElement).value);
}

function handleClear(): void {
  emit('update:modelValue', '');
  emit('clear');
  inputElRef.value?.focus();
}

defineExpose({
  focus: () => inputElRef.value?.focus(),
  select: () => inputElRef.value?.select(),
  el: inputElRef,
});
</script>

<template>
  <div v-if="isWrapped" class="flex-1 min-w-0 relative flex items-center">
    <span
      v-if="hasPrefix"
      class="pointer-events-none absolute left-2 inline-flex items-center text-text-muted"
      aria-hidden="true"
    >
      <slot name="prefix" />
    </span>
    <input
      ref="inputElRef"
      v-bind="forwardedAttrs"
      :type="type"
      :value="modelValue"
      :disabled="disabled"
      :class="inputClasses"
      @input="handleInput"
      @keydown="emit('keydown', $event)"
    />
    <button
      v-if="showClearButton"
      type="button"
      :aria-label="clearLabel"
      :data-testid="clearTestId"
      class="inline-flex items-center justify-center absolute right-1 w-6 h-6 rounded-sm border-0 bg-transparent text-text-muted hover:text-foreground cursor-pointer transition-colors duration-150 ease-out"
      @click="handleClear"
    >
      <RiCloseCircleLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
    </button>
  </div>
  <input
    v-else
    ref="inputElRef"
    v-bind="forwardedAttrs"
    :type="type"
    :value="modelValue"
    :disabled="disabled"
    :class="inputClasses"
    @input="handleInput"
    @keydown="emit('keydown', $event)"
  />
</template>
