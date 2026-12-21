import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { expect, test, type Page } from '@playwright/test';

const recordMode = process.env.XCAD_RECORD_GOLDEN === '1';
const externalSamplesDir = process.env.XCAD_EXTERNAL_SAMPLES_DIR?.trim() ?? '';
const goldenBaselineDir = process.env.XCAD_GOLDEN_BASELINE_DIR?.trim() ?? '';
const windowScreenshotPath = process.env.XCAD_GOLDEN_WINDOW_SCREENSHOT?.trim() ?? '';

const CHANNEL_TOLERANCE = 2;
const MAX_DIFF_RATIO = 0.0001; // 0.01%

interface LayoutApiSummary {
  layoutId: string;
  layoutIndex: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
}

interface DrawingApiResponse {
  docId?: string;
  title?: string;
  sourceFormat?: string;
  layouts?: LayoutApiSummary[];
  error?: string;
  message?: string;
}

interface GoldenLayoutRecord {
  index: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  width: number;
  height: number;
  pngFile: string;
  pngSha256: string;
}

interface GoldenDrawingRecord {
  key: string;
  source: 'external' | 'fixture';
  fileSha256: string;
  sizeBytes: number;
  sourceFormat: string;
  layouts: GoldenLayoutRecord[];
}

interface GoldenManifest {
  version: number;
  recordedAt: string;
  drawings: GoldenDrawingRecord[];
}

interface DecodedRgbaImage {
  width: number;
  height: number;
  data: Buffer;
}

interface ParityLayoutComparison {
  layoutName: string;
  isPaper: boolean;
  baselinePrimCount: number;
  actualPrimCount: number;
  baselineNonBgPixels: number;
  width: number;
  height: number;
  totalPixels: number;
  diffPixels: number;
  diffRatio: number;
  maxChannelDelta: number;
  diffPng: string | null;
  passed: boolean;
  failureReason: string | null;
}

interface ParityDrawingComparison {
  key: string;
  sourceFormatExpected: string;
  sourceFormatActual: string | null;
  passed: boolean;
  failures: string[];
  layouts: ParityLayoutComparison[];
}

function discoverCadFilesRecursive(rootDir: string): string[] {
  const discovered: string[] = [];

  function walk(currentDir: string): void {
    const entries = fs.readdirSync(currentDir, { withFileTypes: true });
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (entry.name.startsWith('.')) {
        continue;
      }
      const fullPath = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        walk(fullPath);
      } else if (entry.isFile() && /\.(dwg|dxf)$/i.test(entry.name)) {
        discovered.push(fullPath);
      }
    }
  }

  walk(rootDir);
  discovered.sort((a, b) => {
    const relA = path.relative(rootDir, a).split(path.sep).join('/');
    const relB = path.relative(rootDir, b).split(path.sep).join('/');
    return relA < relB ? -1 : relA > relB ? 1 : 0;
  });
  return discovered;
}

function sha256Buffer(buf: Buffer): string {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function sanitizeSlug(input: string): string {
  const ascii = input
    .replaceAll('\\', '/')
    .replace(/[^a-zA-Z0-9._-]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 64);
  const hash = crypto.createHash('sha256').update(input).digest('hex').slice(0, 8);
  return `${ascii || 'item'}_${hash}`;
}

function crc32(buf: Buffer): number {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c ^= buf[i]!;
    for (let k = 0; k < 8; k += 1) {
      c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

function encodeRgbaPng(width: number, height: number, rgba: Buffer): Buffer {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowOut = y * (stride + 1);
    raw[rowOut] = 0; // filter None
    rgba.copy(raw, rowOut + 1, y * stride, (y + 1) * stride);
  }
  const idat = zlib.deflateSync(raw);
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return Buffer.concat([
    sig,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', idat),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function paethPredictor(a: number, b: number, c: number): number {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

function decodePngToRgba(pngBuf: Buffer): DecodedRgbaImage {
  const sig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  for (let i = 0; i < 8; i += 1) {
    if (pngBuf[i] !== sig[i]) {
      throw new Error('Invalid PNG signature');
    }
  }
  let offset = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  const idatParts: Buffer[] = [];

  while (offset + 8 <= pngBuf.length) {
    const length = pngBuf.readUInt32BE(offset);
    const type = pngBuf.toString('ascii', offset + 4, offset + 8);
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    if (dataEnd + 4 > pngBuf.length) {
      throw new Error(`Truncated PNG chunk ${type}`);
    }
    const data = pngBuf.subarray(dataStart, dataEnd);
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8]!;
      colorType = data[9]!;
      const interlace = data[12]!;
      if (bitDepth !== 8 || (colorType !== 6 && colorType !== 2) || interlace !== 0) {
        throw new Error(
          `Unsupported PNG format: bitDepth=${bitDepth} colorType=${colorType} interlace=${interlace}`,
        );
      }
    } else if (type === 'IDAT') {
      idatParts.push(data);
    } else if (type === 'IEND') {
      break;
    }
    offset = dataEnd + 4;
  }

  if (width <= 0 || height <= 0) {
    throw new Error('Missing PNG IHDR');
  }

  const inflated = zlib.inflateSync(Buffer.concat(idatParts));
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const unfilt = Buffer.alloc(stride * height);

  for (let y = 0; y < height; y += 1) {
    const filterType = inflated[y * (stride + 1)]!;
    const srcRow = y * (stride + 1) + 1;
    const dstRow = y * stride;
    for (let x = 0; x < stride; x += 1) {
      const rawByte = inflated[srcRow + x]!;
      const a = x >= bpp ? unfilt[dstRow + x - bpp]! : 0;
      const b = y > 0 ? unfilt[dstRow - stride + x]! : 0;
      const c = x >= bpp && y > 0 ? unfilt[dstRow - stride + x - bpp]! : 0;
      let recon = rawByte;
      if (filterType === 1) {
        recon = (rawByte + a) & 0xff;
      } else if (filterType === 2) {
        recon = (rawByte + b) & 0xff;
      } else if (filterType === 3) {
        recon = (rawByte + ((a + b) >> 1)) & 0xff;
      } else if (filterType === 4) {
        recon = (rawByte + paethPredictor(a, b, c)) & 0xff;
      } else if (filterType !== 0) {
        throw new Error(`Unsupported PNG filter ${filterType}`);
      }
      unfilt[dstRow + x] = recon;
    }
  }

  if (colorType === 6) {
    return { width, height, data: unfilt };
  }
  const rgba = Buffer.alloc(width * height * 4);
  for (let i = 0, j = 0; i < unfilt.length; i += 3, j += 4) {
    rgba[j] = unfilt[i]!;
    rgba[j + 1] = unfilt[i + 1]!;
    rgba[j + 2] = unfilt[i + 2]!;
    rgba[j + 3] = 255;
  }
  return { width, height, data: rgba };
}

async function waitForLayoutRenderStable(
  page: Page,
  getInFlightTileRequests: () => number,
): Promise<void> {
  await expect(page.getByTestId('loading-indicator')).toHaveCount(0, {
    timeout: 120_000,
  });

  // Wait for progressive tile streaming to complete all visible tiles.
  // Some drawings clip outlier extents on initial fit, leaving off-screen tiles unrequested
  // (`mounted < total` with 0 in-flight requests), so consider streaming settled when either
  // `mounted >= total` OR (`inFlightTileRequests === 0` and `mounted` is unchanged for >= 1500ms).
  let lastMounted = -1;
  let stableSinceMs = 0;
  await expect
    .poll(
      async () => {
        const readout = page.getByTestId('tile-progress-readout');
        if ((await readout.count()) === 0) {
          return true;
        }
        const text = ((await readout.first().textContent()) ?? '').trim();
        const match = text.match(/(\d+)\s*\/\s*(\d+)/);
        if (!match) {
          return true;
        }
        const mounted = Number(match[1]);
        const total = Number(match[2]);
        if (total === 0 || mounted >= total) {
          return true;
        }
        const inFlight = getInFlightTileRequests();
        const now = Date.now();
        if (inFlight > 0 || mounted !== lastMounted) {
          lastMounted = mounted;
          stableSinceMs = now;
          return false;
        }
        return now - stableSinceMs >= 1500;
      },
      { timeout: 120_000, intervals: [150, 250, 300] },
    )
    .toBe(true);

  await page.evaluate(async () => {
    if (document.fonts && document.fonts.ready) {
      await document.fonts.ready;
    }
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
    );
  });
}

async function captureCanvasPng(page: Page): Promise<{ width: number; height: number; png: Buffer }> {
  const result = await page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
    if (!canvas || canvas.width === 0 || canvas.height === 0) {
      throw new Error('cad-canvas missing or zero-sized');
    }
    const scratch = document.createElement('canvas');
    scratch.width = canvas.width;
    scratch.height = canvas.height;
    const ctx = scratch.getContext('2d', { willReadFrequently: true });
    if (!ctx) {
      throw new Error('2D scratch context unavailable');
    }
    ctx.drawImage(canvas, 0, 0);
    const dataUrl = scratch.toDataURL('image/png');
    return {
      width: canvas.width,
      height: canvas.height,
      base64: dataUrl.replace(/^data:image\/png;base64,/, ''),
    };
  });

  return {
    width: result.width,
    height: result.height,
    png: Buffer.from(result.base64, 'base64'),
  };
}

function collectTargetFiles(): Array<{ key: string; source: 'external' | 'fixture'; absPath: string }> {
  const targets: Array<{ key: string; source: 'external' | 'fixture'; absPath: string }> = [];

  const fixtureDir = path.resolve(
    import.meta.dirname,
    '..',
    'crates',
    'xcad-dwg-sandbox',
    'tests',
    'fixtures',
  );
  if (fs.existsSync(fixtureDir)) {
    for (const absPath of discoverCadFilesRecursive(fixtureDir)) {
      const rel = path.relative(fixtureDir, absPath).split(path.sep).join('/');
      targets.push({
        key: `fixture/${rel}`,
        source: 'fixture',
        absPath,
      });
    }
  }

  if (externalSamplesDir.length > 0 && fs.existsSync(externalSamplesDir)) {
    for (const absPath of discoverCadFilesRecursive(externalSamplesDir)) {
      const rel = path.relative(externalSamplesDir, absPath).split(path.sep).join('/');
      targets.push({
        key: `external/${rel}`,
        source: 'external',
        absPath,
      });
    }
  }

  return targets;
}

test.describe('DWG golden baseline visual parity', () => {
  test('records or verifies all layouts across corpus and fixtures', async ({ page }) => {
    expect(goldenBaselineDir.length, 'XCAD_GOLDEN_BASELINE_DIR must be set').toBeGreaterThan(0);
    expect(externalSamplesDir.length, 'XCAD_EXTERNAL_SAMPLES_DIR must be set').toBeGreaterThan(0);

    const targets = collectTargetFiles();
    expect(targets.length).toBeGreaterThanOrEqual(9);
    test.setTimeout(Math.max(480_000, targets.length * 90_000));

    const imagesDir = path.join(goldenBaselineDir, 'images');
    const manifestPath = path.join(goldenBaselineDir, 'manifest.json');
    const diffDir = path.join(goldenBaselineDir, 'diffs');

    if (recordMode) {
      fs.mkdirSync(imagesDir, { recursive: true });
    } else {
      expect(
        fs.existsSync(manifestPath),
        `Golden manifest not found at ${manifestPath}. Record baseline first with XCAD_RECORD_GOLDEN=1.`,
      ).toBe(true);
    }

    const baselineManifest: GoldenManifest | null = recordMode
      ? null
      : (JSON.parse(fs.readFileSync(manifestPath, 'utf8')) as GoldenManifest);

    const recordedDrawings: GoldenDrawingRecord[] = [];
    const parityComparisons: ParityDrawingComparison[] = [];
    const testedKeys = new Set<string>();
    let savedWindowShot = false;
    let inFlightTileRequests = 0;

    page.on('request', (req) => {
      if (req.url().includes('/tiles/') && req.url().endsWith('/xcf')) {
        inFlightTileRequests += 1;
      }
    });
    const onTileDone = (req: { url(): string }) => {
      if (req.url().includes('/tiles/') && req.url().endsWith('/xcf')) {
        inFlightTileRequests = Math.max(0, inFlightTileRequests - 1);
      }
    };
    page.on('requestfinished', onTileDone);
    page.on('requestfailed', onTileDone);
    const getInFlightTileRequests = () => inFlightTileRequests;

    for (let i = 0; i < targets.length; i += 1) {
      const target = targets[i]!;
      const fileBuf = fs.readFileSync(target.absPath);
      const fileSha256 = sha256Buffer(fileBuf);
      const drawingSlug = sanitizeSlug(target.key);
      inFlightTileRequests = 0;

      await page.goto('/');

      const uploadResponsePromise = page.waitForResponse(
        (res) => res.request().method() === 'POST' && res.url().includes('/api/v1/drawings'),
        { timeout: 120_000 },
      );

      await page.getByTestId('file-input').setInputFiles(target.absPath);

      const uploadRes = await uploadResponsePromise;
      expect(uploadRes.status(), `Upload failed for ${target.key}`).toBe(201);

      const apiBody = (await uploadRes.json()) as DrawingApiResponse;
      expect(apiBody.sourceFormat, `Missing sourceFormat for ${target.key}`).toBeTruthy();
      const apiLayouts = apiBody.layouts ?? [];
      expect(apiLayouts.length, `No layouts returned for ${target.key}`).toBeGreaterThan(0);

      await waitForLayoutRenderStable(page, getInFlightTileRequests);
      await expect(page.getByTestId('error-banner')).toHaveCount(0);
      await expect(page.getByTestId('btn-layout-switcher')).toBeVisible({ timeout: 30_000 });

      const baselineEntry = baselineManifest?.drawings.find((d) => d.key === target.key) ?? null;
      const drawingComparison: ParityDrawingComparison | null = recordMode
        ? null
        : {
            key: target.key,
            sourceFormatExpected: baselineEntry?.sourceFormat ?? 'MISSING',
            sourceFormatActual: apiBody.sourceFormat ?? null,
            passed: true,
            failures: [],
            layouts: [],
          };

      if (!recordMode && drawingComparison) {
        if (!baselineEntry) {
          drawingComparison.passed = false;
          drawingComparison.failures.push(`No golden baseline entry found for ${target.key}`);
        } else {
          if (fileSha256 !== baselineEntry.fileSha256) {
            drawingComparison.passed = false;
            drawingComparison.failures.push(
              `input file SHA-256 mismatch: expected ${baselineEntry.fileSha256}, got ${fileSha256}`,
            );
          }
          if (apiBody.sourceFormat !== baselineEntry.sourceFormat) {
            drawingComparison.passed = false;
            drawingComparison.failures.push(
              `sourceFormat mismatch: expected ${baselineEntry.sourceFormat}, got ${apiBody.sourceFormat}`,
            );
          }
          if (apiLayouts.length !== baselineEntry.layouts.length) {
            drawingComparison.passed = false;
            drawingComparison.failures.push(
              `layout count mismatch: expected ${baselineEntry.layouts.length}, got ${apiLayouts.length}`,
            );
          }
          const minLen = Math.min(apiLayouts.length, baselineEntry.layouts.length);
          for (let li = 0; li < minLen; li += 1) {
            const expL = baselineEntry.layouts[li]!;
            const actL = apiLayouts[li]!;
            if (expL.name !== actL.name || expL.isPaper !== actL.isPaper) {
              drawingComparison.passed = false;
              drawingComparison.failures.push(
                `layout[${li}] mismatch: expected (${expL.name}, isPaper=${expL.isPaper}), got (${actL.name}, isPaper=${actL.isPaper})`,
              );
            }
          }
        }
      }

      const layoutRecords: GoldenLayoutRecord[] = [];

      for (let li = 0; li < apiLayouts.length; li += 1) {
        const lay = apiLayouts[li]!;
        const currentReadout = ((await page.getByTestId('layout-readout').textContent()) ?? '').trim();
        if (currentReadout !== lay.name) {
          if ((await page.getByTestId('layout-panel').count()) === 0) {
            await page.getByTestId('btn-layout-switcher').click();
            await expect(page.getByTestId('layout-panel')).toBeVisible({ timeout: 10_000 });
          }
          const btn = page.getByTestId(`layout-option-${lay.name}`);
          await expect(btn.first(), `Missing layout option for ${lay.name}`).toBeVisible({
            timeout: 30_000,
          });
          await btn.first().click();
          await page.keyboard.press('Escape');
          await expect(page.getByTestId('layout-readout')).toHaveText(lay.name, {
            timeout: 30_000,
          });
          await waitForLayoutRenderStable(page, getInFlightTileRequests);
          await expect(page.getByTestId('error-banner')).toHaveCount(0);
        }

        if (
          windowScreenshotPath.length > 0 &&
          !savedWindowShot &&
          target.source === 'external' &&
          !lay.isPaper &&
          lay.primCount > 0
        ) {
          fs.mkdirSync(path.dirname(windowScreenshotPath), { recursive: true });
          await page.screenshot({ path: windowScreenshotPath });
          savedWindowShot = true;
        }

        const captured = await captureCanvasPng(page);
        const layoutSlug = sanitizeSlug(`${li}_${lay.name}`);
        const pngFileName = `${String(i + 1).padStart(2, '0')}_${drawingSlug}__L${String(li).padStart(2, '0')}_${layoutSlug}.png`;

        if (recordMode) {
          const pngAbs = path.join(imagesDir, pngFileName);
          fs.writeFileSync(pngAbs, captured.png);
          layoutRecords.push({
            index: li,
            name: lay.name,
            isPaper: lay.isPaper,
            primCount: lay.primCount,
            width: captured.width,
            height: captured.height,
            pngFile: pngFileName,
            pngSha256: sha256Buffer(captured.png),
          });
        } else if (drawingComparison && baselineEntry) {
          const expLayout = baselineEntry.layouts[li];
          if (!expLayout) {
            continue;
          }
          const expPngPath = path.join(imagesDir, expLayout.pngFile);
          const expImg = decodePngToRgba(fs.readFileSync(expPngPath));
          const actImg = decodePngToRgba(captured.png);

          let passed = true;
          let failureReason: string | null = null;
          let diffPixels = 0;
          let maxChannelDelta = 0;
          let diffPngRel: string | null = null;
          let baselineNonBgPixels = 0;
          const totalPixels = expImg.width * expImg.height;
          if (expImg.data.length >= 4) {
            const bgR = expImg.data[0]!;
            const bgG = expImg.data[1]!;
            const bgB = expImg.data[2]!;
            const bgA = expImg.data[3]!;
            for (let p = 0; p < expImg.data.length; p += 4) {
              const dBg = Math.max(
                Math.abs(expImg.data[p]! - bgR),
                Math.abs(expImg.data[p + 1]! - bgG),
                Math.abs(expImg.data[p + 2]! - bgB),
                Math.abs(expImg.data[p + 3]! - bgA),
              );
              if (dBg > CHANNEL_TOLERANCE) {
                baselineNonBgPixels += 1;
              }
            }
          }

          if (expImg.width !== actImg.width || expImg.height !== actImg.height) {
            passed = false;
            diffPixels = totalPixels;
            failureReason = `canvas size mismatch: expected ${expImg.width}x${expImg.height}, got ${actImg.width}x${actImg.height}`;
          } else {
            const diffRgba = Buffer.alloc(expImg.data.length);
            for (let p = 0; p < expImg.data.length; p += 4) {
              const dr = Math.abs(expImg.data[p]! - actImg.data[p]!);
              const dg = Math.abs(expImg.data[p + 1]! - actImg.data[p + 1]!);
              const db = Math.abs(expImg.data[p + 2]! - actImg.data[p + 2]!);
              const da = Math.abs(expImg.data[p + 3]! - actImg.data[p + 3]!);
              const dMax = Math.max(dr, dg, db, da);
              if (dMax > maxChannelDelta) {
                maxChannelDelta = dMax;
              }
              if (dMax > CHANNEL_TOLERANCE) {
                diffPixels += 1;
                diffRgba[p] = 255;
                diffRgba[p + 1] = 32;
                diffRgba[p + 2] = 160;
                diffRgba[p + 3] = 255;
              } else {
                // Dimmed grayscale copy of actual image for visual context
                const luma = Math.round(
                  (0.2126 * actImg.data[p]! +
                    0.7152 * actImg.data[p + 1]! +
                    0.0722 * actImg.data[p + 2]!) *
                    0.35,
                );
                diffRgba[p] = luma;
                diffRgba[p + 1] = luma;
                diffRgba[p + 2] = luma;
                diffRgba[p + 3] = 255;
              }
            }

            const diffRatio = totalPixels > 0 ? diffPixels / totalPixels : 0;
            if (diffRatio > MAX_DIFF_RATIO) {
              passed = false;
              failureReason = `diffPixels=${diffPixels}/${totalPixels} (${(diffRatio * 100).toFixed(4)}% > ${(MAX_DIFF_RATIO * 100).toFixed(4)}%, maxChannelDelta=${maxChannelDelta})`;
              fs.mkdirSync(diffDir, { recursive: true });
              const diffFileName = `diff_${expLayout.pngFile}`;
              fs.writeFileSync(
                path.join(diffDir, diffFileName),
                encodeRgbaPng(expImg.width, expImg.height, diffRgba),
              );
              const actualFileName = `actual_${expLayout.pngFile}`;
              fs.writeFileSync(path.join(diffDir, actualFileName), captured.png);
              diffPngRel = diffFileName;
            }
          }

          if (!passed) {
            drawingComparison.passed = false;
            drawingComparison.failures.push(`layout "${lay.name}": ${failureReason}`);
          }

          drawingComparison.layouts.push({
            layoutName: lay.name,
            isPaper: lay.isPaper,
            baselinePrimCount: expLayout.primCount,
            actualPrimCount: lay.primCount,
            baselineNonBgPixels,
            width: actImg.width,
            height: actImg.height,
            totalPixels,
            diffPixels,
            diffRatio: totalPixels > 0 ? diffPixels / totalPixels : 0,
            maxChannelDelta,
            diffPng: diffPngRel,
            passed,
            failureReason,
          });
        }
      }

      // Re-fetch drawing detail after all layouts finish rendering to capture finalized
      // server-side primitive counts and assert <= 1% (+ floor 16) parity against baseline.
      expect(apiBody.docId, `Missing docId in upload response for ${target.key}`).toBeTruthy();
      const detailRes = await page.request.get(
        `/api/v1/drawings/${encodeURIComponent(apiBody.docId!)}`,
      );
      expect(
        detailRes.ok(),
        `Failed to fetch finalized drawing detail for ${target.key} (HTTP ${detailRes.status()})`,
      ).toBe(true);
      const detailBody = (await detailRes.json()) as DrawingApiResponse;
      const finalLayouts = detailBody.layouts ?? [];
      if (recordMode) {
        for (let li = 0; li < layoutRecords.length; li += 1) {
          const fl = finalLayouts[li];
          if (fl && typeof fl.primCount === 'number') {
            layoutRecords[li]!.primCount = fl.primCount;
          }
        }
      } else if (drawingComparison) {
        for (let li = 0; li < drawingComparison.layouts.length; li += 1) {
          const comp = drawingComparison.layouts[li]!;
          const fl = finalLayouts[li];
          if (fl && typeof fl.primCount === 'number') {
            comp.actualPrimCount = fl.primCount;
          }
          if (comp.baselinePrimCount > 0) {
            const maxPrimDelta = Math.max(16, Math.ceil(comp.baselinePrimCount * 0.01));
            const primDelta = Math.abs(comp.actualPrimCount - comp.baselinePrimCount);
            if (primDelta > maxPrimDelta) {
              const reason = `primCount mismatch: expected ${comp.baselinePrimCount}, got ${comp.actualPrimCount} (delta=${primDelta} > ${maxPrimDelta})`;
              comp.passed = false;
              comp.failureReason = comp.failureReason ? `${comp.failureReason}; ${reason}` : reason;
              drawingComparison.passed = false;
              drawingComparison.failures.push(`layout "${comp.layoutName}": ${reason}`);
            }
          } else if (comp.baselineNonBgPixels === 0) {
            if (comp.actualPrimCount > 16) {
              const reason = `primCount mismatch on empty baseline layout: expected 0, got ${comp.actualPrimCount} (> 16)`;
              comp.passed = false;
              comp.failureReason = comp.failureReason ? `${comp.failureReason}; ${reason}` : reason;
              drawingComparison.passed = false;
              drawingComparison.failures.push(`layout "${comp.layoutName}": ${reason}`);
            }
          } else if (comp.isPaper && comp.actualPrimCount === 0) {
            const reason = `primCount mismatch on populated paper baseline (${comp.baselineNonBgPixels} non-bg px): got actualPrimCount=0`;
            comp.passed = false;
            comp.failureReason = comp.failureReason ? `${comp.failureReason}; ${reason}` : reason;
            drawingComparison.passed = false;
            drawingComparison.failures.push(`layout "${comp.layoutName}": ${reason}`);
          } else if (!comp.isPaper && comp.actualPrimCount > 16) {
            const reason = `primCount mismatch on zero-baseline Model layout: expected 0, got ${comp.actualPrimCount} (> 16)`;
            comp.passed = false;
            comp.failureReason = comp.failureReason ? `${comp.failureReason}; ${reason}` : reason;
            drawingComparison.passed = false;
            drawingComparison.failures.push(`layout "${comp.layoutName}": ${reason}`);
          }
        }
      }

      testedKeys.add(target.key);
      if (recordMode) {
        recordedDrawings.push({
          key: target.key,
          source: target.source,
          fileSha256,
          sizeBytes: fileBuf.length,
          sourceFormat: apiBody.sourceFormat ?? 'unknown',
          layouts: layoutRecords,
        });
      } else if (drawingComparison) {
        parityComparisons.push(drawingComparison);
      }
    }

    if (recordMode) {
      const manifest: GoldenManifest = {
        version: 1,
        recordedAt: new Date().toISOString(),
        drawings: recordedDrawings,
      };
      fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2), 'utf8');
      console.log(
        `[dwg-golden-parity] Recorded golden baseline for ${recordedDrawings.length} drawings (${recordedDrawings.reduce((acc, d) => acc + d.layouts.length, 0)} layouts) into ${manifestPath}`,
      );
    } else {
      for (const baselineDrawing of baselineManifest?.drawings ?? []) {
        if (!testedKeys.has(baselineDrawing.key)) {
          parityComparisons.push({
            key: baselineDrawing.key,
            sourceFormatExpected: baselineDrawing.sourceFormat,
            sourceFormatActual: null,
            passed: false,
            failures: [
              `Golden baseline drawing ${baselineDrawing.key} was not discovered or tested in this run`,
            ],
            layouts: [],
          });
        }
      }
      const reportPath = path.join(goldenBaselineDir, 'parity-report.json');
      fs.writeFileSync(
        reportPath,
        JSON.stringify(
          {
            generatedAt: new Date().toISOString(),
            channelTolerance: CHANNEL_TOLERANCE,
            maxDiffRatio: MAX_DIFF_RATIO,
            drawingCount: parityComparisons.length,
            passedCount: parityComparisons.filter((c) => c.passed).length,
            failedCount: parityComparisons.filter((c) => !c.passed).length,
            drawings: parityComparisons,
          },
          null,
          2,
        ),
        'utf8',
      );
      const failed = parityComparisons.filter((c) => !c.passed);
      if (failed.length > 0) {
        const msg = failed.map((f) => `- ${f.key}: ${f.failures.join('; ')}`).join('\n');
        expect(failed, `Golden visual parity regressions:\n${msg}`).toEqual([]);
      }
    }
  });
});
