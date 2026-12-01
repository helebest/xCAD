import { describe, expect, it, vi } from 'vitest';
import {
  DEFAULT_WATERMARK_CONFIG,
  formatWatermarkText,
  renderWatermarkGrid,
  resolveEffectiveWatermarkConfig,
  type WatermarkConfig,
} from './watermark.js';

function createMockCtx2d() {
  const calls: Array<{ op: string; args: unknown[] }> = [];
  const ctx = {
    save: vi.fn(() => calls.push({ op: 'save', args: [] })),
    restore: vi.fn(() => calls.push({ op: 'restore', args: [] })),
    translate: vi.fn((x: number, y: number) => calls.push({ op: 'translate', args: [x, y] })),
    rotate: vi.fn((rad: number) => calls.push({ op: 'rotate', args: [rad] })),
    fillText: vi.fn((text: string, x: number, y: number) =>
      calls.push({ op: 'fillText', args: [text, x, y] }),
    ),
    clearRect: vi.fn((x: number, y: number, w: number, h: number) =>
      calls.push({ op: 'clearRect', args: [x, y, w, h] }),
    ),
    fillStyle: '' as string,
    font: '' as string,
    textAlign: '' as CanvasTextAlign,
    textBaseline: '' as CanvasTextBaseline,
    globalAlpha: 1,
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, raw: ctx, calls };
}

describe('B-17 dynamic diagonal watermark (watermark.ts)', () => {
  it('defaults to enabled=false and angleDeg=-28 without polluting canvas when disabled', () => {
    expect(DEFAULT_WATERMARK_CONFIG.enabled).toBe(false);
    expect(DEFAULT_WATERMARK_CONFIG.angleDeg).toBe(-28);

    const { ctx, raw } = createMockCtx2d();
    const res = renderWatermarkGrid(ctx, 1280, 720, { enabled: false });
    expect(res.rendered).toBe(false);
    expect(res.effectiveEnabled).toBe(false);
    expect(res.tileCount).toBe(0);
    expect(raw.fillText).not.toHaveBeenCalled();
  });

  it('expands template variables and collapses empty segments cleanly', () => {
    const text = formatWatermarkText({
      user: '王工',
      role: 'reviewer',
      docTitle: 'A-101 平面图',
      rev: 'V2',
      date: '2026-12-01',
    });
    expect(text).toBe('王工 · reviewer · A-101 平面图 · V2 · 2026-12-01');

    const partial = formatWatermarkText({
      user: '李工',
      role: '',
      docTitle: '结构图',
      rev: '',
      date: '2026-12-01',
    });
    expect(partial).toBe('李工 · 结构图 · 2026-12-01');
  });

  it('renders staggered -28deg grid with theme-adapted contrast on dark/gray/light backgrounds', () => {
    const darkMock = createMockCtx2d();
    const darkRes = renderWatermarkGrid(darkMock.ctx, 800, 600, {
      enabled: true,
      theme: 'dark',
      user: 'Alice',
      role: 'reviewer',
      docTitle: 'Plan.dwg',
      rev: 'V1',
      date: '2026-12-01',
    });
    expect(darkRes.rendered).toBe(true);
    expect(darkRes.tileCount).toBeGreaterThan(4);
    expect(darkMock.raw.rotate).toHaveBeenCalledWith((-28 * Math.PI) / 180);
    expect(darkRes.color).toContain('242, 244, 248');

    const grayMock = createMockCtx2d();
    const grayRes = renderWatermarkGrid(grayMock.ctx, 800, 600, {
      enabled: true,
      theme: 'gray',
      user: 'Alice',
    });
    expect(grayRes.color).toContain('238, 241, 245');

    const lightMock = createMockCtx2d();
    const lightRes = renderWatermarkGrid(lightMock.ctx, 800, 600, {
      enabled: true,
      theme: 'light',
      user: 'Alice',
    });
    expect(lightRes.color).toContain('20, 23, 31');
  });

  it('prevents bypassing watermark when enforced=true (even with enabled=false, opacity=0, or blank template)', () => {
    const attemptBypass: Partial<WatermarkConfig> = {
      enabled: false,
      opacity: 0,
      template: '   ',
      user: '',
      role: '',
      docTitle: '',
      rev: '',
      date: '',
    };
    const effective = resolveEffectiveWatermarkConfig(attemptBypass, true);
    expect(effective.enabled).toBe(true);
    expect(effective.enforced).toBe(true);
    expect(effective.opacity).toBeGreaterThanOrEqual(0.08);

    const { ctx, raw } = createMockCtx2d();
    const res = renderWatermarkGrid(ctx, 640, 480, { ...attemptBypass, enforced: true });
    expect(res.rendered).toBe(true);
    expect(res.effectiveEnabled).toBe(true);
    expect(res.text.length).toBeGreaterThan(0);
    expect(raw.fillText).toHaveBeenCalled();
  });
});
