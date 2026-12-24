import fs from 'node:fs';
import path from 'node:path';

export interface UploadLayoutSummaryLike {
  layoutId?: string;
  layoutIndex?: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  conversionState?: string | null;
}

export interface NormalizedOpenApiLayout {
  layoutId: string;
  layoutIndex: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  conversionState: string;
  originWcs: [number, number] | null;
  bboxWcs: [number, number, number, number] | null;
  insunits: number | null;
}

export interface OpenApiLayoutsValidationResult {
  ok: boolean;
  failures: string[];
  layouts: NormalizedOpenApiLayout[];
}

export interface OpenApiValidationOptions {
  maxBboxSpan?: number;
}

export const DEFAULT_MAX_BBOX_SPAN = 1e9;

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readFiniteNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function readString(value: unknown): string | null {
  return typeof value === 'string' ? value : null;
}

function readBoolean(value: unknown): boolean | null {
  return typeof value === 'boolean' ? value : null;
}

function parseFiniteTuple2(value: unknown): [number, number] | null {
  if (!Array.isArray(value) || value.length !== 2) {
    return null;
  }
  const x = readFiniteNumber(value[0]);
  const y = readFiniteNumber(value[1]);
  if (x === null || y === null) {
    return null;
  }
  return [x, y];
}

function parseFiniteTuple4(value: unknown): [number, number, number, number] | null {
  if (!Array.isArray(value) || value.length !== 4) {
    return null;
  }
  const minX = readFiniteNumber(value[0]);
  const minY = readFiniteNumber(value[1]);
  const maxX = readFiniteNumber(value[2]);
  const maxY = readFiniteNumber(value[3]);
  if (minX === null || minY === null || maxX === null || maxY === null) {
    return null;
  }
  return [minX, minY, maxX, maxY];
}

function normalizeOpenApiLayout(raw: unknown, fallbackIndex: number): NormalizedOpenApiLayout | null {
  const obj = asRecord(raw);
  if (!obj) {
    return null;
  }

  const layoutId = readString(obj.layoutId) ?? readString(obj.layout_id) ?? '';
  const layoutIndex =
    readFiniteNumber(obj.layoutIndex) ?? readFiniteNumber(obj.layout_index) ?? fallbackIndex;
  const name = readString(obj.name) ?? '';
  const isPaper = readBoolean(obj.isPaper) ?? readBoolean(obj.is_paper) ?? false;
  const rawPrimCount = readFiniteNumber(obj.primCount) ?? readFiniteNumber(obj.prim_count);
  const primCount =
    rawPrimCount !== null && Number.isInteger(rawPrimCount) && rawPrimCount >= 0
      ? rawPrimCount
      : -1;
  const conversionState =
    readString(obj.conversionState) ?? readString(obj.conversion_state) ?? '';
  const rawOrigin = obj.originWcs !== undefined ? obj.originWcs : obj.origin_wcs;
  const rawBbox = obj.bboxWcs !== undefined ? obj.bboxWcs : obj.bbox_wcs;
  const insunits = readFiniteNumber(obj.insunits);

  return {
    layoutId,
    layoutIndex,
    name,
    isPaper,
    primCount,
    conversionState,
    originWcs: parseFiniteTuple2(rawOrigin),
    bboxWcs: parseFiniteTuple4(rawBbox),
    insunits,
  };
}

function matchOpenApiLayout(
  upload: UploadLayoutSummaryLike,
  openApiLayouts: readonly NormalizedOpenApiLayout[],
): NormalizedOpenApiLayout | undefined {
  if (upload.layoutId !== undefined && upload.layoutId.length > 0) {
    return openApiLayouts.find((l) => l.layoutId === upload.layoutId);
  }
  return (
    openApiLayouts.find((l) => l.name === upload.name && l.isPaper === upload.isPaper) ??
    openApiLayouts.find((l) => l.name === upload.name)
  );
}

export function hasBuildingOpenApiLayouts(body: unknown): boolean {
  const root = asRecord(body);
  if (!root || !Array.isArray(root.layouts)) {
    return false;
  }
  for (const raw of root.layouts) {
    const obj = asRecord(raw);
    if (!obj) {
      continue;
    }
    const state = readString(obj.conversionState) ?? readString(obj.conversion_state) ?? '';
    if (state === 'building') {
      return true;
    }
  }
  return false;
}

export function attachOpenApiLayoutExtents<T extends UploadLayoutSummaryLike>(
  uploadLayouts: readonly T[],
  openApiLayouts: readonly NormalizedOpenApiLayout[],
): Array<
  T & {
    primCount: number;
    conversionState: string | null;
    originWcs: [number, number] | null;
    bboxWcs: [number, number, number, number] | null;
  }
> {
  return uploadLayouts.map((layout) => {
    const matched = matchOpenApiLayout(layout, openApiLayouts);
    const hasValidMatchedPrimCount =
      matched !== undefined && Number.isInteger(matched.primCount) && matched.primCount >= 0;
    return {
      ...layout,
      primCount: hasValidMatchedPrimCount ? matched.primCount : layout.primCount,
      conversionState: matched ? matched.conversionState : (layout.conversionState ?? null),
      originWcs: matched?.originWcs ?? null,
      bboxWcs: matched?.bboxWcs ?? null,
    };
  });
}

export function validateOpenApiLayoutsResponse(
  httpStatus: number,
  body: unknown,
  uploadLayouts: readonly UploadLayoutSummaryLike[],
  options: OpenApiValidationOptions = {},
): OpenApiLayoutsValidationResult {
  const failures: string[] = [];
  const maxSpan = options.maxBboxSpan ?? DEFAULT_MAX_BBOX_SPAN;

  if (httpStatus !== 200) {
    failures.push(`OpenAPI layouts endpoint returned HTTP ${httpStatus} (expected 200)`);
    return { ok: false, failures, layouts: [] };
  }

  const root = asRecord(body);
  if (!root || !Array.isArray(root.layouts)) {
    failures.push('OpenAPI layouts response missing layouts array');
    return { ok: false, failures, layouts: [] };
  }

  const layouts: NormalizedOpenApiLayout[] = [];
  for (let i = 0; i < root.layouts.length; i += 1) {
    const normalized = normalizeOpenApiLayout(root.layouts[i], i);
    if (!normalized) {
      failures.push(`OpenAPI layout entry at index ${i} is not an object`);
      continue;
    }
    layouts.push(normalized);
  }

  if (layouts.length !== uploadLayouts.length) {
    failures.push(
      `OpenAPI layouts count mismatch: upload=${uploadLayouts.length}, openapi=${layouts.length}`,
    );
  }

  for (let i = 0; i < uploadLayouts.length; i += 1) {
    const upload = uploadLayouts[i]!;
    const matched = matchOpenApiLayout(upload, layouts);

    if (!matched) {
      failures.push(`OpenAPI layouts missing upload layout "${upload.name}"`);
      continue;
    }

    if (matched.name !== upload.name) {
      failures.push(
        `OpenAPI layout "${upload.name}" name mismatch: upload="${upload.name}", openapi="${matched.name}"`,
      );
    }
    if (matched.isPaper !== upload.isPaper) {
      failures.push(
        `OpenAPI layout "${upload.name}" isPaper mismatch: upload=${upload.isPaper}, openapi=${matched.isPaper}`,
      );
    }
    if (upload.layoutIndex !== undefined && matched.layoutIndex !== upload.layoutIndex) {
      failures.push(
        `OpenAPI layout "${upload.name}" layoutIndex mismatch: upload=${upload.layoutIndex}, openapi=${matched.layoutIndex}`,
      );
    }

    const shouldCheckPrimCount =
      upload.conversionState === undefined ||
      upload.conversionState === null ||
      upload.conversionState === 'ready';
    if (shouldCheckPrimCount && matched.primCount !== upload.primCount) {
      failures.push(
        `OpenAPI layout "${upload.name}" prim_count mismatch: upload=${upload.primCount}, openapi=${matched.primCount}`,
      );
    }
  }

  for (const layout of layouts) {
    const label = layout.name || layout.layoutId || `index:${layout.layoutIndex}`;
    if (layout.conversionState !== 'ready') {
      failures.push(
        `OpenAPI layout "${label}" conversionState is "${layout.conversionState || 'missing'}" (expected "ready")`,
      );
      continue;
    }

    if (!Number.isInteger(layout.primCount) || layout.primCount < 0) {
      failures.push(
        `OpenAPI layout "${label}" has missing or invalid prim_count (expected non-negative integer)`,
      );
      continue;
    }

    if (layout.primCount === 0) {
      continue;
    }

    if (!layout.originWcs) {
      failures.push(`OpenAPI layout "${label}" missing or non-finite origin_wcs (expected 2 finite numbers)`);
    }

    if (!layout.bboxWcs) {
      failures.push(`OpenAPI layout "${label}" missing or non-finite bbox_wcs (expected 4 finite numbers)`);
      continue;
    }

    const [minX, minY, maxX, maxY] = layout.bboxWcs;
    if (minX > maxX || minY > maxY) {
      failures.push(
        `OpenAPI layout "${label}" has inverted bbox_wcs [${minX}, ${minY}, ${maxX}, ${maxY}]`,
      );
      continue;
    }

    const width = maxX - minX;
    const height = maxY - minY;
    if (!Number.isFinite(width) || !Number.isFinite(height) || width >= maxSpan || height >= maxSpan) {
      failures.push(
        `OpenAPI layout "${label}" bbox_wcs span out of bounds (width=${width}, height=${height}, maxSpan=${maxSpan})`,
      );
    }
  }

  return {
    ok: failures.length === 0,
    failures,
    layouts,
  };
}

export interface CorpusExpectationRule {
  expectedLayoutCount?: number;
  requiredLayouts?: string[];
  minPrimCount?: number;
  maxBboxWidth?: number;
  maxBboxHeight?: number;
}

export interface CorpusExpectationEntry extends CorpusExpectationRule {
  relativePath?: string;
  sha256?: string;
}

export interface CorpusExpectationsManifest {
  byRelativePath?: Record<string, CorpusExpectationRule>;
  bySha256?: Record<string, CorpusExpectationRule>;
  entries?: CorpusExpectationEntry[];
}

export type CorpusExpectationsInput =
  | CorpusExpectationsManifest
  | Record<string, CorpusExpectationRule>;

export interface EvaluatedLayoutSummary {
  name: string;
  isPaper: boolean;
  primCount: number;
  bboxWcs?: [number, number, number, number] | null;
}

export interface CorpusExpectationSubject {
  relativePath: string;
  sha256?: string | null;
  layouts: readonly EvaluatedLayoutSummary[];
}

export const CORPUS_EXPECTATIONS_FILENAME = 'corpus-expectations.json';

const SHA256_HEX_RE = /^[0-9a-f]{64}$/i;

export function normalizeRelativeCorpusPath(relativePath: string): string {
  return relativePath.replaceAll('\\', '/').replace(/^\.\//, '');
}

export function filterDiscoveredCorpusFiles(
  files: readonly string[],
  rootDir: string,
  filter: string,
): string[] {
  const trimmed = filter.trim();
  if (trimmed.length === 0) {
    return [...files];
  }

  const needle = normalizeRelativeCorpusPath(trimmed).toLowerCase();
  return files.filter((filePath) => {
    const rel = rootDir.length > 0 ? path.relative(rootDir, filePath) : filePath;
    const normalized = normalizeRelativeCorpusPath(rel).toLowerCase();
    return normalized.includes(needle);
  });
}

function parseExpectationRule(raw: unknown): CorpusExpectationRule | null {
  const obj = asRecord(raw);
  if (!obj) {
    return null;
  }

  const rule: CorpusExpectationRule = {};
  const expectedLayoutCount = readFiniteNumber(obj.expectedLayoutCount);
  if (expectedLayoutCount !== null) {
    rule.expectedLayoutCount = expectedLayoutCount;
  }
  if (Array.isArray(obj.requiredLayouts)) {
    rule.requiredLayouts = obj.requiredLayouts.filter(
      (item): item is string => typeof item === 'string' && item.length > 0,
    );
  }
  const minPrimCount = readFiniteNumber(obj.minPrimCount);
  if (minPrimCount !== null) {
    rule.minPrimCount = minPrimCount;
  }
  const maxBboxWidth = readFiniteNumber(obj.maxBboxWidth);
  if (maxBboxWidth !== null) {
    rule.maxBboxWidth = maxBboxWidth;
  }
  const maxBboxHeight = readFiniteNumber(obj.maxBboxHeight);
  if (maxBboxHeight !== null) {
    rule.maxBboxHeight = maxBboxHeight;
  }
  return rule;
}

function normalizeExpectationsManifest(raw: unknown): CorpusExpectationsManifest {
  const root = asRecord(raw);
  if (!root) {
    throw new Error(`${CORPUS_EXPECTATIONS_FILENAME} must contain a JSON object`);
  }

  const byRelativePath: Record<string, CorpusExpectationRule> = {};
  const bySha256: Record<string, CorpusExpectationRule> = {};
  const entries: CorpusExpectationEntry[] = [];

  const structuredKeys = new Set(['byRelativePath', 'bySha256', 'entries']);
  const hasStructuredKeys = Object.keys(root).some((k) => structuredKeys.has(k));

  if (hasStructuredKeys) {
    const relMap = asRecord(root.byRelativePath);
    if (relMap) {
      for (const [key, value] of Object.entries(relMap)) {
        const rule = parseExpectationRule(value);
        if (rule) {
          byRelativePath[normalizeRelativeCorpusPath(key)] = rule;
        }
      }
    }

    const shaMap = asRecord(root.bySha256);
    if (shaMap) {
      for (const [key, value] of Object.entries(shaMap)) {
        const rule = parseExpectationRule(value);
        if (rule) {
          bySha256[key.trim().toLowerCase()] = rule;
        }
      }
    }

    if (Array.isArray(root.entries)) {
      for (const item of root.entries) {
        const obj = asRecord(item);
        const rule = parseExpectationRule(obj);
        if (!obj || !rule) {
          continue;
        }
        const entry: CorpusExpectationEntry = { ...rule };
        const rel = readString(obj.relativePath);
        if (rel && rel.trim().length > 0) {
          entry.relativePath = normalizeRelativeCorpusPath(rel.trim());
        }
        const sha = readString(obj.sha256);
        if (sha && sha.trim().length > 0) {
          entry.sha256 = sha.trim().toLowerCase();
        }
        if (entry.relativePath || entry.sha256) {
          entries.push(entry);
        }
      }
    }
  } else {
    for (const [key, value] of Object.entries(root)) {
      const rule = parseExpectationRule(value);
      if (!rule) {
        continue;
      }
      const trimmedKey = key.trim();
      if (SHA256_HEX_RE.test(trimmedKey)) {
        bySha256[trimmedKey.toLowerCase()] = rule;
      } else {
        byRelativePath[normalizeRelativeCorpusPath(trimmedKey)] = rule;
      }
    }
  }

  const manifest: CorpusExpectationsManifest = {};
  if (Object.keys(byRelativePath).length > 0) {
    manifest.byRelativePath = byRelativePath;
  }
  if (Object.keys(bySha256).length > 0) {
    manifest.bySha256 = bySha256;
  }
  if (entries.length > 0) {
    manifest.entries = entries;
  }
  return manifest;
}

export function loadCorpusExpectations(externalDir: string): CorpusExpectationsManifest | null {
  if (!externalDir) {
    return null;
  }
  const sidecarPath = path.join(externalDir, CORPUS_EXPECTATIONS_FILENAME);
  if (!fs.existsSync(sidecarPath)) {
    return null;
  }
  const rawText = fs.readFileSync(sidecarPath, 'utf8');
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawText);
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(`Failed to parse ${CORPUS_EXPECTATIONS_FILENAME}: ${detail}`);
  }
  return normalizeExpectationsManifest(parsed);
}

function collectMatchingRules(
  manifest: CorpusExpectationsManifest,
  normalizedRelPath: string,
  normalizedSha256: string | null,
): Array<{ source: string; rule: CorpusExpectationRule }> {
  const matched: Array<{ source: string; rule: CorpusExpectationRule }> = [];
  const lowerRel = normalizedRelPath.toLowerCase();

  if (manifest.byRelativePath) {
    const exact = manifest.byRelativePath[normalizedRelPath];
    if (exact) {
      matched.push({ source: `relativePath:${normalizedRelPath}`, rule: exact });
    } else {
      for (const [key, rule] of Object.entries(manifest.byRelativePath)) {
        if (normalizeRelativeCorpusPath(key).toLowerCase() === lowerRel) {
          matched.push({ source: `relativePath:${key}`, rule });
          break;
        }
      }
    }
  }

  if (normalizedSha256 && manifest.bySha256) {
    const shaRule =
      manifest.bySha256[normalizedSha256] ??
      Object.entries(manifest.bySha256).find(
        ([k]) => k.trim().toLowerCase() === normalizedSha256,
      )?.[1];
    if (shaRule) {
      matched.push({ source: `sha256:${normalizedSha256.slice(0, 12)}`, rule: shaRule });
    }
  }

  if (manifest.entries) {
    for (const entry of manifest.entries) {
      const relMatches =
        entry.relativePath !== undefined &&
        normalizeRelativeCorpusPath(entry.relativePath).toLowerCase() === lowerRel;
      const shaMatches =
        normalizedSha256 !== null &&
        entry.sha256 !== undefined &&
        entry.sha256.trim().toLowerCase() === normalizedSha256;
      if (relMatches || shaMatches) {
        const label = relMatches
          ? `relativePath:${entry.relativePath}`
          : `sha256:${(entry.sha256 ?? '').slice(0, 12)}`;
        matched.push({ source: label, rule: entry });
      }
    }
  }

  return matched;
}

export function evaluateCorpusExpectations(
  manifestInput: CorpusExpectationsInput | null,
  subject: CorpusExpectationSubject,
): string[] {
  if (!manifestInput) {
    return [];
  }

  const manifest = normalizeExpectationsManifest(manifestInput);
  const normalizedRel = normalizeRelativeCorpusPath(subject.relativePath);
  const normalizedSha =
    typeof subject.sha256 === 'string' && subject.sha256.trim().length > 0
      ? subject.sha256.trim().toLowerCase()
      : null;

  const matchedRules = collectMatchingRules(manifest, normalizedRel, normalizedSha);
  if (matchedRules.length === 0) {
    return [];
  }

  const failures: string[] = [];
  const totalPrimCount = subject.layouts.reduce((acc, l) => acc + l.primCount, 0);
  const layoutsWithBbox = subject.layouts.filter(
    (l): l is EvaluatedLayoutSummary & { bboxWcs: [number, number, number, number] } =>
      Array.isArray(l.bboxWcs) && l.bboxWcs.length === 4,
  );

  for (const { source, rule } of matchedRules) {
    if (
      rule.expectedLayoutCount !== undefined &&
      subject.layouts.length !== rule.expectedLayoutCount
    ) {
      failures.push(
        `expectation (${source}) expectedLayoutCount=${rule.expectedLayoutCount}, got ${subject.layouts.length}`,
      );
    }

    if (rule.requiredLayouts && rule.requiredLayouts.length > 0) {
      const actualNames = new Set(subject.layouts.map((l) => l.name));
      const missing = rule.requiredLayouts.filter((name) => !actualNames.has(name));
      if (missing.length > 0) {
        failures.push(
          `expectation (${source}) requiredLayouts missing: ${missing.join(', ')}`,
        );
      }
    }

    if (rule.minPrimCount !== undefined && totalPrimCount < rule.minPrimCount) {
      failures.push(
        `expectation (${source}) minPrimCount=${rule.minPrimCount}, got total=${totalPrimCount}`,
      );
    }

    if (rule.maxBboxWidth !== undefined) {
      if (layoutsWithBbox.length === 0) {
        failures.push(
          `expectation (${source}) maxBboxWidth=${rule.maxBboxWidth} could not be verified: no layout reported bboxWcs`,
        );
      } else {
        for (const layout of layoutsWithBbox) {
          const width = layout.bboxWcs[2] - layout.bboxWcs[0];
          if (!Number.isFinite(width) || width > rule.maxBboxWidth) {
            failures.push(
              `expectation (${source}) maxBboxWidth=${rule.maxBboxWidth} exceeded on layout "${layout.name}": width=${width}`,
            );
          }
        }
      }
    }

    if (rule.maxBboxHeight !== undefined) {
      if (layoutsWithBbox.length === 0) {
        failures.push(
          `expectation (${source}) maxBboxHeight=${rule.maxBboxHeight} could not be verified: no layout reported bboxWcs`,
        );
      } else {
        for (const layout of layoutsWithBbox) {
          const height = layout.bboxWcs[3] - layout.bboxWcs[1];
          if (!Number.isFinite(height) || height > rule.maxBboxHeight) {
            failures.push(
              `expectation (${source}) maxBboxHeight=${rule.maxBboxHeight} exceeded on layout "${layout.name}": height=${height}`,
            );
          }
        }
      }
    }
  }

  return failures;
}
