<script setup lang="ts">
import { TabsContent as RekaTabsContent } from 'reka-ui';
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';

defineOptions({ inheritAttrs: false });

const props = defineProps<{
  value: string;
  class?: string;
}>();

const attrs = useAttrs();
const forwardedAttrs = computed(() => {
  const { class: _c, ...rest } = attrs as Record<string, unknown>;
  return rest;
});
</script>

<template>
  <RekaTabsContent
    v-bind="forwardedAttrs"
    :value="value"
    :class="cn('min-h-0 outline-none', props.class, attrs.class as string | undefined)"
  >
    <slot />
  </RekaTabsContent>
</template>
