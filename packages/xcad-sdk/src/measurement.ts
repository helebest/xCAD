export type MeasureToolKind =
  | 'length'
  | 'polyline'
  | 'area'
  | 'angle'
  | 'coordinate'
  | 'arc';

export type MeasureDisplayUnit = 'mm' | 'cm' | 'm' | 'in' | 'ft';

export type MeasureSpaceDescriptor =
  | {
      kind: 'model';
      spaceCode: -1;
      viewportId: null;
      viewportScale: 1;
      linearScale: 1;
      isTilted3dProjection: false;
    }
  | {
      kind: 'paper';
      spaceCode: 0;
      viewportId: 0;
      viewportScale: 1;
      linearScale: 1;
      isTilted3dProjection: false;
    }
  | {
      kind: 'viewport';
      spaceCode: number;
      viewportId: number;
      viewportScale: number;
      linearScale: number;
      isTilted3dProjection: boolean;
    };

export type MeasureSpaceKey = 'model' | 'paper' | `vp:${number}`;

export function makeMeasureSpaceKey(space: MeasureSpaceDescriptor): MeasureSpaceKey {
  if (space.kind === 'model') return 'model';
  if (space.kind === 'paper') return 'paper';
  return `vp:${space.viewportId}`;
}

export const DISPLAY_UNIT_MM: Readonly<Record<MeasureDisplayUnit, number>> = {
  mm: 1.0,
  cm: 10.0,
  m: 1_000.0,
  in: 25.4,
  ft: 304.8,
};

export const CALIBRATION_PRESET_FACTORS: Readonly<Record<string, number>> = {
  '1:1': 1,
  '1:2': 2,
  '1:5': 5,
  '1:10': 10,
  '1:20': 20,
  '1:25': 25,
  '1:50': 50,
  '1:100': 100,
  '1:200': 200,
  '1:500': 500,
  '1:1000': 1000,
};

export interface SpaceCalibrationState {
  factor: number;
  presetLabel: string | null;
  referenceMeasuredRaw?: number;
  referenceKnownReal?: number;
  referenceUnit?: MeasureDisplayUnit;
}

export interface MeasureFormatSettings {
  displayUnit: MeasureDisplayUnit;
  precision: number;
  sourceUnitOverride: number | null;
}

export interface MeasureSceneUnitMeta {
  insUnits: number;
  measurement: number;
}

interface BaseMeasurementRecord {
  id: string;
  sessionKey: string;
  kind: MeasureToolKind;
  space: MeasureSpaceDescriptor;
  spaceKey: MeasureSpaceKey;
  calloutOffsetPx: [number, number];
  createdAtMs: number;
  label?: string;
}

export interface LengthMeasurementRecord extends BaseMeasurementRecord {
  kind: 'length';
  rawLength: number;
  rawDx: number;
  rawDy: number;
  angleDeg: number;
  p0Rte: [number, number];
  p1Rte: [number, number];
  p0True: [number, number];
  p1True: [number, number];
}

export interface PolylineMeasurementRecord extends BaseMeasurementRecord {
  kind: 'polyline';
  rawTotalLength: number;
  rawSegmentLengths: number[];
  pointsRte: [number, number][];
  pointsTrue: [number, number][];
}

export interface AreaMeasurementRecord extends BaseMeasurementRecord {
  kind: 'area';
  mode: 'ring' | 'polygon';
  rawArea: number;
  rawPerimeter: number;
  isSelfIntersecting: boolean;
  pointsRte: [number, number][];
  ringLoopsRte: [number, number][][];
  centroidRte: [number, number];
  bboxRte: [number, number, number, number];
}

export interface AngleMeasurementRecord extends BaseMeasurementRecord {
  kind: 'angle';
  mode: 'two-line' | 'three-point';
  angleDeg: number;
  supplementaryDeg: number;
  isParallel: boolean;
  vertexRte: [number, number];
  vertexTrue: [number, number];
  ray1AngleRad: number;
  ray2AngleRad: number;
  /** Layout/RTE-space ray angles aligned to the active sector (invariant under twisted/mirrored VPT0). */
  ray1RteAngleRad?: number;
  ray2RteAngleRad?: number;
  pointsRte: [number, number][];
}

export interface CoordinateMeasurementRecord extends BaseMeasurementRecord {
  kind: 'coordinate';
  rawX: number;
  rawY: number;
  wcs3d: [number, number, number];
  pointRte: [number, number];
}

export interface ArcMeasurementRecord extends BaseMeasurementRecord {
  kind: 'arc';
  mode: 'analytic' | 'three-point';
  rawArcLength: number;
  rawRadius: number;
  rawChordLength: number;
  centralAngleDeg: number;
  centerRte: [number, number];
  startAngleRad: number;
  sweepAngleRad: number;
  pointsRte: [number, number][];
}

export type MeasurementRecord =
  | LengthMeasurementRecord
  | PolylineMeasurementRecord
  | AreaMeasurementRecord
  | AngleMeasurementRecord
  | CoordinateMeasurementRecord
  | ArcMeasurementRecord;

export interface EvaluatedMeasurement {
  record: MeasurementRecord;
  unit: MeasureDisplayUnit;
  areaUnit: `${MeasureDisplayUnit}²`;
  precision: number;
  calibrationFactor: number;
  sourceMmPerUnit: number;
  primaryValue: number;
  primaryFormatted: string;
  primaryLines: readonly string[];
  secondaryFormatted: string;
  secondaryLines: readonly string[];
  spaceBadge: string;
  spaceScaleBadge: string;
  isTilted3dProjection: boolean;
  /** Live scaled numeric breakdown fields matching `record.kind`. */
  values: {
    length?: number;
    dx?: number;
    dy?: number;
    angleDeg?: number;
    supplementaryDeg?: number;
    segmentLengths?: number[];
    area?: number;
    perimeter?: number;
    x?: number;
    y?: number;
    arcLength?: number;
    radius?: number;
    chordLength?: number;
    centralAngleDeg?: number;
  };
}

const INSUNITS_MM_TABLE: readonly number[] = [
  1.0, // 0: Unitless (resolved via HEAD.measurement)
  25.4, // 1: Inches
  304.8, // 2: Feet
  1_609_344.0, // 3: Miles
  1.0, // 4: Millimeters
  10.0, // 5: Centimeters
  1_000.0, // 6: Meters
  1_000_000.0, // 7: Kilometers
  25.4e-6, // 8: Microinches
  0.0254, // 9: Mils
  914.4, // 10: Yards
  1.0e-7, // 11: Angstroms
  1.0e-6, // 12: Nanometers
  1.0e-3, // 13: Microns
  100.0, // 14: Decimeters
  10_000.0, // 15: Decameters
  100_000.0, // 16: Hectometers
  1.0e12, // 17: Gigameters
  149_597_870_700_000.0, // 18: Astronomical Units (IAU 2012 exact)
  9_460_730_472_580_800_000.0, // 19: Light Years (IAU exact)
  30_856_775_814_913_673_000.0, // 20: Parsecs
  1_200_000.0 / 3937.0, // 21: US Survey Feet
  100_000.0 / 3937.0, // 22: US Survey Inches
  3_600_000.0 / 3937.0, // 23: US Survey Yards
  6_336_000_000.0 / 3937.0, // 24: US Survey Miles
];

/**
 * Pure-TS IEEE 754 parity mirror of `xcad_core::measure::insunits_to_mm` so standalone
 * callers work synchronously even before WASM core initialization.
 */
export function resolveInsunitsToMm(
  insUnits: number,
  measurement: number,
  sourceUnitOverride: number | null = null,
): number {
  const code = sourceUnitOverride !== null ? sourceUnitOverride : insUnits;
  if (!Number.isInteger(code) || code <= 0 || code > 24) {
    return measurement === 0 ? 25.4 : 1.0;
  }
  return INSUNITS_MM_TABLE[code]!;
}

export function resolveSpaceSourceMm(
  space: MeasureSpaceDescriptor,
  meta: MeasureSceneUnitMeta,
  sourceUnitOverride: number | null = null,
): number {
  if (sourceUnitOverride !== null) {
    return resolveInsunitsToMm(meta.insUnits, meta.measurement, sourceUnitOverride);
  }
  if (space.spaceCode === 0 || space.kind === 'paper') {
    return meta.measurement === 0 ? 25.4 : 1.0;
  }
  return resolveInsunitsToMm(meta.insUnits, meta.measurement, null);
}

export type MeasurementRecordInput =
  | (Omit<LengthMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    })
  | (Omit<PolylineMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    })
  | (Omit<AreaMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    })
  | (Omit<AngleMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    })
  | (Omit<CoordinateMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    })
  | (Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> & {
      id?: string;
      calloutOffsetPx?: [number, number];
      createdAtMs?: number;
    });

function formatSpaceBadge(space: MeasureSpaceDescriptor): string {
  if (space.kind === 'model') return 'Model';
  if (space.kind === 'paper') return 'Paper 1:1';
  const denom = Math.abs(space.viewportScale) > 1e-12 ? 1 / Math.abs(space.viewportScale) : 1;
  const ratioStr =
    denom >= 1
      ? `1:${Math.abs(denom - Math.round(denom)) < 1e-3 ? Math.round(denom) : denom.toFixed(2)}`
      : `${(1 / denom).toFixed(2)}:1`;
  const suffix = space.isTilted3dProjection ? ' · 3D Projected' : '';
  return `VP #${space.viewportId} (${ratioStr})${suffix}`;
}

function isPresetLabelConsistent(label: string, factor: number): boolean {
  const known = CALIBRATION_PRESET_FACTORS[label];
  if (known !== undefined) {
    return Math.abs(known - factor) < 1e-4 * Math.max(1, factor);
  }
  const m = /^(\d+(?:\.\d+)?)\s*:\s*(\d+(?:\.\d+)?)$/.exec(label);
  if (!m) return false;
  const a = Number(m[1]);
  const b = Number(m[2]);
  if (!Number.isFinite(a) || !Number.isFinite(b) || a <= 0 || b <= 0) return false;
  return Math.abs(b / a - factor) < 1e-4 * Math.max(1, factor);
}

/** Formats a linear calibration factor (`k_cal`) as `1:1`, `1:N`, `N:1`, or `×k.kk`. */
export function formatCalibrationScaleBadge(
  factor: number,
  presetLabel?: string | null,
): string {
  if (!Number.isFinite(factor) || factor <= 0 || Math.abs(factor - 1) < 1e-6) {
    return '1:1';
  }
  const trimmed = presetLabel?.trim();
  if (trimmed && isPresetLabelConsistent(trimmed, factor)) {
    return trimmed;
  }
  if (factor >= 1 && Math.abs(factor - Math.round(factor)) < 1e-4) {
    return `1:${Math.round(factor)}`;
  }
  if (factor < 1 && Math.abs(1 / factor - Math.round(1 / factor)) < 1e-4) {
    return `${Math.round(1 / factor)}:1`;
  }
  if (factor < 0.01) {
    return `×${Number(factor.toPrecision(2))}`;
  }
  return `×${factor.toFixed(2)}`;
}

/** Formats the unified read-only `空间 · 比例` badge for ledger record headers. */
export function formatEvaluatedSpaceScaleBadge(
  space: MeasureSpaceDescriptor,
  calibrationFactor = 1,
  presetLabel?: string | null,
): string {
  if (space.kind === 'model') {
    return `模型空间 · ${formatCalibrationScaleBadge(calibrationFactor, presetLabel)}`;
  }
  if (space.kind === 'paper') {
    return `图纸空间 · ${formatCalibrationScaleBadge(calibrationFactor, presetLabel)}`;
  }
  const cal = Number.isFinite(calibrationFactor) && calibrationFactor > 0 ? calibrationFactor : 1;
  const baseScale =
    Number.isFinite(space.viewportScale) && Math.abs(space.viewportScale) > 1e-12
      ? Math.abs(space.viewportScale)
      : 1;
  const effectiveLinearDenom = cal / baseScale;
  return `视口 #${space.viewportId} · ${formatCalibrationScaleBadge(effectiveLinearDenom)}`;
}

const MEASURE_KIND_ZH: Readonly<Record<MeasureToolKind, string>> = {
  length: '长度',
  polyline: '连续',
  area: '面积',
  angle: '角度',
  coordinate: '坐标',
  arc: '弧长',
};

/** Formats complete clipboard copy text for an evaluated measurement (`M# <kind> <primary>（<secondary>）`). */
export function formatMeasurementCopyText(
  item: EvaluatedMeasurement,
  index1Based?: number,
): string {
  const indexPrefix = index1Based && index1Based > 0 ? `M${index1Based} ` : '';
  const kindZh = MEASURE_KIND_ZH[item.record.kind];
  const base = `${indexPrefix}${kindZh} ${item.primaryFormatted}`;
  return item.secondaryFormatted ? `${base}（${item.secondaryFormatted}）` : base;
}

function clampPrecision(precision: number): number {
  if (!Number.isFinite(precision)) return 2;
  return Math.min(6, Math.max(0, Math.round(precision)));
}

function extractDocScopeFromSessionKey(sessionKey: string): string {
  const sep = sessionKey.lastIndexOf(':');
  return sep > 0 ? sessionKey.slice(0, sep) : sessionKey;
}

/**
 * Session-scoped precision measurement ledger (`${docId}:${layoutId}`) storing raw unscaled `f64`
 * geometric truth, isolated `(sessionKey, spaceKey)` `M-07` calibration factors, and per-drawing
 * `$INSUNITS` source unit overrides.
 */
export class MeasurementSessionStore {
  private readonly _sessions = new Map<string, MeasurementRecord[]>();
  private readonly _calibrations = new Map<string, SpaceCalibrationState>();
  private readonly _docSourceUnitOverrides = new Map<string, number>();
  private _displayUnit: MeasureDisplayUnit = 'mm';
  private _precision = 2;
  private _sourceUnitOverride: number | null = null;
  private _nextId = 1;

  private _makeCalKey(sessionKey: string, spaceKey: MeasureSpaceKey): string {
    return `${sessionKey}::${spaceKey}`;
  }

  getFormatSettings(docOrSessionKey?: string): MeasureFormatSettings {
    return {
      displayUnit: this._displayUnit,
      precision: this._precision,
      sourceUnitOverride: this.getSourceUnitOverride(docOrSessionKey),
    };
  }

  setDisplayUnit(unit: MeasureDisplayUnit): void {
    this._displayUnit = unit;
  }

  setPrecision(precision: number): void {
    this._precision = clampPrecision(precision);
  }

  getSourceUnitOverrideForDoc(docId: string): number | null {
    return this._docSourceUnitOverrides.get(docId) ?? null;
  }

  setSourceUnitOverrideForDoc(docId: string, code: number | null): void {
    if (code === null) {
      this._docSourceUnitOverrides.delete(docId);
      return;
    }
    if (Number.isInteger(code) && code >= 0 && code <= 24) {
      this._docSourceUnitOverrides.set(docId, code);
    }
  }

  getSourceUnitOverride(docOrSessionKey?: string): number | null {
    if (docOrSessionKey !== undefined) {
      if (this._docSourceUnitOverrides.has(docOrSessionKey)) {
        return this._docSourceUnitOverrides.get(docOrSessionKey) ?? null;
      }
      const docKey = extractDocScopeFromSessionKey(docOrSessionKey);
      return this._docSourceUnitOverrides.get(docKey) ?? null;
    }
    return this._sourceUnitOverride;
  }

  setSourceUnitOverride(code: number | null, docOrSessionKey?: string): void {
    if (docOrSessionKey !== undefined) {
      const docKey = extractDocScopeFromSessionKey(docOrSessionKey);
      this.setSourceUnitOverrideForDoc(docKey, code);
      return;
    }
    if (code === null) {
      this._sourceUnitOverride = null;
      return;
    }
    if (Number.isInteger(code) && code >= 0 && code <= 24) {
      this._sourceUnitOverride = code;
    }
  }

  getCalibration(sessionKey: string, spaceKey: MeasureSpaceKey): SpaceCalibrationState {
    const existing = this._calibrations.get(this._makeCalKey(sessionKey, spaceKey));
    return existing ? { ...existing } : { factor: 1.0, presetLabel: '1:1' };
  }

  setCalibrationFactor(
    sessionKey: string,
    spaceKey: MeasureSpaceKey,
    factor: number,
    presetLabel: string | null = null,
  ): SpaceCalibrationState {
    if (!Number.isFinite(factor) || factor <= 0) {
      throw new Error('Calibration factor must be a positive finite number');
    }
    const state: SpaceCalibrationState = { factor, presetLabel };
    this._calibrations.set(this._makeCalKey(sessionKey, spaceKey), state);
    return { ...state };
  }

  setCalibrationPreset(
    sessionKey: string,
    spaceKey: MeasureSpaceKey,
    preset: keyof typeof CALIBRATION_PRESET_FACTORS | string,
  ): SpaceCalibrationState {
    const factor = CALIBRATION_PRESET_FACTORS[preset];
    if (factor === undefined) {
      throw new Error(`Unknown calibration preset: ${preset}`);
    }
    return this.setCalibrationFactor(sessionKey, spaceKey, factor, preset);
  }

  /**
   * Two-point reference calibration (`M-07`): solves `k_cal = L_real_in_source_units / L_raw_unprojected`
   * strictly isolated to `(sessionKey, spaceKey)`.
   */
  calibrateByTwoPointReference(
    sessionKey: string,
    spaceKey: MeasureSpaceKey,
    rawUnprojectedLength: number,
    knownRealLength: number,
    knownUnit: MeasureDisplayUnit,
    sourceMmPerUnit: number,
  ): SpaceCalibrationState {
    if (
      !Number.isFinite(rawUnprojectedLength) ||
      rawUnprojectedLength <= 1e-12 ||
      !Number.isFinite(knownRealLength) ||
      knownRealLength <= 0 ||
      !Number.isFinite(sourceMmPerUnit) ||
      sourceMmPerUnit <= 0
    ) {
      throw new Error('Reference calibration lengths and source unit scale must be positive');
    }
    const knownInMm = knownRealLength * DISPLAY_UNIT_MM[knownUnit];
    const measuredInMm = rawUnprojectedLength * sourceMmPerUnit;
    const factor = knownInMm / measuredInMm;
    const state: SpaceCalibrationState = {
      factor,
      presetLabel: null,
      referenceMeasuredRaw: rawUnprojectedLength,
      referenceKnownReal: knownRealLength,
      referenceUnit: knownUnit,
    };
    this._calibrations.set(this._makeCalKey(sessionKey, spaceKey), state);
    return { ...state };
  }

  resetCalibration(sessionKey: string, spaceKey: MeasureSpaceKey): void {
    this._calibrations.delete(this._makeCalKey(sessionKey, spaceKey));
  }

  setCalloutOffset(
    sessionKey: string,
    id: string,
    offsetPx: readonly [number, number],
  ): boolean {
    const item = this.getItem(sessionKey, id);
    if (!item) return false;
    if (!Number.isFinite(offsetPx[0]) || !Number.isFinite(offsetPx[1])) return false;
    item.calloutOffsetPx = [offsetPx[0], offsetPx[1]];
    return true;
  }

  addItem(sessionKey: string, input: MeasurementRecordInput): MeasurementRecord {
    const id = input.id ?? `m-${this._nextId++}`;
    const calloutOffsetPx: [number, number] = input.calloutOffsetPx
      ? [input.calloutOffsetPx[0], input.calloutOffsetPx[1]]
      : [0, 0];
    const createdAtMs = input.createdAtMs ?? Date.now();
    const record = {
      ...input,
      id,
      sessionKey,
      spaceKey: input.spaceKey ?? makeMeasureSpaceKey(input.space),
      calloutOffsetPx,
      createdAtMs,
    } as MeasurementRecord;
    let list = this._sessions.get(sessionKey);
    if (!list) {
      list = [];
      this._sessions.set(sessionKey, list);
    }
    list.push(record);
    return record;
  }

  getItems(sessionKey: string): readonly MeasurementRecord[] {
    return this._sessions.get(sessionKey) ?? [];
  }

  getItem(sessionKey: string, id: string): MeasurementRecord | null {
    const list = this._sessions.get(sessionKey);
    if (!list) return null;
    return list.find((item) => item.id === id) ?? null;
  }

  removeItem(sessionKey: string, id: string): boolean {
    const list = this._sessions.get(sessionKey);
    if (!list) return false;
    const idx = list.findIndex((item) => item.id === id);
    if (idx < 0) return false;
    list.splice(idx, 1);
    return true;
  }

  clearSession(sessionKey: string): void {
    this._sessions.delete(sessionKey);
  }

  /** Releases all committed measurement records and space calibrations for one layout session. */
  disposeSession(sessionKey: string): void {
    this._sessions.delete(sessionKey);
    const calPrefix = `${sessionKey}::`;
    for (const key of Array.from(this._calibrations.keys())) {
      if (key.startsWith(calPrefix)) {
        this._calibrations.delete(key);
      }
    }
  }

  /** Releases all layout sessions, calibrations, and per-drawing `$INSUNITS` override for a closed document. */
  disposeDocument(docId: string): void {
    this._docSourceUnitOverrides.delete(docId);
    for (const sKey of Array.from(this._sessions.keys())) {
      if (sKey === docId || extractDocScopeFromSessionKey(sKey) === docId) {
        this._sessions.delete(sKey);
      }
    }
    for (const cKey of Array.from(this._calibrations.keys())) {
      const sep = cKey.lastIndexOf('::');
      const sKey = sep >= 0 ? cKey.slice(0, sep) : cKey;
      if (sKey === docId || extractDocScopeFromSessionKey(sKey) === docId) {
        this._calibrations.delete(cKey);
      }
    }
  }

  evaluateItem(item: MeasurementRecord, meta: MeasureSceneUnitMeta): EvaluatedMeasurement {
    const unit = this._displayUnit;
    const areaUnit: `${MeasureDisplayUnit}²` = `${unit}²`;
    const precision = this._precision;
    const cal = this.getCalibration(item.sessionKey, item.spaceKey);
    const kCal = cal.factor;
    const docOverride = this.getSourceUnitOverride(item.sessionKey) ?? this._sourceUnitOverride;
    const sourceMmPerUnit = resolveSpaceSourceMm(item.space, meta, docOverride);
    const targetMm = DISPLAY_UNIT_MM[unit];
    const linScale = (kCal * sourceMmPerUnit) / targetMm;
    const areaScale = linScale * linScale;
    const fmt = (v: number) => v.toFixed(precision);
    const spaceBadge = formatSpaceBadge(item.space);
    const spaceScaleBadge = formatEvaluatedSpaceScaleBadge(item.space, kCal, cal.presetLabel);
    const isTilted3dProjection =
      item.space.kind === 'viewport' && item.space.isTilted3dProjection;

    switch (item.kind) {
      case 'length': {
        const length = item.rawLength * linScale;
        const dx = item.rawDx * linScale;
        const dy = item.rawDy * linScale;
        const primaryFormatted = `${fmt(length)} ${unit}`;
        const secondaryLines = [
          `ΔX ${fmt(dx)} ${unit}`,
          `ΔY ${fmt(dy)} ${unit}`,
          `角度 ${item.angleDeg.toFixed(precision)}°`,
        ];
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: length,
          primaryFormatted,
          primaryLines: [primaryFormatted],
          secondaryFormatted: secondaryLines.join(' · '),
          secondaryLines,
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: { length, dx, dy, angleDeg: item.angleDeg },
        };
      }
      case 'polyline': {
        const total = item.rawTotalLength * linScale;
        const segmentLengths = item.rawSegmentLengths.map((s) => s * linScale);
        const primaryFormatted = `${fmt(total)} ${unit}`;
        const countLine = `共 ${segmentLengths.length} 段`;
        let secondaryFormatted = countLine;
        let secondaryLines: string[] = [countLine];
        if (segmentLengths.length > 0) {
          const segJoin =
            segmentLengths.length <= 6
              ? segmentLengths.map((s) => fmt(s)).join(' + ')
              : `${segmentLengths
                  .slice(0, 4)
                  .map((s) => fmt(s))
                  .join(' + ')} + ...`;
          const segPreview = `${segJoin} ${unit}`;
          secondaryFormatted = `${countLine} · ${segPreview}`;
          secondaryLines = [countLine, segPreview];
        }
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: total,
          primaryFormatted,
          primaryLines: [primaryFormatted],
          secondaryFormatted,
          secondaryLines,
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: { length: total, segmentLengths },
        };
      }
      case 'area': {
        const area = item.rawArea * areaScale;
        const perimeter = item.rawPerimeter * linScale;
        const primaryFormatted = `${fmt(area)} ${areaUnit}`;
        const perimLine = `周长 ${fmt(perimeter)} ${unit}`;
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: area,
          primaryFormatted,
          primaryLines: [primaryFormatted],
          secondaryFormatted: perimLine,
          secondaryLines: [perimLine],
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: { area, perimeter },
        };
      }
      case 'angle': {
        const isParallelLines = item.mode === 'two-line' && item.isParallel;
        const primaryFormatted = isParallelLines
          ? `${(0).toFixed(precision)}°（平行）`
          : `${item.angleDeg.toFixed(precision)}°`;
        const suppLine = `补角 ${item.supplementaryDeg.toFixed(precision)}°`;
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: item.angleDeg,
          primaryFormatted,
          primaryLines: [primaryFormatted],
          secondaryFormatted: suppLine,
          secondaryLines: [suppLine],
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: { angleDeg: item.angleDeg, supplementaryDeg: item.supplementaryDeg },
        };
      }
      case 'coordinate': {
        const x = item.rawX * linScale;
        const y = item.rawY * linScale;
        const xLine = `X ${fmt(x)} ${unit}`;
        const yLine = `Y ${fmt(y)} ${unit}`;
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: x,
          primaryFormatted: `${xLine} · ${yLine}`,
          primaryLines: [xLine, yLine],
          secondaryFormatted: '',
          secondaryLines: [],
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: { x, y },
        };
      }
      case 'arc': {
        const arcLength = item.rawArcLength * linScale;
        const radius = item.rawRadius * linScale;
        const chordLength = item.rawChordLength * linScale;
        const primaryFormatted = `${fmt(arcLength)} ${unit}`;
        const hasRadius = Number.isFinite(radius) && radius > 0;
        const secondaryLines = hasRadius
          ? [
              `半径 ${fmt(radius)} ${unit}`,
              `弦长 ${fmt(chordLength)} ${unit}`,
              `角度 ${item.centralAngleDeg.toFixed(precision)}°`,
            ]
          : [
              `弦长 ${fmt(chordLength)} ${unit}`,
              `角度 ${item.centralAngleDeg.toFixed(precision)}°`,
            ];
        return {
          record: item,
          unit,
          areaUnit,
          precision,
          calibrationFactor: kCal,
          sourceMmPerUnit,
          primaryValue: arcLength,
          primaryFormatted,
          primaryLines: [primaryFormatted],
          secondaryFormatted: secondaryLines.join(' · '),
          secondaryLines,
          spaceBadge,
          spaceScaleBadge,
          isTilted3dProjection,
          values: {
            arcLength,
            radius,
            chordLength,
            centralAngleDeg: item.centralAngleDeg,
          },
        };
      }
    }
  }

  evaluateSession(sessionKey: string, meta: MeasureSceneUnitMeta): EvaluatedMeasurement[] {
    return this.getItems(sessionKey).map((item) => this.evaluateItem(item, meta));
  }

  /** Re-evaluates all committed measurements in `sessionKey` (e.g. immediately after scale changes). */
  evaluateAll(sessionKey: string, meta: MeasureSceneUnitMeta): EvaluatedMeasurement[] {
    return this.evaluateSession(sessionKey, meta);
  }
}

export interface ThreePointDirectedArcSolution {
  isCollinear: boolean;
  center: [number, number];
  radius: number;
  chordLength: number;
  arcLength: number;
  startAngleRad: number;
  sweepAngleRad: number;
  totalAngleDeg: number;
  direction: 1 | -1 | 0;
}

export interface ThreePointArcDraftSettings {
  displayUnit: MeasureDisplayUnit;
  precision?: number;
  calibrationFactor?: number;
  meta?: MeasureSceneUnitMeta;
  sourceUnitOverride?: number | null;
  /** Optional unprojected true-space 3 points `[pStart, pEnd, pOn]` for tilted 3D viewports. */
  truePoints?: readonly [
    readonly [number, number],
    readonly [number, number],
    readonly [number, number],
  ];
}

export interface ThreePointArcDraftEvaluation {
  isCollinear: boolean;
  unit: MeasureDisplayUnit;
  precision: number;
  radius: number;
  totalAngleDeg: number;
  arcLength: number;
  chordLength: number;
  rawRadius: number;
  rawArcLength: number;
  rawChordLength: number;
  centerRte: [number, number];
  startAngleRad: number;
  sweepAngleRad: number;
}

const TAU = Math.PI * 2;

function normalizeAnglePositive(rad: number): number {
  const m = rad % TAU;
  return m < 0 ? m + TAU : m;
}

/**
 * IEEE-754 `Float64` 3-point directed circumcircle arc (`P_start -> P_end -> P_on`).
 * Distinguishes minor (`< 180°`) and major (`> 180°`) arcs unambiguously via CCW normalized
 * polar angle deltas relative to `P_start`, with collinear fallback to chord segment.
 */
export function solveThreePointDirectedArc(
  pStart: readonly [number, number],
  pEnd: readonly [number, number],
  pOn: readonly [number, number],
): ThreePointDirectedArcSolution {
  const ax = pEnd[0] - pStart[0];
  const ay = pEnd[1] - pStart[1];
  const bx = pOn[0] - pStart[0];
  const by = pOn[1] - pStart[1];

  const chordLength = Math.hypot(ax, ay);
  const startToOn = Math.hypot(bx, by);
  const endToOn = Math.hypot(pOn[0] - pEnd[0], pOn[1] - pEnd[1]);
  const midX = pStart[0] + ax * 0.5;
  const midY = pStart[1] + ay * 0.5;
  const chordAngle = chordLength > 1e-12 ? Math.atan2(ay, ax) : 0;

  const collinearFallback = (): ThreePointDirectedArcSolution => ({
    isCollinear: true,
    center: [midX, midY],
    radius: 0,
    chordLength,
    arcLength: chordLength,
    startAngleRad: chordAngle,
    sweepAngleRad: 0,
    totalAngleDeg: 0,
    direction: 0,
  });

  if (chordLength <= 1e-12 || startToOn <= 1e-12 || endToOn <= 1e-12) {
    return collinearFallback();
  }

  const a2 = ax * ax + ay * ay;
  const b2 = bx * bx + by * by;
  const d = 2 * (ax * by - ay * bx);
  const scaleRef = Math.sqrt(a2 * b2);
  if (!Number.isFinite(d) || Math.abs(d) <= 1e-9 * scaleRef) {
    return collinearFallback();
  }

  const ux = (by * a2 - ay * b2) / d;
  const uy = (ax * b2 - bx * a2) / d;
  const radius = Math.hypot(ux, uy);
  if (!Number.isFinite(radius) || radius <= 1e-12 || radius > 1e12 * Math.max(1, chordLength)) {
    return collinearFallback();
  }

  const cx = pStart[0] + ux;
  const cy = pStart[1] + uy;
  // Compute arc angles strictly from local offsets (pStart = 0) to prevent
  // catastrophic cancellation when absolute coordinates are geodetic (~1e8).
  const alphaStart = Math.atan2(-uy, -ux);
  const alphaEnd = Math.atan2(ay - uy, ax - ux);
  const alphaOn = Math.atan2(by - uy, bx - ux);

  const deltaEnd = normalizeAnglePositive(alphaEnd - alphaStart);
  const deltaOn = normalizeAnglePositive(alphaOn - alphaStart);

  let direction: 1 | -1;
  let theta: number;
  if (deltaOn <= deltaEnd) {
    direction = 1;
    theta = deltaEnd;
  } else {
    direction = -1;
    theta = TAU - deltaEnd;
  }

  const sweepAngleRad = direction * theta;
  const totalAngleDeg = (theta * 180) / Math.PI;
  const arcLength = radius * theta;

  return {
    isCollinear: false,
    center: [cx, cy],
    radius,
    chordLength,
    arcLength,
    startAngleRad: alphaStart,
    sweepAngleRad,
    totalAngleDeg,
    direction,
  };
}

/**
 * Evaluates a live 3-point directed arc draft (`P_start -> P_end -> P_on`) in `space`,
 * returning display-unit-scaled `{ radius, totalAngleDeg, arcLength, chordLength }`
 * alongside RTE circumcircle parameters for smooth `>= 64`-segment preview rendering.
 */
export function evaluateThreePointArcDraft(
  pStart: readonly [number, number],
  pEnd: readonly [number, number],
  pOn: readonly [number, number],
  space: MeasureSpaceDescriptor,
  settings: ThreePointArcDraftSettings,
): ThreePointArcDraftEvaluation {
  const rteSol = solveThreePointDirectedArc(pStart, pEnd, pOn);
  const metricSol = settings.truePoints
    ? solveThreePointDirectedArc(
        settings.truePoints[0],
        settings.truePoints[1],
        settings.truePoints[2],
      )
    : rteSol;

  const linearScale = settings.truePoints ? 1.0 : Math.max(1e-12, space.linearScale);
  const rawRadius = metricSol.radius * linearScale;
  const rawArcLength = metricSol.arcLength * linearScale;
  const rawChordLength = metricSol.chordLength * linearScale;

  const meta = settings.meta ?? { insUnits: 4, measurement: 1 };
  const sourceMmPerUnit = resolveSpaceSourceMm(space, meta, settings.sourceUnitOverride ?? null);
  const kCal =
    settings.calibrationFactor !== undefined &&
    Number.isFinite(settings.calibrationFactor) &&
    settings.calibrationFactor > 0
      ? settings.calibrationFactor
      : 1.0;
  const linScale = (kCal * sourceMmPerUnit) / DISPLAY_UNIT_MM[settings.displayUnit];

  return {
    isCollinear: rteSol.isCollinear || metricSol.isCollinear,
    unit: settings.displayUnit,
    precision: clampPrecision(settings.precision ?? 2),
    radius: rawRadius * linScale,
    totalAngleDeg: metricSol.totalAngleDeg,
    arcLength: rawArcLength * linScale,
    chordLength: rawChordLength * linScale,
    rawRadius,
    rawArcLength,
    rawChordLength,
    centerRte: rteSol.center,
    startAngleRad: rteSol.startAngleRad,
    sweepAngleRad: rteSol.sweepAngleRad,
  };
}

function escapeCsvField(value: string): string {
  if (/[",\r\n]/.test(value)) {
    return `"${value.replace(/"/g, '""')}"`;
  }
  return value;
}

/**
 * Serializes evaluated measurement rows into RFC 4180 CSV with CRLF line endings.
 */
export function serializeMeasurementsCsv(rows: readonly EvaluatedMeasurement[]): string {
  const header =
    'ID,Type,Label,Space,PrimaryValue,Unit,SecondaryDetails,CalibrationFactor,Tilted3DProjection';
  const lines: string[] = [header];
  for (const row of rows) {
    const unitLabel =
      row.record.kind === 'area'
        ? row.areaUnit
        : row.record.kind === 'angle'
          ? 'deg'
          : row.unit;
    const primaryValStr =
      row.record.kind === 'coordinate'
        ? `${(row.values.x ?? 0).toFixed(row.precision)}, ${(row.values.y ?? 0).toFixed(row.precision)}`
        : row.primaryValue.toFixed(row.precision);
    const fields = [
      row.record.id,
      row.record.kind,
      row.record.label ?? '',
      row.spaceBadge,
      primaryValStr,
      unitLabel,
      row.secondaryFormatted,
      row.calibrationFactor.toFixed(6).replace(/\.?0+$/, ''),
      row.isTilted3dProjection ? 'true' : 'false',
    ];
    lines.push(fields.map(escapeCsvField).join(','));
  }
  return lines.join('\r\n');
}
