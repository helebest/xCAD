<script setup lang="ts">
import { computed, provide, ref } from 'vue';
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

const rootRef = ref<HTMLElement | null>(null);
const registeredItems = ref<Array<{ value: string; disabled: boolean }>>([]);
const currentValue = computed(() => props.modelValue);

const tabbableValue = computed<string | null>(() => {
  const enabled = registeredItems.value.filter((item) => !item.disabled);
  if (enabled.length === 0) return null;
  const active = enabled.find((item) => item.value === props.modelValue);
  return active ? active.value : enabled[0]!.value;
});

function registerItem(value: string, disabled: boolean): void {
  const idx = registeredItems.value.findIndex((item) => item.value === value);
  if (idx >= 0) {
    registeredItems.value[idx] = { value, disabled };
  } else {
    registeredItems.value.push({ value, disabled });
  }
}

function unregisterItem(value: string): void {
  const idx = registeredItems.value.findIndex((item) => item.value === value);
  if (idx >= 0) {
    registeredItems.value.splice(idx, 1);
  }
}

function handleKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  const root = rootRef.value;
  if (!root) return;
  const radios = Array.from(
    root.querySelectorAll<HTMLButtonElement>('[role="radio"]:not([disabled])'),
  );
  if (radios.length === 0) return;

  const target = ev.target as HTMLElement | null;
  const currentIdx = target ? radios.indexOf(target as HTMLButtonElement) : -1;
  if (currentIdx < 0) return;

  let nextIdx: number | null = null;
  if (ev.key === 'ArrowRight' || ev.key === 'ArrowDown') {
    nextIdx = (currentIdx + 1) % radios.length;
  } else if (ev.key === 'ArrowLeft' || ev.key === 'ArrowUp') {
    nextIdx = (currentIdx - 1 + radios.length) % radios.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = radios.length - 1;
  }

  if (nextIdx === null) return;
  ev.preventDefault();
  const nextEl = radios[nextIdx];
  if (!nextEl) return;
  const nextVal = nextEl.dataset.value;
  if (typeof nextVal === 'string') {
    emit('update:modelValue', nextVal);
  }
  nextEl.focus({ preventScroll: true });
}

provide(TOGGLE_GROUP_KEY, {
  modelValue: currentValue,
  tabbableValue,
  registerItem,
  unregisterItem,
  select: (val: string) => {
    emit('update:modelValue', val);
  },
});
</script>

<template>
  <div
    ref="rootRef"
    role="radiogroup"
    :aria-label="label"
    :class="
      cn(
        'inline-flex items-center gap-0.5 p-0.5 border border-border rounded-sm',
        props.class,
      )
    "
    @keydown="handleKeyDown"
  >
    <slot />
  </div>
</template>
