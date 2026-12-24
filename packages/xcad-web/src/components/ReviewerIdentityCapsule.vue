<script setup lang="ts">
import { RiLogoutBoxRLine } from '@remixicon/vue';
import type { CollabConnectionState } from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { Badge } from './ui/badge';
import { Popover } from './ui/popover';

const HUD_RIGHT_GUTTER_PX = 12;
const DEFAULT_TOPBAR_OFFSET_PX = 60;

const props = withDefaults(
  defineProps<{
    open?: boolean | undefined;
    authMode: 'open' | 'bearer' | string;
    userName: string;
    avatarText?: string | null;
    roleLabel?: string | null;
    peerCount: number;
    connectionState: CollabConnectionState;
    inCollabRoom?: boolean;
    canSsoLogout?: boolean;
  }>(),
  {
    open: undefined,
    avatarText: null,
    roleLabel: null,
    inCollabRoom: false,
    canSsoLogout: false,
  },
);

const emit = defineEmits<{
  'update:open': [value: boolean];
  logout: [];
}>();

const internalOpen = ref(false);
const triggerBtnRef = ref<HTMLButtonElement | null>(null);
const computedTopbarOffset = ref(DEFAULT_TOPBAR_OFFSET_PX);
const computedSideOffset = ref(14);
const computedAlignOffset = ref(0);

let topbarObserver: ResizeObserver | null = null;

const isOpen = computed(() => (props.open !== undefined ? props.open : internalOpen.value));

watch(
  () => props.open,
  (next) => {
    if (next !== undefined) {
      internalOpen.value = next;
    }
  },
  { immediate: true },
);

const isBearerMode = computed(() => props.authMode === 'bearer');

const avatarDisplay = computed(() => {
  if (!isBearerMode.value) {
    const slotText = props.avatarText?.trim() ?? '';
    if (slotText.length > 0) return slotText;
  }
  return Array.from(props.userName.trim())[0]?.toUpperCase() || '演';
});

const trimmedRoleLabel = computed(() => {
  const raw = props.roleLabel?.trim() ?? '';
  return raw.length > 0 ? raw : null;
});

const showCollabSignal = computed(
  () =>
    props.inCollabRoom &&
    (props.connectionState === 'connected' ||
      props.connectionState === 'connecting' ||
      props.connectionState === 'reconnecting'),
);

const connectionDotClass = computed(() =>
  props.connectionState === 'connected' ? 'bg-status-success' : 'bg-status-warning',
);

const popoverConnectionBadgeText = computed(() => {
  if (props.connectionState === 'connected') return `${props.peerCount + 1} 在线`;
  return '重连中…';
});

const triggerAriaLabel = computed(() => {
  const labelSuffix =
    isBearerMode.value && trimmedRoleLabel.value ? `（${trimmedRoleLabel.value}）` : '';
  if (!showCollabSignal.value) {
    return `审图身份：${props.userName}${labelSuffix}`;
  }
  const roomStatus =
    props.connectionState === 'connected'
      ? `${props.peerCount + 1} 人在线`
      : '协同重连中';
  return `审图身份：${props.userName}${labelSuffix}，${roomStatus}`;
});

const collisionPadding = computed(() => ({
  top: computedTopbarOffset.value,
  right: HUD_RIGHT_GUTTER_PX,
  bottom: HUD_RIGHT_GUTTER_PX,
  left: HUD_RIGHT_GUTTER_PX,
}));

function syncHudOffsets(): void {
  if (typeof window === 'undefined' || typeof document === 'undefined') return;
  const rawTopbar = getComputedStyle(document.documentElement)
    .getPropertyValue('--xcad-topbar-offset')
    .trim();
  const parsedTopbar = Number.parseFloat(rawTopbar);
  const topbarOffset =
    Number.isFinite(parsedTopbar) && parsedTopbar > 0
      ? Math.round(parsedTopbar)
      : DEFAULT_TOPBAR_OFFSET_PX;
  computedTopbarOffset.value = topbarOffset;

  const btn = triggerBtnRef.value;
  if (!btn) return;
  const rect = btn.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) {
    computedSideOffset.value = 14;
    computedAlignOffset.value = 0;
    return;
  }
  computedSideOffset.value = Math.round(topbarOffset - rect.bottom);
  const viewportWidth = document.documentElement.clientWidth || window.innerWidth;
  computedAlignOffset.value = Math.round(rect.right - (viewportWidth - HUD_RIGHT_GUTTER_PX));
}

function handleOpenUpdate(next: boolean): void {
  if (next) {
    syncHudOffsets();
  }
  internalOpen.value = next;
  emit('update:open', next);
}

function handleLogoutClick(): void {
  handleOpenUpdate(false);
  emit('logout');
}

watch(
  isOpen,
  (opened) => {
    if (opened) {
      syncHudOffsets();
      void nextTick(() => {
        syncHudOffsets();
      });
    }
  },
  { immediate: true },
);

function handleWindowResize(): void {
  if (isOpen.value) {
    syncHudOffsets();
  }
}

onMounted(() => {
  syncHudOffsets();
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', handleWindowResize);
  }
  if (typeof ResizeObserver !== 'undefined' && typeof document !== 'undefined') {
    const topbarEl = document.querySelector('[data-testid="app-topbar"]');
    if (topbarEl) {
      topbarObserver = new ResizeObserver(() => {
        if (isOpen.value) {
          syncHudOffsets();
        }
      });
      topbarObserver.observe(topbarEl);
    }
  }
});

onUnmounted(() => {
  topbarObserver?.disconnect();
  topbarObserver = null;
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', handleWindowResize);
  }
});
</script>

<template>
  <div class="inline-flex items-center h-8 shrink-0" data-testid="reviewer-identity-capsule">
    <Popover
      :open="isOpen"
      portal-to="body"
      side="bottom"
      align="end"
      :side-offset="computedSideOffset"
      :align-offset="computedAlignOffset"
      :collision-padding="collisionPadding"
      aria-labelledby="reviewer-identity-title"
      content-class="w-[256px] p-0 rounded-lg overflow-hidden"
      @update:open="handleOpenUpdate"
    >
      <template #trigger>
        <button
          ref="triggerBtnRef"
          type="button"
          :aria-expanded="isOpen"
          :aria-label="triggerAriaLabel"
          :data-testid="isBearerMode ? 'reviewer-identity-locked' : 'btn-reviewer-identity'"
          class="relative inline-flex items-center justify-center w-7 h-7 p-0 rounded-full bg-surface-container border text-meta font-sans font-medium tabular-nums text-foreground hover:bg-surface-hover hover:border-outline cursor-pointer select-none transition-colors duration-150 ease-out active:scale-[0.98] motion-reduce:transition-none motion-reduce:active:scale-100 after:content-[''] after:absolute after:-inset-1"
          :class="
            isOpen
              ? 'border-outline bg-surface-hover ring-1 ring-outline'
              : 'border-border'
          "
        >
          <span class="leading-none" data-testid="reviewer-avatar-initial">
            {{ avatarDisplay }}
          </span>
          <span
            v-if="showCollabSignal"
            class="absolute -right-0.5 -bottom-0.5 w-2 h-2 rounded-full ring-2 ring-surface-elevated"
            :class="connectionDotClass"
            aria-hidden="true"
            data-testid="reviewer-connection-dot"
          ></span>
        </button>
      </template>

      <div
        class="flex flex-col divide-y divide-border"
        data-testid="reviewer-identity-popover"
      >
        <div class="px-3 py-2.5 flex items-center justify-between gap-2">
          <h2
            id="reviewer-identity-title"
            class="m-0 text-section font-medium text-foreground"
          >
            审图身份
          </h2>
          <span
            v-if="showCollabSignal"
            class="inline-flex items-center gap-1.5 px-1.5 py-0.5 rounded-sm bg-surface-container border border-border text-meta font-sans tabular-nums text-foreground shrink-0"
            data-testid="reviewer-connection-badge"
          >
            <span
              class="w-1.5 h-1.5 rounded-full shrink-0"
              :class="connectionDotClass"
              aria-hidden="true"
            ></span>
            <span>{{ popoverConnectionBadgeText }}</span>
          </span>
        </div>

        <div class="px-3 py-2.5 flex items-center justify-between gap-2">
          <span
            class="text-control font-medium text-foreground truncate"
            :class="!isBearerMode && 'tabular-nums'"
            data-testid="reviewer-identity-name"
          >
            {{ userName }}
          </span>
          <Badge
            v-if="isBearerMode && trimmedRoleLabel"
            variant="subtle"
            class="max-w-[120px] truncate"
            :title="trimmedRoleLabel"
            data-testid="reviewer-identity-role"
          >
            {{ trimmedRoleLabel }}
          </Badge>
        </div>

        <div
          v-if="isBearerMode && canSsoLogout"
          class="px-2 py-1.5 border-t border-border"
        >
          <button
            type="button"
            class="w-full inline-flex items-center gap-2 h-8 px-2 rounded-sm border-0 bg-transparent text-control font-normal text-foreground hover:bg-surface-hover cursor-pointer transition-colors duration-150 ease-out"
            data-testid="btn-sso-logout"
            @click="handleLogoutClick"
          >
            <RiLogoutBoxRLine
              class="w-[15px] h-[15px] text-text-secondary shrink-0"
              aria-hidden="true"
            />
            <span>退出登录</span>
          </button>
        </div>
      </div>
    </Popover>
  </div>
</template>
