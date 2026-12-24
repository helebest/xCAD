import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import {
  attachOpenApiLayoutExtents,
  evaluateCorpusExpectations,
  filterDiscoveredCorpusFiles,
  hasBuildingOpenApiLayouts,
  loadCorpusExpectations,
  validateOpenApiLayoutsResponse,
} from './external-corpus-helpers';

const externalDir = process.env.XCAD_EXTERNAL_SAMPLES_DIR?.trim() ?? '';
const externalFilter = process.env.XCAD_EXTERNAL_FILTER?.trim() ?? '';
const screenshotDir = process.env.XCAD_CORPUS_SCREENSHOT_DIR?.trim() ?? '';
const API_PORT = Number(process.env.XCAD_E2E_API_PORT ?? 18090);
const API_ORIGIN = `http://127.0.0.1:${API_PORT}`;

interface LayoutApiSummary {
  layoutId: string;
  layoutIndex: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
  conversionState?: string;
}

interface DrawingApiResponse {
  docId?: string;
  title?: string;
  sourceFormat?: string;
  layouts?: LayoutApiSummary[];
  error?: string;
  message?: string;
}

interface CanvasPixelStats {
  width: number;
  height: number;
  total: number;
  nonBgCount: number;
  nonBgRatio: number;
}

interface CorpusLayoutReport {
  layoutId?: string;
  layoutIndex?: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
  conversionState: string | null;
  originWcs: [number, number] | null;
  bboxWcs: [number, number, number, number] | null;
}

interface PaperLayoutReport {
  layoutId?: string;
  name: string;
  primCount: number;
  switchMs: number | null;
  primReadout: string | null;
  pixels: CanvasPixelStats | null;
  screenshot: string | null;
  errorBanner: string | null;
}

interface CorpusFileReport {
  index: number;
  relativePath: string;
  sizeBytes: number;
  docId: string | null;
  httpStatus: number | null;
  sourceFormat: string | null;
  uploadMs: number;
  totalMs: number;
  layouts: CorpusLayoutReport[];
  modelLayoutName: string | null;
  modelPrimReadout: string | null;
  modelPixels: CanvasPixelStats | null;
  modelScreenshot: string | null;
  paperLayouts: PaperLayoutReport[];
  paperLayoutName: string | null;
  paperSwitchMs: number | null;
  paperPrimReadout: string | null;
  paperPixels: CanvasPixelStats | null;
  paperScreenshot: string | null;
  errorBanner: string | null;
  pageErrors: string[];
  consoleErrors: string[];
  failures: string[];
}

function discoverCadFilesRecursive(rootDir: string): string[] {
  const discovered: string[] = [];

  function walk(currentDir: string): void {
    const entries = fs.readdirSync(currentDir, { withFileTypes: true });
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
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

function sanitizeSlug(relativePath: string): string {
  return relativePath
    .replaceAll('\\', '/')
    .replace(/[^a-zA-Z0-9._-]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 80);
}

async function sampleCanvasNonBackground(
  page: Page,
  bgRef: { r: number; g: number; b: number } = { r: 17, g: 19, b: 24 },
): Promise<CanvasPixelStats> {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );

  return page.evaluate((bg) => {
    const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
    if (!canvas || canvas.width === 0 || canvas.height === 0) {
      return { width: 0, height: 0, total: 0, nonBgCount: 0, nonBgRatio: 0 };
    }
    const scratch = document.createElement('canvas');
    scratch.width = canvas.width;
    scratch.height = canvas.height;
    const ctx = scratch.getContext('2d', { willReadFrequently: true });
    if (!ctx) {
      return { width: canvas.width, height: canvas.height, total: 0, nonBgCount: 0, nonBgRatio: 0 };
    }
    ctx.drawImage(canvas, 0, 0);

    const x0 = Math.floor(canvas.width * 0.05);
    const y0 = Math.floor(canvas.height * 0.08);
    const rw = Math.max(1, Math.floor(canvas.width * 0.9));
    const rh = Math.max(1, Math.floor(canvas.height * 0.84));
    const data = ctx.getImageData(x0, y0, rw, rh).data;

    let total = 0;
    let nonBgCount = 0;
    for (let i = 0; i < data.length; i += 4) {
      const r = data[i] ?? 0;
      const g = data[i + 1] ?? 0;
      const b = data[i + 2] ?? 0;
      const a = data[i + 3] ?? 0;
      total += 1;
      const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
      if (a >= 200 && dist > 24) {
        nonBgCount += 1;
      }
    }

    return {
      width: canvas.width,
      height: canvas.height,
      total,
      nonBgCount,
      nonBgRatio: total > 0 ? nonBgCount / total : 0,
    };
  }, bgRef);
}

test.describe('External CAD sample corpus', () => {
  test('renders every external sample drawing without crashing', async ({ page }) => {
    expect(externalDir.length).toBeGreaterThan(0);
    const discoveredFiles = discoverCadFilesRecursive(externalDir);
    const files = filterDiscoveredCorpusFiles(discoveredFiles, externalDir, externalFilter);
    expect(
      files.length,
      externalFilter
        ? `No external CAD files matched XCAD_EXTERNAL_FILTER="${externalFilter}"`
        : 'No external CAD files discovered',
    ).toBeGreaterThan(0);
    test.setTimeout(Math.max(300_000, files.length * 60_000));

    const expectations = loadCorpusExpectations(externalDir);

    if (screenshotDir.length > 0) {
      fs.mkdirSync(screenshotDir, { recursive: true });
    }

    const reports: CorpusFileReport[] = [];

    try {
      for (let i = 0; i < files.length; i += 1) {
        const filePath = files[i]!;
        const relativePath = path.relative(externalDir, filePath).split(path.sep).join('/');
        const sizeBytes = fs.statSync(filePath).size;
        const idxPrefix = String(i + 1).padStart(2, '0');
        const slug = sanitizeSlug(relativePath);

        const pageErrors: string[] = [];
        const consoleErrors: string[] = [];
        const onPageError = (err: Error) => pageErrors.push(err.message);
        const onConsole = (msg: { type(): string; text(): string }) => {
          if (msg.type() === 'error') {
            consoleErrors.push(msg.text());
          }
        };

        page.on('pageerror', onPageError);
        page.on('console', onConsole);

        const entry: CorpusFileReport = {
          index: i + 1,
          relativePath,
          sizeBytes,
          docId: null,
          httpStatus: null,
          sourceFormat: null,
          uploadMs: 0,
          totalMs: 0,
          layouts: [],
          modelLayoutName: null,
          modelPrimReadout: null,
          modelPixels: null,
          modelScreenshot: null,
          paperLayouts: [],
          paperLayoutName: null,
          paperSwitchMs: null,
          paperPrimReadout: null,
          paperPixels: null,
          paperScreenshot: null,
          errorBanner: null,
          pageErrors,
          consoleErrors,
          failures: [],
        };

        try {
          // Fresh page per drawing prevents cross-drawing memory/tab buildup in Chromium SwiftShader.
          await page.goto('/');

          const startMs = Date.now();
          const uploadResponsePromise = page.waitForResponse(
            (res) =>
              res.request().method() === 'POST' && res.url().includes('/api/v1/drawings'),
            { timeout: 120_000 },
          );

          await page.getByTestId('file-input').setInputFiles(filePath);

          const uploadRes = await uploadResponsePromise;
          entry.uploadMs = Date.now() - startMs;
          entry.httpStatus = uploadRes.status();

          let apiBody: DrawingApiResponse | null = null;
          try {
            apiBody = (await uploadRes.json()) as DrawingApiResponse;
          } catch {
            apiBody = null;
          }

          if (apiBody?.docId) {
            entry.docId = apiBody.docId;
          }
          if (apiBody?.sourceFormat) {
            entry.sourceFormat = apiBody.sourceFormat;
          }
          if (Array.isArray(apiBody?.layouts)) {
            entry.layouts = apiBody.layouts.map((l) => ({
              layoutId: l.layoutId,
              layoutIndex: l.layoutIndex,
              name: l.name,
              isPaper: l.isPaper,
              primCount: l.primCount,
              xcfRawLen: l.xcfRawLen,
              xcfStoredLen: l.xcfStoredLen,
              conversionState: l.conversionState ?? null,
              originWcs: null,
              bboxWcs: null,
            }));
          }

          // Wait until loading settles (either layout loaded or error banner shown).
          await expect(page.getByTestId('loading-indicator')).toHaveCount(0, {
            timeout: 120_000,
          });
          entry.totalMs = Date.now() - startMs;

          const errCount = await page.getByTestId('error-banner').count();
          if (errCount > 0) {
            entry.errorBanner = (await page.getByTestId('error-banner').innerText()).trim();
          }

          const hadUploadErrorBanner = Boolean(entry.errorBanner);
          if (entry.httpStatus !== 201) {
            entry.failures.push(
              `HTTP ${entry.httpStatus ?? 'null'}: ${apiBody?.message ?? entry.errorBanner ?? 'upload failed'}`,
            );
          }
          if (entry.errorBanner) {
            entry.failures.push(`error-banner visible: ${entry.errorBanner}`);
          }

          if (entry.httpStatus === 201 && !hadUploadErrorBanner) {
            await expect(page.getByTestId('btn-layout-switcher')).toBeVisible({ timeout: 30_000 });
            entry.modelLayoutName =
              (await page.getByTestId('layout-readout').textContent())?.trim() ?? null;
            entry.modelPrimReadout =
              (await page.getByTestId('prim-readout').textContent())?.trim() ?? null;

            const modelPixels = await sampleCanvasNonBackground(page);
            entry.modelPixels = modelPixels;

            if (screenshotDir.length > 0) {
              const pngName = `${idxPrefix}_${slug}_model.png`;
              const pngPath = path.join(screenshotDir, pngName);
              await page.screenshot({ path: pngPath });
              entry.modelScreenshot = pngName;
            }

            // Switch across ALL Paper Space layouts first so on-demand UI navigation
            // boosts & completes any secondary-layout background conversions.
            const paperLayouts = entry.layouts.filter((l) => l.isPaper);
            for (let paperIdx = 0; paperIdx < paperLayouts.length; paperIdx += 1) {
              const paper = paperLayouts[paperIdx]!;
              const paperReport: PaperLayoutReport = {
                ...(paper.layoutId !== undefined ? { layoutId: paper.layoutId } : {}),
                name: paper.name,
                primCount: paper.primCount,
                switchMs: null,
                primReadout: null,
                pixels: null,
                screenshot: null,
                errorBanner: null,
              };

              const layoutPanel = page.getByTestId('layout-panel');
              if (!(await layoutPanel.isVisible())) {
                await page.getByTestId('btn-layout-switcher').click();
              }
              await expect(layoutPanel).toBeVisible({ timeout: 10_000 });

              const paperBtn = page.getByTestId(`layout-option-${paper.name}`);
              if ((await paperBtn.count()) === 0) {
                await page.keyboard.press('Escape');
                entry.failures.push(
                  `Paper layout "${paper.name}" returned by API but layout option is missing`,
                );
                entry.paperLayouts.push(paperReport);
                continue;
              }

              const paperStart = Date.now();
              await paperBtn.first().click();
              if (await layoutPanel.isVisible()) {
                await page.keyboard.press('Escape');
              }
              await expect(layoutPanel).toBeHidden({ timeout: 10_000 });
              await expect(page.getByTestId('loading-indicator')).toHaveCount(0, {
                timeout: 60_000,
              });
              await expect(page.getByTestId('layout-readout')).toHaveText(paper.name, {
                timeout: 30_000,
              });
              paperReport.switchMs = Date.now() - paperStart;
              paperReport.primReadout =
                (await page.getByTestId('prim-readout').textContent())?.trim() ?? null;

              const paperErrCount = await page.getByTestId('error-banner').count();
              if (paperErrCount > 0) {
                const errText = (await page.getByTestId('error-banner').innerText()).trim();
                paperReport.errorBanner = errText;
                entry.errorBanner = entry.errorBanner ?? errText;
                entry.failures.push(`Paper layout "${paper.name}" error-banner: ${errText}`);
              } else {
                const paperPixels = await sampleCanvasNonBackground(page);
                paperReport.pixels = paperPixels;
                if (screenshotDir.length > 0) {
                  const pngName =
                    paperIdx === 0
                      ? `${idxPrefix}_${slug}_paper.png`
                      : `${idxPrefix}_${slug}_paper_${String(paperIdx + 1).padStart(2, '0')}.png`;
                  const pngPath = path.join(screenshotDir, pngName);
                  await page.screenshot({ path: pngPath });
                  paperReport.screenshot = pngName;
                }
              }

              entry.paperLayouts.push(paperReport);
            }

            const firstPaperReport = entry.paperLayouts[0];
            if (firstPaperReport) {
              entry.paperLayoutName = firstPaperReport.name;
              entry.paperSwitchMs = firstPaperReport.switchMs;
              entry.paperPrimReadout = firstPaperReport.primReadout;
              entry.paperPixels = firstPaperReport.pixels;
              entry.paperScreenshot = firstPaperReport.screenshot;
            }
          } else if (screenshotDir.length > 0) {
            const pngName = `${idxPrefix}_${slug}_error.png`;
            const pngPath = path.join(screenshotDir, pngName);
            await page.screenshot({ path: pngPath });
            entry.modelScreenshot = pngName;
          }

          if (entry.httpStatus === 201) {
            const docId = apiBody?.docId?.trim() ?? '';
            if (docId.length === 0) {
              entry.failures.push('HTTP 201 upload response missing docId');
            } else {
              const openApiUrl = `${API_ORIGIN}/openapi/v1/drawings/${encodeURIComponent(docId)}/layouts`;
              const pollDeadline = Date.now() + 120_000;
              let openApiStatus = 0;
              let openApiBody: unknown = null;
              while (true) {
                const openApiLayoutsRes = await page.request.get(openApiUrl);
                openApiStatus = openApiLayoutsRes.status();
                try {
                  openApiBody = await openApiLayoutsRes.json();
                } catch {
                  openApiBody = null;
                }
                if (
                  openApiStatus !== 200 ||
                  !hasBuildingOpenApiLayouts(openApiBody) ||
                  Date.now() >= pollDeadline
                ) {
                  break;
                }
                await page.waitForTimeout(250);
              }

              const validation = validateOpenApiLayoutsResponse(
                openApiStatus,
                openApiBody,
                entry.layouts,
              );
              entry.failures.push(...validation.failures);
              entry.layouts = attachOpenApiLayoutExtents(entry.layouts, validation.layouts);

              for (const paperReport of entry.paperLayouts) {
                const updated =
                  (paperReport.layoutId
                    ? entry.layouts.find((l) => l.layoutId === paperReport.layoutId)
                    : undefined) ??
                  entry.layouts.find((l) => l.isPaper && l.name === paperReport.name);
                if (updated) {
                  paperReport.primCount = updated.primCount;
                }
              }
            }
          }

          if (entry.httpStatus === 201 && !hadUploadErrorBanner) {
            const activeModelSummary =
              entry.layouts.find((l) => l.name === entry.modelLayoutName) ??
              entry.layouts.find((l) => !l.isPaper) ??
              entry.layouts[0];
            const modelHasPrims = (activeModelSummary?.primCount ?? 0) > 0;
            let anyLayoutRenderedGeometry = false;
            if (entry.modelPixels) {
              if (modelHasPrims && entry.modelPixels.nonBgCount <= 0) {
                entry.failures.push(
                  `Model layout "${entry.modelLayoutName ?? 'Model'}" (${activeModelSummary?.primCount ?? 0} prims) rendered 0 non-background pixels`,
                );
              } else if (modelHasPrims && entry.modelPixels.nonBgCount > 0) {
                anyLayoutRenderedGeometry = true;
              }
            }

            for (const paperReport of entry.paperLayouts) {
              if (paperReport.errorBanner || !paperReport.pixels) {
                continue;
              }
              if (paperReport.primCount > 0 && paperReport.pixels.nonBgCount <= 0) {
                entry.failures.push(
                  `Paper layout "${paperReport.name}" (${paperReport.primCount} prims) rendered 0 non-background pixels`,
                );
              } else if (paperReport.primCount > 0 && paperReport.pixels.nonBgCount > 0) {
                anyLayoutRenderedGeometry = true;
              }
            }

            if (!anyLayoutRenderedGeometry) {
              entry.failures.push('No layout rendered non-background CAD geometry');
            }
          }

          if (entry.httpStatus === 201 && expectations !== null) {
            const sha256 = crypto
              .createHash('sha256')
              .update(fs.readFileSync(filePath))
              .digest('hex');
            const expectationFailures = evaluateCorpusExpectations(expectations, {
              relativePath,
              sha256,
              layouts: entry.layouts,
            });
            entry.failures.push(...expectationFailures);
          }

          if (pageErrors.length > 0) {
            entry.failures.push(`pageerror: ${pageErrors.join(' | ')}`);
          }
          const webglErrors = consoleErrors.filter((m) => /webgl|gl_|shader|context/i.test(m));
          if (webglErrors.length > 0) {
            entry.failures.push(`WebGL console errors: ${webglErrors.join(' | ')}`);
          }
        } catch (err) {
          entry.failures.push(err instanceof Error ? err.message : String(err));
        } finally {
          page.off('pageerror', onPageError);
          page.off('console', onConsole);
          reports.push(entry);
        }
      }
    } finally {
      if (screenshotDir.length > 0) {
        const reportPath = path.join(screenshotDir, 'corpus-report.json');
        fs.writeFileSync(
          reportPath,
          JSON.stringify(
            {
              generatedAt: new Date().toISOString(),
              filter: externalFilter || null,
              expectationsLoaded: expectations !== null,
              fileCount: reports.length,
              passedCount: reports.filter((r) => r.failures.length === 0).length,
              failedCount: reports.filter((r) => r.failures.length > 0).length,
              files: reports,
            },
            null,
            2,
          ),
          'utf8',
        );
      }
    }

    const failedEntries = reports.filter((r) => r.failures.length > 0);
    if (failedEntries.length > 0) {
      const summary = failedEntries
        .map((r) => `- [${r.index}] ${r.relativePath}: ${r.failures.join('; ')}`)
        .join('\n');
      expect(failedEntries, `External corpus failures:\n${summary}`).toEqual([]);
    }
  });
});
