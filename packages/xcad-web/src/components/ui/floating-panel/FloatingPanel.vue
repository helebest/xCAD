<script setup lang="ts">
import { RiCloseLine } from '@remixicon/vue';
import { computed, useAttrs } from 'vue';
import { cn } from '../../../lib/utils';
import IconButton from '../button/IconButton.vue';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    open: boolean;
    title: string;
    titleId: string;
    closeLabel?: string;
    closeTestId?: string | undefined;
    placement?: 'top-right' | 'top-left' | 'left-rail';
    class?: string | undefined;
  }>(),
  {
    closeLabel: '关闭面板',
    placement: 'top-right',
  },
);

const emit = defineEmits<{
  close: [];
}>();

const attrs = useAttrs();

const forwardedAttrs = computed(() => {
  const { class: _c, ...rest } = attrs as Record<string, unknown>;
  return rest;
});
</script>

<template>
  <aside
    v-if="open"
    v-bind="forwardedAttrs"
    :aria-labelledby="titleId"
    :class="
      cn(
        'fixed z-30 flex flex-col overflow-hidden',
        'max-w-[300px] w-[min(300px,calc(100vw-24px))]',
        'bg-surface-elevated backdrop-blur-md border border-border rounded-lg shadow-window',
        placement === 'left-rail'
          ? 'left-[90px] top-[max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,calc(50dvh-218px)))] max-h-[min(440px,calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px))] max-[640px]:left-[78px] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-[640px]:max-w-[calc(100vw-90px)] max-[640px]:w-[min(300px,calc(100vw-90px))] max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-76px)]'
          : placement === 'top-right'
            ? 'top-[var(--xcad-topbar-offset,60px)] max-[860px]:top-[var(--xcad-topbar-offset,104px)] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-h-[min(440px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))] right-3 max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(300px,calc(100vw-88px))]'
            : 'top-[var(--xcad-topbar-offset,60px)] max-[860px]:top-[var(--xcad-topbar-offset,104px)] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-h-[min(440px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))] left-[90px] max-[640px]:left-[78px] max-[640px]:max-w-[calc(100vw-90px)] max-[640px]:w-[min(300px,calc(100vw-90px))]',
        props.class,
        attrs.class as string | undefined,
      )
    "
  >
    <div class="flex items-center justify-between gap-2 px-3 py-2.5 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <slot name="icon" />
        <h2 :id="titleId" class="m-0 text-section font-medium text-foreground truncate">
          {{ title }}
        </h2>
        <slot name="title-meta" />
      </div>
      <div class="flex items-center gap-1 shrink-0">
        <slot name="actions" />
        <IconButton
          :label="props.closeLabel"
          :data-testid="props.closeTestId"
          @click="emit('close')"
        >
          <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
    </div>

    <slot />
  </aside>
</template>
