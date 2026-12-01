import type { BackgroundTheme } from './types.js';

/**
 * Dynamic diagonal anti-screenshot / print watermark configuration (`B-17`).
 *
 * Defaults to `enabled: false` so unconfigured workspaces keep pixel-identical CAD rendering.
 * When `enforced: true` (server `XCAD_WATERMARK_FORCE=true` or signed `Bearer` claim),
 * the watermark is strictly non-bypassable across live preview, `captureViewport`, and print.
 */
export interface WatermarkConfig {
  enabled: boolean;
  enforced: boolean;
  template: string;
  user: string;
  role: string;
  docTitle: string;
  rev: string;
  date: string;
  angleDeg: number;
  spacingX: number;
  spacingY: number;
  opacity: number;
  fontSizePx: number;
  fontFamily: string;
  theme: BackgroundTheme;
}

export interface WatermarkRenderResult {
  rendered: boolean;
  effectiveEnabled: boolean;
  enforced: boolean;
  text: string;
  tileCount: number;
  color: string;
}

export const DEFAULT_WATERMARK_TEMPLATE = '{user} · {role} · {docTitle} · {rev} · {date}';
export const ENFORCED_WATERMARK_MIN_OPACITY = 0.08;
export const ENFORCED_WATERMARK_FALLBACK_TEXT = 'xCAD Protected';

export const DEFAULT_WATERMARK_CONFIG: Readonly<WatermarkConfig> = Object.freeze({
  enabled: false,
  enforced: false,
  template: DEFAULT_WATERMARK_TEMPLATE,
  user: '',
  role: '',
  docTitle: '',
  rev: '',
  date: '',
  angleDeg: -28,
  spacingX: 320,
  spacingY: 180,
  opacity: 0.16,
  fontSizePx: 14,
  fontFamily: 'system-ui, -apple-system, sans-serif',
  theme: 'dark',
});

function clampFinite(value: number | undefined, fallback: number, min: number, max: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return fallback;
  }
  return Math.min(max, Math.max(min, value));
}

/**
 * Formats the watermark label by expanding `{user}`, `{role}`, `{docTitle}`, `{rev}`, and `{date}`
 * while cleanly collapsing empty dot-separated segments so missing fields leave no dangling `·`.
 */
export function formatWatermarkText(config: Partial<WatermarkConfig>): string {
  const template =
    typeof config.template === 'string' && config.template.trim().length > 0
      ? config.template
      : DEFAULT_WATERMARK_TEMPLATE;

  const vars: Record<string, string> = {
    user: (config.user ?? '').trim(),
    role: (config.role ?? '').trim(),
    docTitle: (config.docTitle ?? '').trim(),
    rev: (config.rev ?? '').trim(),
    date: (config.date ?? '').trim(),
  };

  const expanded = template.replace(/\{(user|role|docTitle|rev|date)\}/g, (_m, key: string) => {
    return vars[key] ?? '';
  });

  if (expanded.includes('·')) {
    return expanded
      .split('·')
      .map((part) => part.trim())
      .filter((part) => part.length > 0)
      .join(' · ');
  }
  return expanded.trim();
}

/**
 * Resolves the effective watermark configuration, guaranteeing that when `enforcedLock`
 * (or `config.enforced`) is `true`, no client option can disable or zero-out the watermark.
 */
export function resolveEffectiveWatermarkConfig(
  config: Partial<WatermarkConfig> = {},
  enforcedLock = false,
): WatermarkConfig {
  const enforced = Boolean(enforcedLock || config.enforced);
  const minOpacity = enforced ? ENFORCED_WATERMARK_MIN_OPACITY : 0.04;
  const opacity = clampFinite(config.opacity, DEFAULT_WATERMARK_CONFIG.opacity, minOpacity, 0.5);
  const angleDeg = clampFinite(config.angleDeg, DEFAULT_WATERMARK_CONFIG.angleDeg, -85, 85);
  const spacingX = clampFinite(config.spacingX, DEFAULT_WATERMARK_CONFIG.spacingX, 120, 960);
  const spacingY = clampFinite(config.spacingY, DEFAULT_WATERMARK_CONFIG.spacingY, 80, 640);
  const fontSizePx = clampFinite(config.fontSizePx, DEFAULT_WATERMARK_CONFIG.fontSizePx, 10, 36);
  const theme: BackgroundTheme =
    config.theme === 'light' || config.theme === 'gray' || config.theme === 'dark'
      ? config.theme
      : DEFAULT_WATERMARK_CONFIG.theme;
  const fontFamily =
    typeof config.fontFamily === 'string' && config.fontFamily.trim().length > 0
      ? config.fontFamily.trim()
      : DEFAULT_WATERMARK_CONFIG.fontFamily;

  return {
    enabled: enforced ? true : Boolean(config.enabled ?? DEFAULT_WATERMARK_CONFIG.enabled),
    enforced,
    template:
      typeof config.template === 'string' && config.template.trim().length > 0
        ? config.template
        : DEFAULT_WATERMARK_TEMPLATE,
    user: config.user ?? '',
    role: config.role ?? '',
    docTitle: config.docTitle ?? '',
    rev: config.rev ?? '',
    date: config.date ?? '',
    angleDeg,
    spacingX,
    spacingY,
    opacity,
    fontSizePx,
    fontFamily,
    theme,
  };
}

/**
 * Computes a theme-aware RGBA fill color string for the diagonal watermark grid.
 */
export function resolveWatermarkFillStyle(theme: BackgroundTheme, opacity: number): string {
  const a = Number(opacity.toFixed(3));
  if (theme === 'light') {
    return `rgba(20, 23, 31, ${a})`;
  }
  if (theme === 'gray') {
    return `rgba(238, 241, 245, ${a})`;
  }
  return `rgba(242, 244, 248, ${a})`;
}

/**
 * Renders the staggered diagonal watermark grid onto a 2D canvas context.
 * Shared across live preview overlay (`watermark-overlay-canvas`), offscreen `captureViewport`,
 * and browser print composition to guarantee 3-way visual parity (`B-17`).
 */
export function renderWatermarkGrid(
  ctx2d: CanvasRenderingContext2D,
  width: number,
  height: number,
  config: Partial<WatermarkConfig> = {},
  enforcedLock = false,
): WatermarkRenderResult {
  const effective = resolveEffectiveWatermarkConfig(config, enforcedLock);
  let text = formatWatermarkText(effective);
  if (!text && effective.enforced) {
    text = ENFORCED_WATERMARK_FALLBACK_TEXT;
  }
  const color = resolveWatermarkFillStyle(effective.theme, effective.opacity);

  if (!effective.enabled || !text || width <= 0 || height <= 0) {
    return {
      rendered: false,
      effectiveEnabled: effective.enabled,
      enforced: effective.enforced,
      text,
      tileCount: 0,
      color,
    };
  }

  const angleRad = (effective.angleDeg * Math.PI) / 180;
  const halfDiag = Math.ceil(Math.hypot(width, height) * 0.5) + effective.spacingX;

  ctx2d.save();
  try {
    ctx2d.translate(width * 0.5, height * 0.5);
    ctx2d.rotate(angleRad);
    ctx2d.fillStyle = color;
    ctx2d.font = `400 ${effective.fontSizePx}px ${effective.fontFamily}`;
    ctx2d.textAlign = 'center';
    ctx2d.textBaseline = 'middle';

    let tileCount = 0;
    let rowIdx = 0;
    for (let y = -halfDiag; y <= halfDiag; y += effective.spacingY) {
      const xOffset = (rowIdx & 1) === 1 ? effective.spacingX * 0.5 : 0;
      for (let x = -halfDiag + xOffset; x <= halfDiag; x += effective.spacingX) {
        ctx2d.fillText(text, x, y);
        tileCount += 1;
      }
      rowIdx += 1;
    }

    return {
      rendered: true,
      effectiveEnabled: true,
      enforced: effective.enforced,
      text,
      tileCount,
      color,
    };
  } finally {
    ctx2d.restore();
  }
}
