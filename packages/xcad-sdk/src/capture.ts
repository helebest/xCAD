import type { BackgroundTheme } from './types.js';
import {
  renderWatermarkGrid,
  type WatermarkConfig,
} from './watermark.js';

export type CaptureScope = 'current' | 'extents' | 'window';
export type CapturePlotStyle = 'color' | 'monochrome';

export interface CaptureViewportOptions {
  /** Output region: current viewport, full drawing extents, or explicit WCS window crop. */
  scope?: CaptureScope;
  /** Explicit Layout-World crop rectangle `[minX, minY, maxX, maxY]` when `scope === 'window'`. */
  windowBboxWcs?: readonly [number, number, number, number];
  /** Target output width in pixels (clamped proportionally to `min(MAX_RENDERBUFFER_SIZE, 4096)`). */
  width?: number;
  /** Target output height in pixels (clamped proportionally to `min(MAX_RENDERBUFFER_SIZE, 4096)`). */
  height?: number;
  /** Target longest-edge dimension in pixels (`max(width, height) === maxDimension`, clamped to `4096`). */
  maxDimension?: number;
  /** Original CAD color or pure monochrome black-ink-on-white-paper plot style (`O-02`). */
  plotStyle?: CapturePlotStyle;
  /** Optional light-paper background override even when rendering in color plot style. */
  paperThemeOverride?: 'light';
  /** Exclude layers whose `plottable` flag is `false` (e.g., `DEFPOINTS`) during capture. */
  plottableOnly?: boolean;
  /** Include 2D review markups overlay in the composite output. Defaults to `true`. */
  includeMarkups?: boolean;
  /** Include 2D precision measurements overlay in the composite output. Defaults to `true`. */
  includeMeasurements?: boolean;
  /**
   * Include `B-17` diagonal watermark in the composite output.
   * Note: When the server or Bearer token enforces watermarking (`watermarkEnforced: true`),
   * passing `includeWatermark: false` is ignored and the watermark is ALWAYS rendered.
   */
  includeWatermark?: boolean;
  /** Override watermark settings (merged with viewer watermark state; cannot disable enforced lock). */
  watermark?: Partial<WatermarkConfig>;
  /** Output image MIME type (`image/png` default). */
  mimeType?: 'image/png' | 'image/jpeg' | 'image/webp';
  /** Encoder quality (`0..1`) for lossy formats. */
  quality?: number;
}

export interface CaptureViewportResult {
  width: number;
  height: number;
  blob: Blob | null;
  dataUrl: string;
  bitmap: ImageBitmap | null;
  pixels: Uint8ClampedArray;
  watermarkApplied: boolean;
}

export interface CompositeCaptureOptions {
  includeMarkups?: boolean;
  includeMeasurements?: boolean;
  includeWatermark?: boolean;
  watermarkEnforced?: boolean;
  watermarkConfig?: Partial<WatermarkConfig>;
  /** Effective background theme for watermark contrast (`'light'` when monochrome/paper-white). */
  effectiveTheme?: BackgroundTheme;
  drawMarkups?: (ctx2d: CanvasRenderingContext2D, width: number, height: number) => void;
  drawMeasurements?: (ctx2d: CanvasRenderingContext2D, width: number, height: number) => void;
}

/**
 * Proportionally clamps `(requestedWidth, requestedHeight)` within `[1, maxDim]` so
 * high-DPI captures never exceed WebGL2 `MAX_RENDERBUFFER_SIZE` or `4096` px.
 */
export function resolveCaptureDimensions(
  requestedWidth: number,
  requestedHeight: number,
  maxDim = 4096,
): { width: number; height: number } {
  const cap = Math.max(1, Math.min(4096, Math.floor(maxDim)));
  let w = Math.max(1, Math.floor(requestedWidth));
  let h = Math.max(1, Math.floor(requestedHeight));
  if (w > cap || h > cap) {
    const scale = cap / Math.max(w, h);
    w = Math.max(1, Math.floor(w * scale));
    h = Math.max(1, Math.floor(h * scale));
  }
  return { width: w, height: h };
}

/**
 * Layers captured WebGL2 CAD/compare RGBA pixels + 2D vector markups + measurements +
 * `B-17` diagonal watermark onto a 2D canvas context.
 *
 * Strictly enforces the non-bypassable watermark lock when `options.watermarkEnforced` is `true`
 * (or `options.watermarkConfig?.enforced` is `true`), ignoring `includeWatermark: false`.
 */
export function composeCapturedImage(
  ctx2d: CanvasRenderingContext2D,
  baseRgba: { width: number; height: number; pixels: Uint8ClampedArray },
  options: CompositeCaptureOptions = {},
): { width: number; height: number; watermarkApplied: boolean } {
  const { width, height, pixels } = baseRgba;

  const imgData =
    typeof ImageData !== 'undefined'
      ? new ImageData(new Uint8ClampedArray(pixels), width, height)
      : ({ width, height, data: pixels } as unknown as ImageData);
  ctx2d.putImageData(imgData, 0, 0);

  if (options.includeMarkups !== false && options.drawMarkups) {
    ctx2d.save();
    try {
      options.drawMarkups(ctx2d, width, height);
    } finally {
      ctx2d.restore();
    }
  }

  if (options.includeMeasurements !== false && options.drawMeasurements) {
    ctx2d.save();
    try {
      options.drawMeasurements(ctx2d, width, height);
    } finally {
      ctx2d.restore();
    }
  }

  const enforced = Boolean(options.watermarkEnforced || options.watermarkConfig?.enforced);
  const shouldWatermark = enforced || Boolean(options.includeWatermark ?? options.watermarkConfig?.enabled);

  let watermarkApplied = false;
  if (shouldWatermark) {
    const wmRes = renderWatermarkGrid(
      ctx2d,
      width,
      height,
      {
        ...options.watermarkConfig,
        enabled: true,
        enforced,
        theme: options.effectiveTheme ?? options.watermarkConfig?.theme ?? 'light',
      },
      enforced,
    );
    watermarkApplied = wmRes.rendered;
  }

  return { width, height, watermarkApplied };
}

/**
 * Converts a composited HTMLCanvasElement into `{ width, height, blob, dataUrl, bitmap, pixels, watermarkApplied }`.
 */
export async function finalizeCaptureCanvas(
  canvas: HTMLCanvasElement,
  fallbackPixels: Uint8ClampedArray,
  watermarkApplied: boolean,
  mimeType: 'image/png' | 'image/jpeg' | 'image/webp' = 'image/png',
  quality?: number,
  watermarkEnforced = false,
): Promise<CaptureViewportResult> {
  const width = canvas.width;
  const height = canvas.height;
  const mustReadWatermarked = watermarkApplied || watermarkEnforced;

  let pixels: Uint8ClampedArray | null = null;
  let readbackError: unknown = null;
  try {
    const ctx = canvas.getContext('2d');
    if (ctx && typeof ctx.getImageData === 'function') {
      const read = ctx.getImageData(0, 0, width, height);
      if (read?.data && read.data.length === width * height * 4) {
        pixels = read.data;
      }
    }
  } catch (err) {
    readbackError = err;
  }

  if (!pixels) {
    if (mustReadWatermarked) {
      throw new Error(
        `Failed to read back watermarked capture pixels from 2D canvas${readbackError instanceof Error ? `: ${readbackError.message}` : ''}`,
      );
    }
    pixels = fallbackPixels;
  }

  let dataUrl = '';
  try {
    if (typeof canvas.toDataURL === 'function') {
      dataUrl = canvas.toDataURL(mimeType, quality);
    }
  } catch {
    dataUrl = '';
  }

  let blob: Blob | null = null;
  if (typeof canvas.toBlob === 'function') {
    blob = await new Promise<Blob | null>((resolve) => {
      try {
        canvas.toBlob((b) => resolve(b), mimeType, quality);
      } catch {
        resolve(null);
      }
    });
  }

  let bitmap: ImageBitmap | null = null;
  if (typeof createImageBitmap === 'function') {
    try {
      bitmap = await createImageBitmap(canvas);
    } catch {
      bitmap = null;
    }
  }

  return {
    width,
    height,
    blob,
    dataUrl,
    bitmap,
    pixels,
    watermarkApplied,
  };
}
