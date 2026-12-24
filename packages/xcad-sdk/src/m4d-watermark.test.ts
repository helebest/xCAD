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

  it('middle-ellipsizes docTitle > 24 codepoints while preserving extension tail and leaves <= 24 untouched (F2)', () => {
    const exact24 = '12345678901234567890.dxf';
    expect(Array.from(exact24).length).toBe(24);
    expect(
      formatWatermarkText({
        user: '演示用户 1',
        docTitle: exact24,
        rev: 'V1',
        date: '2026-12-24',
      }),
    ).toBe(`演示用户 1 · ${exact24} · V1 · 2026-12-24`);

    const garage = formatWatermarkText({
      user: '演示用户 1',
      docTitle: '02_tangent_garage_proxy.dxf',
      rev: 'V1',
      date: '2026-12-24',
    });
    expect(garage).toBe('演示用户 1 · 02_tangent_ga…_proxy.dxf · V1 · 2026-12-24');

    const longCjkTitle =
      'xcad_synthetic_超高层钢框架主楼核心筒标准层柱网梁板配筋施工详图审核样本_rev03_extended_long_sheet.dxf';
    expect(Array.from(longCjkTitle).length).toBeGreaterThan(60);
    const cjkFormatted = formatWatermarkText({
      user: '张总工',
      role: '结构专业审核',
      docTitle: longCjkTitle,
      rev: 'V3',
      date: '2026-12-24',
    });
    const parts = cjkFormatted.split(' · ');
    expect(parts).toHaveLength(5);
    expect(Array.from(parts[2]!).length).toBe(24);
    expect(parts[2]!.endsWith('_sheet.dxf')).toBe(true);
    expect(parts[2]!.includes('…')).toBe(true);
  });

  it('measures watermark text width to prevent horizontal overlap (stepX >= measuredWidth + 84) with deterministic headless fallback (F1)', () => {
    const measuredWidth = 468.4;
    const fillCalls: Array<{ text: string; x: number; y: number }> = [];
    const fontAtMeasure: string[] = [];
    const ctxObj = {
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      measureText: vi.fn(() => {
        fontAtMeasure.push(ctxObj.font);
        return { width: measuredWidth } as TextMetrics;
      }),
      fillText: vi.fn((text: string, x: number, y: number) => {
        fillCalls.push({ text, x, y });
      }),
      fillStyle: '',
      font: '',
      textAlign: '' as CanvasTextAlign,
      textBaseline: '' as CanvasTextBaseline,
    };

    const res = renderWatermarkGrid(ctxObj as unknown as CanvasRenderingContext2D, 1280, 800, {
      enabled: true,
      user: '张总工',
      role: '结构专业审核',
      docTitle:
        'xcad_synthetic_超高层钢框架主楼核心筒标准层柱网梁板配筋施工详图审核样本_long_sheet.dxf',
      rev: 'V3',
      date: '2026-12-24',
      spacingX: 320,
      fontSizePx: 14,
    });
    expect(res.rendered).toBe(true);
    expect(ctxObj.measureText).toHaveBeenCalledTimes(1);
    expect(fontAtMeasure[0]).toContain('14px');

    // Group tiles by row y and verify horizontal stepX and odd-row half-step stagger
    const byRow = new Map<number, number[]>();
    for (const c of fillCalls) {
      const arr = byRow.get(c.y) ?? [];
      arr.push(c.x);
      byRow.set(c.y, arr);
    }
    const rows = Array.from(byRow.entries()).sort((a, b) => a[0] - b[0]);
    expect(rows.length).toBeGreaterThanOrEqual(4);

    const expectedStepX = Math.ceil(measuredWidth + 84); // 553
    const row0 = rows[0]![1];
    const row1 = rows[1]![1];
    expect(row0.length).toBeGreaterThanOrEqual(2);
    expect(row0[1]! - row0[0]!).toBe(expectedStepX);
    expect(row0[1]! - row0[0]! - measuredWidth).toBeGreaterThanOrEqual(84);
    expect(Math.abs(row1[0]! - row0[0]!)).toBeCloseTo(expectedStepX * 0.5, 5);

    // Deterministic fallback when headless/mock measureText returns 0
    const zeroCalls: Array<{ x: number; y: number }> = [];
    const zeroCtx = {
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      measureText: vi.fn(() => ({ width: 0 }) as TextMetrics),
      fillText: vi.fn((_text: string, x: number, y: number) => {
        zeroCalls.push({ x, y });
      }),
      fillStyle: '',
      font: '',
      textAlign: '' as CanvasTextAlign,
      textBaseline: '' as CanvasTextBaseline,
    };
    renderWatermarkGrid(zeroCtx as unknown as CanvasRenderingContext2D, 1280, 800, {
      enabled: true,
      user: '张总工',
      role: '结构专业审核',
      docTitle: '02_tangent_garage_proxy.dxf',
      rev: 'V1',
      date: '2026-12-24',
      spacingX: 320,
      fontSizePx: 14,
    });
    const zeroRow0Y = zeroCalls[0]!.y;
    const zeroRow0Xs = zeroCalls.filter((c) => c.y === zeroRow0Y).map((c) => c.x);
    expect(zeroRow0Xs.length).toBeGreaterThanOrEqual(2);
    // Fallback estimated width for this CJK+ASCII string is > 400px -> stepX must exceed 320px!
    expect(zeroRow0Xs[1]! - zeroRow0Xs[0]!).toBeGreaterThan(480);
  });

  it('anchors the watermark grid at canvas center (0, 0) so small 100x80 enforced captures always draw across center', () => {
    const coords: Array<[number, number]> = [];
    const smallCtx = {
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      measureText: vi.fn(() => ({ width: 300 }) as TextMetrics),
      fillText: vi.fn((_text: string, x: number, y: number) => {
        coords.push([x, y]);
      }),
      fillStyle: '',
      font: '',
      textAlign: '' as CanvasTextAlign,
      textBaseline: '' as CanvasTextBaseline,
    };

    const res = renderWatermarkGrid(
      smallCtx as unknown as CanvasRenderingContext2D,
      100,
      80,
      {
        enabled: false,
        enforced: true,
        user: '审图员A',
        docTitle: '02_tangent_garage_proxy.dxf',
        rev: 'V1',
        date: '2026-12-24',
      },
      true,
    );
    expect(res.rendered).toBe(true);
    expect(res.enforced).toBe(true);
    expect(coords.some(([x, y]) => x === 0 && y === 0)).toBe(true);
  });
});
