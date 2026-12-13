import { DISPLAY_UNIT_MM, type EvaluatedMeasurement, type MeasureDisplayUnit } from '@xcad/sdk';

export interface MeasureUnitEquivalent {
  unit: string;
  label: string;
  value: number;
  formatted: string;
  isCurrent: boolean;
}

const LINEAR_EQUIVALENT_UNITS: ReadonlyArray<{ unit: MeasureDisplayUnit; label: string }> = [
  { unit: 'mm', label: '毫米' },
  { unit: 'cm', label: '厘米' },
  { unit: 'm', label: '米' },
  { unit: 'in', label: '英寸' },
];

/**
 * Computes exact real-time multi-unit equivalents from an `EvaluatedMeasurement`
 * using the SDK's `DISPLAY_UNIT_MM` scale table (never fabricated).
 */
export function computeMeasureUnitEquivalents(
  item: EvaluatedMeasurement | null,
): MeasureUnitEquivalent[] {
  if (!item || !Number.isFinite(item.primaryValue)) {
    return [];
  }

  const precision = Math.max(0, Math.min(6, Math.floor(item.precision)));
  const unitMm = DISPLAY_UNIT_MM[item.unit] ?? 1.0;

  if (
    item.record.kind === 'length' ||
    item.record.kind === 'polyline' ||
    item.record.kind === 'arc'
  ) {
    const raw =
      item.record.kind === 'length'
        ? item.record.rawLength
        : item.record.kind === 'polyline'
          ? item.record.rawTotalLength
          : item.record.rawArcLength;
    const totalMm = item.primaryValue * unitMm;
    const hasExactRaw =
      Number.isFinite(raw) &&
      Number.isFinite(item.calibrationFactor) &&
      Number.isFinite(item.sourceMmPerUnit);
    return LINEAR_EQUIVALENT_UNITS.map(({ unit, label }) => {
      const converted =
        item.unit === unit
          ? item.primaryValue
          : hasExactRaw
            ? raw * ((item.calibrationFactor * item.sourceMmPerUnit) / DISPLAY_UNIT_MM[unit])
            : totalMm / DISPLAY_UNIT_MM[unit];
      return {
        unit,
        label,
        value: converted,
        formatted: converted.toFixed(precision),
        isCurrent: item.unit === unit,
      };
    });
  }

  if (item.record.kind === 'area') {
    const rawArea = item.record.rawArea;
    const totalMm2 = item.primaryValue * unitMm * unitMm;
    const hasExactRaw =
      Number.isFinite(rawArea) &&
      Number.isFinite(item.calibrationFactor) &&
      Number.isFinite(item.sourceMmPerUnit);
    return LINEAR_EQUIVALENT_UNITS.map(({ unit, label }) => {
      const linScale = (item.calibrationFactor * item.sourceMmPerUnit) / DISPLAY_UNIT_MM[unit];
      const areaScale = linScale * linScale;
      const divisor = DISPLAY_UNIT_MM[unit] * DISPLAY_UNIT_MM[unit];
      const converted =
        item.unit === unit
          ? item.primaryValue
          : hasExactRaw
            ? rawArea * areaScale
            : totalMm2 / divisor;
      return {
        unit: `${unit}²`,
        label: `平方${label}`,
        value: converted,
        formatted: converted.toFixed(precision),
        isCurrent: item.unit === unit,
      };
    });
  }

  if (item.record.kind === 'angle') {
    const deg = item.values.angleDeg ?? item.primaryValue;
    const rad = (deg * Math.PI) / 180;
    const supp = item.values.supplementaryDeg ?? Math.max(0, 180 - deg);
    return [
      {
        unit: '°',
        label: '角度',
        value: deg,
        formatted: deg.toFixed(precision),
        isCurrent: true,
      },
      {
        unit: 'rad',
        label: '弧度',
        value: rad,
        formatted: rad.toFixed(Math.max(precision, 3)),
        isCurrent: false,
      },
      {
        unit: '°',
        label: '补角',
        value: supp,
        formatted: supp.toFixed(precision),
        isCurrent: false,
      },
    ];
  }

  // Coordinate measurement
  const xVal = item.values.x ?? item.primaryValue;
  const yVal = item.values.y ?? 0;
  return [
    {
      unit: item.unit,
      label: 'X 坐标',
      value: xVal,
      formatted: xVal.toFixed(precision),
      isCurrent: true,
    },
    {
      unit: item.unit,
      label: 'Y 坐标',
      value: yVal,
      formatted: yVal.toFixed(precision),
      isCurrent: false,
    },
  ];
}
