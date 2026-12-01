<script setup lang="ts">
import { RiCrosshair2Line, RiRefreshLine } from '@remixicon/vue';
import {
  CALIBRATION_PRESET_FACTORS,
  makeMeasureSpaceKey,
  type MeasureDisplayUnit,
  type MeasureSpaceDescriptor,
} from '@xcad/sdk';
import { computed, ref, watch } from 'vue';
import { formatMeasureSpaceBadge } from '../measure-overlay';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Dialog } from './ui/dialog';
import { Input } from './ui/input';
import { Select, type SelectOption } from './ui/select';

const PRESET_OPTIONS: readonly SelectOption[] = [
  { value: '', label: '选择常用出图比例...' },
  ...Object.keys(CALIBRATION_PRESET_FACTORS).map((key) => ({
    value: key,
    label: key,
  })),
];

const PRECISION_OPTIONS: readonly SelectOption[] = [0, 1, 2, 3, 4, 5, 6].map((n) => ({
  value: String(n),
  label: `${n} 位小数`,
}));

const REAL_UNIT_OPTIONS: readonly SelectOption[] = [
  { value: 'mm', label: 'mm' },
  { value: 'cm', label: 'cm' },
  { value: 'm', label: 'm' },
  { value: 'in', label: 'in' },
  { value: 'ft', label: 'ft' },
];

const SOURCE_UNIT_OPTIONS: readonly SelectOption[] = [
  { value: 'auto', label: '自动 ($INSUNITS)' },
  { value: '4', label: '毫米 (mm · 4)' },
  { value: '5', label: '厘米 (cm · 5)' },
  { value: '6', label: '米 (m · 6)' },
  { value: '1', label: '英寸 (in · 1)' },
  { value: '2', label: '英尺 (ft · 2)' },
  { value: '21', label: '美制测量英尺 (US ft · 21)' },
];

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeSpace: MeasureSpaceDescriptor;
    availableSpaces?: readonly MeasureSpaceDescriptor[];
    calibrationFactor: number;
    calibrationPresetLabel?: string | null;
    precision: number;
    sourceUnitOverride: number | null;
    detectedInsUnits?: number;
    twoPointRawLength?: number | null;
  }>(),
  {
    availableSpaces: () => [],
    calibrationPresetLabel: null,
    detectedInsUnits: 4,
    twoPointRawLength: null,
  },
);

const emit = defineEmits<{
  close: [];
  selectSpace: [space: MeasureSpaceDescriptor];
  applyPreset: [presetKey: string];
  applyFactor: [factor: number];
  resetCalibration: [];
  startTwoPointPick: [];
  applyTwoPointCalibration: [knownRealLength: number, knownUnit: MeasureDisplayUnit];
  'update:precision': [precision: number];
  'update:sourceUnitOverride': [code: number | null];
}>();

function resolveMatchingPreset(factor: number, presetLabel: string | null | undefined): string {
  if (presetLabel && presetLabel in CALIBRATION_PRESET_FACTORS) {
    return presetLabel;
  }
  for (const [key, val] of Object.entries(CALIBRATION_PRESET_FACTORS)) {
    if (Math.abs(val - factor) < 1e-6) {
      return key;
    }
  }
  return '';
}

const selectedPreset = ref<string>(
  resolveMatchingPreset(props.calibrationFactor, props.calibrationPresetLabel),
);
const customFactorText = ref<string>(String(props.calibrationFactor));
const realLengthText = ref<string>('');
const realLengthUnit = ref<MeasureDisplayUnit>('mm');

watch(
  () => [props.open, props.activeSpace, props.calibrationFactor, props.calibrationPresetLabel] as const,
  ([, , factor, presetLabel]) => {
    customFactorText.value = Number.isFinite(factor) ? String(Number(factor.toFixed(6))) : '1';
    selectedPreset.value = resolveMatchingPreset(factor, presetLabel);
  },
);

const activeSpaceLabel = computed(() => formatMeasureSpaceBadge(props.activeSpace));
const activeSpaceKey = computed(() => makeMeasureSpaceKey(props.activeSpace));
const spaceOptions = computed<SelectOption[]>(() =>
  props.availableSpaces.map((sp) => ({
    value: makeMeasureSpaceKey(sp),
    label: formatMeasureSpaceBadge(sp),
  })),
);

function handleSpaceSelect(spaceKey: string): void {
  const match = props.availableSpaces.find((sp) => makeMeasureSpaceKey(sp) === spaceKey);
  if (match) {
    emit('selectSpace', match);
  }
}

const sourceUnitSelectValue = computed(() =>
  props.sourceUnitOverride === null ? 'auto' : String(props.sourceUnitOverride),
);

function handlePresetChange(presetKey: string): void {
  selectedPreset.value = presetKey;
  if (presetKey && presetKey in CALIBRATION_PRESET_FACTORS) {
    emit('applyPreset', presetKey);
  }
}

function handleApplyCustomFactor(): void {
  const num = Number(customFactorText.value);
  if (Number.isFinite(num) && num > 0) {
    emit('applyFactor', num);
  }
}

function handleApplyTwoPoint(): void {
  const num = Number(realLengthText.value);
  if (Number.isFinite(num) && num > 0) {
    emit('applyTwoPointCalibration', num, realLengthUnit.value);
  }
}

function handlePrecisionChange(val: string): void {
  const n = Number(val);
  if (Number.isInteger(n) && n >= 0 && n <= 6) {
    emit('update:precision', n);
  }
}

function handleSourceUnitChange(val: string): void {
  if (val === 'auto') {
    emit('update:sourceUnitOverride', null);
    return;
  }
  const n = Number(val);
  if (Number.isInteger(n) && n >= 0 && n <= 24) {
    emit('update:sourceUnitOverride', n);
  }
}

function handleRealUnitChange(val: string): void {
  if (val === 'mm' || val === 'cm' || val === 'm' || val === 'in' || val === 'ft') {
    realLengthUnit.value = val;
  }
}
</script>

<template>
  <Dialog
    :open="open"
    title="比例校准与单位精度"
    title-id="measure-calibration-title"
    close-label="关闭比例校准"
    close-test-id="measure-calibration-close"
    data-testid="measure-calibration-dialog"
    @close="emit('close')"
  >
    <!-- Active Space Scope Banner -->
    <div class="flex flex-col gap-2 px-4 py-2.5 border-b border-border bg-surface-hover">
      <div class="flex items-center justify-between gap-2">
        <div class="flex flex-col gap-0.5 min-w-0">
          <span class="text-meta text-text-secondary">当前校准空间（各视口与图纸空间独立隔离）</span>
          <span
            class="text-body font-medium text-foreground truncate"
            data-testid="cal-active-space"
          >
            {{ activeSpaceLabel }}
          </span>
        </div>
        <Badge mono data-testid="cal-current-factor">
          ×{{ calibrationFactor.toFixed(4) }}
        </Badge>
      </div>
      <div v-if="spaceOptions.length > 1" class="flex items-center gap-2">
        <span class="text-meta text-text-secondary shrink-0">切换目标空间</span>
        <Select
          :model-value="activeSpaceKey"
          :options="spaceOptions"
          class="flex-1 min-h-7 py-0 text-control"
          aria-label="选择校准目标空间"
          data-testid="cal-space-select"
          @update:model-value="handleSpaceSelect"
        />
      </div>
    </div>

    <!-- Preset & Custom Calibration Factor -->
    <div class="flex flex-col gap-2.5 px-4 py-3 border-b border-border">
      <div class="flex items-center justify-between gap-2">
        <span class="text-body font-medium text-foreground">比例系数校准</span>
        <Button
          variant="subtle"
          size="sm"
          class="min-h-6 px-2 gap-1 text-meta"
          data-testid="btn-cal-reset"
          @click="emit('resetCalibration')"
        >
          <RiRefreshLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
          <span>恢复 1:1</span>
        </Button>
      </div>

      <div class="flex items-center gap-2">
        <Select
          :model-value="selectedPreset"
          :options="PRESET_OPTIONS"
          numeric
          class="flex-1"
          aria-label="预设出图比例"
          data-testid="cal-preset-select"
          @update:model-value="handlePresetChange"
        />
      </div>

      <div class="flex items-center gap-2">
        <Input
          v-model="customFactorText"
          type="number"
          step="any"
          min="0.0001"
          numeric
          placeholder="自定义倍率，如 1.0"
          aria-label="自定义校准系数"
          data-testid="cal-factor-input"
        />
        <Button
          variant="primary"
          size="md"
          data-testid="btn-cal-apply-factor"
          @click="handleApplyCustomFactor"
        >
          应用倍率
        </Button>
      </div>
    </div>

    <!-- Interactive 2-Point Reference Calibration -->
    <div class="flex flex-col gap-2.5 px-4 py-3 border-b border-border">
      <div class="flex items-center justify-between gap-2">
        <div class="flex flex-col gap-0.5">
          <span class="text-body font-medium text-foreground">两点参考校准</span>
          <span class="text-meta text-text-secondary">
            在画布拾取已知基准线段的两端点并输入真实长度
          </span>
        </div>
        <Button
          variant="outline"
          size="sm"
          class="gap-1 shrink-0"
          data-testid="btn-cal-pick-two-points"
          @click="emit('startTwoPointPick')"
        >
          <RiCrosshair2Line class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>画布拾取两点</span>
        </Button>
      </div>

      <div
        v-if="typeof twoPointRawLength === 'number'"
        class="flex flex-col gap-2 p-2.5 rounded-sm bg-surface-hover border border-border"
      >
        <div class="flex items-center justify-between gap-2 text-meta">
          <span class="text-text-secondary">已拾取未校准原始距离</span>
          <span
            class="font-mono text-foreground tabular-nums"
            data-testid="cal-raw-distance"
          >
            {{ twoPointRawLength.toFixed(4) }} 原始单位
          </span>
        </div>
        <div class="flex items-center gap-1.5">
          <Input
            v-model="realLengthText"
            type="number"
            step="any"
            min="0.0001"
            numeric
            placeholder="输入真实长度"
            aria-label="已知真实长度"
            data-testid="cal-real-length-input"
          />
          <Select
            :model-value="realLengthUnit"
            :options="REAL_UNIT_OPTIONS"
            numeric
            aria-label="真实长度单位"
            data-testid="cal-real-unit-select"
            @update:model-value="handleRealUnitChange"
          />
          <Button
            variant="primary"
            size="md"
            class="shrink-0"
            data-testid="btn-cal-apply-two-point"
            @click="handleApplyTwoPoint"
          >
            校准
          </Button>
        </div>
      </div>
    </div>

    <!-- Decimal Precision & Source $INSUNITS Override -->
    <div class="flex flex-col gap-2.5 px-4 py-3">
      <div class="flex items-center justify-between gap-3">
        <div class="flex flex-col gap-0.5">
          <label for="cal-precision-select" class="text-body font-medium text-foreground">
            小数显示精度
          </label>
          <span class="text-meta text-text-secondary">对当前所有测量读数实时生效（0–6 位）</span>
        </div>
        <Select
          id="cal-precision-select"
          :model-value="String(precision)"
          :options="PRECISION_OPTIONS"
          numeric
          data-testid="cal-precision-select"
          @update:model-value="handlePrecisionChange"
        />
      </div>

      <div class="flex items-center justify-between gap-3">
        <div class="flex flex-col gap-0.5">
          <label for="cal-source-unit-select" class="text-body font-medium text-foreground">
            图纸源单位 ($INSUNITS)
          </label>
          <span class="text-meta text-text-secondary">
            检测到源单位代码 {{ detectedInsUnits }}，无单位图纸可手动覆写
          </span>
        </div>
        <Select
          id="cal-source-unit-select"
          :model-value="sourceUnitSelectValue"
          :options="SOURCE_UNIT_OPTIONS"
          data-testid="cal-source-unit-select"
          @update:model-value="handleSourceUnitChange"
        />
      </div>
    </div>
  </Dialog>
</template>
