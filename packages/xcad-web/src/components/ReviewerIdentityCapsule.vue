<script setup lang="ts">
import { RiGroupLine, RiLockLine } from '@remixicon/vue';
import type { CollabConnectionState } from '@xcad/sdk';
import { computed, ref, watch } from 'vue';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { Popover } from './ui/popover';

const props = withDefaults(
  defineProps<{
    authMode: 'open' | 'bearer' | string;
    userName: string;
    roleLabel?: string | null;
    userSub: string;
    peerCount: number;
    connectionState: CollabConnectionState;
  }>(),
  {
    roleLabel: null,
  },
);

const emit = defineEmits<{
  updateIdentity: [payload: { userName: string }];
}>();

const open = ref(false);
const draftName = ref(props.userName);

const isBearerLocked = computed(() => props.authMode === 'bearer');

const avatarInitial = computed(() => Array.from(props.userName.trim())[0]?.toUpperCase() || '演');

const trimmedRoleLabel = computed(() => {
  const raw = props.roleLabel?.trim() ?? '';
  return raw.length > 0 ? raw : null;
});

const connectionDotClass = computed(() => {
  if (props.connectionState === 'connected') return 'bg-status-success';
  if (props.connectionState === 'reconnecting' || props.connectionState === 'connecting') {
    return 'bg-status-warning';
  }
  return 'bg-text-secondary';
});

const connectionStateLabel = computed(() => {
  if (props.connectionState === 'connected') return '已连接';
  if (props.connectionState === 'reconnecting' || props.connectionState === 'connecting') {
    return '重连中…';
  }
  return '未连接';
});

const popoverConnectionBadgeText = computed(() => {
  if (props.connectionState === 'connected') return `${props.peerCount + 1} 在线`;
  if (props.connectionState === 'reconnecting' || props.connectionState === 'connecting') {
    return '重连中…';
  }
  return '未连接';
});

const triggerAriaLabel = computed(() => {
  const labelSuffix = trimmedRoleLabel.value ? `（${trimmedRoleLabel.value}）` : '';
  return isBearerLocked.value
    ? `已签名锁定身份：${props.userName}${labelSuffix}，协同${connectionStateLabel.value}`
    : `审图人员身份设置：${props.userName}${labelSuffix}，协同${connectionStateLabel.value}`;
});

const shortSessionId = computed(() => {
  const raw = props.userSub.trim();
  if (raw.length <= 16) return raw;
  return `${raw.slice(0, 8)}…${raw.slice(-6)}`;
});

watch(
  () => [props.userName, open.value],
  () => {
    if (open.value) {
      draftName.value = props.userName;
    }
  },
);

function handleApply(): void {
  if (isBearerLocked.value) return;
  const trimmed = draftName.value.trim().slice(0, 64) || '演示用户';
  emit('updateIdentity', { userName: trimmed });
  open.value = false;
}
</script>

<template>
  <div class="inline-flex items-center h-8 shrink-0" data-testid="reviewer-identity-capsule">
    <Popover v-model:open="open" align="end" side="bottom" content-class="w-[260px] p-0">
      <template #trigger>
        <button
          type="button"
          :aria-expanded="open"
          :aria-label="triggerAriaLabel"
          :data-testid="isBearerLocked ? 'reviewer-identity-locked' : 'btn-reviewer-identity'"
          class="relative inline-flex items-center justify-center w-7 h-7 p-0 rounded-full bg-surface-container border border-border text-meta font-medium text-foreground hover:bg-surface-hover hover:border-outline cursor-pointer select-none transition-colors duration-150 ease-out active:scale-[0.98] motion-reduce:transition-none motion-reduce:active:scale-100"
        >
          <span class="leading-none" data-testid="reviewer-avatar-initial">
            {{ avatarInitial }}
          </span>
          <span
            class="absolute -right-0.5 -bottom-0.5 w-2 h-2 rounded-full ring-2 ring-surface-elevated"
            :class="connectionDotClass"
            aria-hidden="true"
            data-testid="reviewer-connection-dot"
          ></span>
        </button>
      </template>

      <!-- Bearer mode: read-only locked identity & online peer status card -->
      <div
        v-if="isBearerLocked"
        class="flex flex-col divide-y divide-border"
        data-testid="reviewer-identity-popover"
      >
        <div class="px-3 py-2.5 flex flex-col gap-2">
          <div class="flex items-center justify-between gap-2">
            <span class="inline-flex items-center gap-1.5 text-section font-medium text-foreground">
              <RiLockLine class="w-3.5 h-3.5 text-text-secondary shrink-0" aria-hidden="true" />
              <span>审图身份</span>
            </span>
            <Badge class="font-sans tabular-nums" data-testid="reviewer-connection-badge">
              {{ popoverConnectionBadgeText }}
            </Badge>
          </div>
          <div class="flex items-center justify-between gap-2">
            <span
              class="text-control font-medium text-foreground truncate"
              data-testid="reviewer-identity-name"
            >
              {{ userName }}
            </span>
            <Badge
              v-if="trimmedRoleLabel"
              class="text-control leading-none"
              data-testid="reviewer-identity-role"
            >
              {{ trimmedRoleLabel }}
            </Badge>
          </div>
          <div
            v-if="peerCount > 0"
            class="inline-flex items-center gap-1 text-meta font-sans tabular-nums text-status-success"
            data-testid="collab-peer-count"
          >
            <RiGroupLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
            <span>{{ peerCount + 1 }} 位协同成员在线</span>
          </div>
        </div>

        <div class="px-3 py-2 flex items-center justify-between gap-2">
          <span
            class="text-meta font-mono text-text-muted truncate"
            :title="userSub"
            data-testid="reviewer-session-id"
          >
            {{ shortSessionId }}
          </span>
          <span class="text-meta text-text-secondary shrink-0">已签名锁定</span>
        </div>
      </div>

      <!-- Open mode: editable display name & role switcher -->
      <div v-else class="flex flex-col divide-y divide-border" data-testid="reviewer-identity-popover">
        <div class="px-3 py-2.5 flex flex-col gap-1.5">
          <div class="flex items-center justify-between">
            <span class="text-section font-medium text-foreground">审图身份</span>
            <Badge class="font-sans tabular-nums" data-testid="reviewer-connection-badge">{{ popoverConnectionBadgeText }}</Badge>
          </div>
          <label class="flex flex-col gap-1">
            <span class="text-meta text-text-secondary">显示名称</span>
            <Input
              v-model="draftName"
              placeholder="输入审图人员姓名"
              maxlength="64"
              data-testid="identity-name-input"
              @keydown.enter.prevent="handleApply"
            />
          </label>
        </div>

        <div class="px-3 py-2 flex items-center justify-end">
          <Button
            variant="primary"
            size="sm"
            data-testid="btn-apply-identity"
            @click="handleApply"
          >
            应用
          </Button>
        </div>
      </div>
    </Popover>
  </div>
</template>
