<script setup lang="ts">
import { TabsRoot } from 'reka-ui';
import { computed, provide, ref, watch } from 'vue';
import { cn } from '../../../lib/utils';
import { TABS_SELECT_KEY } from './context';

const props = withDefaults(
  defineProps<{
    modelValue?: string | undefined;
    defaultValue?: string | undefined;
    orientation?: 'horizontal' | 'vertical';
    class?: string | undefined;
  }>(),
  {
    orientation: 'horizontal',
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: string];
}>();

const localValue = ref<string>(props.modelValue ?? props.defaultValue ?? '');

watch(
  () => props.modelValue,
  (next) => {
    if (next !== undefined) {
      localValue.value = next;
    }
  },
);

const activeValue = computed(() => props.modelValue ?? localValue.value);

function handleUpdate(val: string | number): void {
  const next = String(val);
  if (next === activeValue.value) return;
  localValue.value = next;
  emit('update:modelValue', next);
}

provide(TABS_SELECT_KEY, {
  select: handleUpdate,
});
</script>

<template>
  <TabsRoot
    :model-value="activeValue"
    :orientation="props.orientation"
    :class="cn('flex flex-col min-h-0', props.class)"
    @update:model-value="handleUpdate"
  >
    <slot />
  </TabsRoot>
</template>
