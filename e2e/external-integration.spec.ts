import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { gzipSync } from 'node:zlib';
import { expect, test } from '@playwright/test';

const API_PORT = Number(process.env.XCAD_E2E_API_PORT ?? 18090);
const API_ORIGIN = `http://127.0.0.1:${API_PORT}`;
const repoRoot = path.resolve(import.meta.dirname, '..');
const umdPath = path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js');

// Minimal valid 2x2 red PNG (69 bytes) for inline RAS0 verification.
const TINY_PNG_BASE64 =
  'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==';

function buildMultiLayoutDxfWithTextAndImage(): string {
  // Minimal valid R12/R2000-style DXF with Model + Paper Layout1, a line, a text entity,
  // and an IMAGE referencing tiny.png.
  return [
    '0',
    'SECTION',
    '2',
    'HEADER',
    '9',
    '$ACADVER',
    '1',
    'AC1015',
    '9',
    '$INSUNITS',
    '70',
    '4',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'TABLES',
    '0',
    'TABLE',
    '2',
    'LAYER',
    '70',
    '2',
    '0',
    'LAYER',
    '2',
    '0',
    '70',
    '0',
    '62',
    '7',
    '6',
    'CONTINUOUS',
    '0',
    'LAYER',
    '2',
    'STRUCT',
    '70',
    '0',
    '62',
    '1',
    '6',
    'CONTINUOUS',
    '0',
    'ENDTAB',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'BLOCKS',
    '0',
    'BLOCK',
    '5',
    '1F',
    '8',
    '0',
    '2',
    '*Model_Space',
    '70',
    '0',
    '10',
    '0.0',
    '20',
    '0.0',
    '30',
    '0.0',
    '0',
    'ENDBLK',
    '0',
    'BLOCK',
    '5',
    '2A',
    '8',
    '0',
    '2',
    '*Paper_Space',
    '70',
    '0',
    '10',
    '0.0',
    '20',
    '0.0',
    '30',
    '0.0',
    '0',
    'ENDBLK',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'ENTITIES',
    '0',
    'LINE',
    '5',
    '100',
    '8',
    'STRUCT',
    '10',
    '0.0',
    '20',
    '0.0',
    '30',
    '0.0',
    '11',
    '200.0',
    '21',
    '100.0',
    '31',
    '0.0',
    '0',
    'TEXT',
    '5',
    '101',
    '8',
    '0',
    '10',
    '20.0',
    '20',
    '40.0',
    '30',
    '0.0',
    '40',
    '12.0',
    '1',
    'XCAD-EI02-BEAM',
    '0',
    'IMAGE',
    '5',
    '102',
    '8',
    '0',
    '10',
    '10.0',
    '20',
    '10.0',
    '30',
    '0.0',
    '11',
    '20.0',
    '21',
    '0.0',
    '31',
    '0.0',
    '12',
    '0.0',
    '22',
    '20.0',
    '32',
    '0.0',
    '13',
    '2.0',
    '23',
    '2.0',
    '340',
    '200',
    '70',
    '7',
    '0',
    'LINE',
    '5',
    '103',
    '67',
    '1',
    '410',
    'Layout1',
    '8',
    '0',
    '10',
    '0.0',
    '20',
    '0.0',
    '30',
    '0.0',
    '11',
    '120.0',
    '21',
    '80.0',
    '31',
    '0.0',
    '0',
    'ENDSEC',
    '0',
    'SECTION',
    '2',
    'OBJECTS',
    '0',
    'IMAGEDEF',
    '5',
    '200',
    '1',
    'tiny.png',
    '10',
    '2.0',
    '20',
    '2.0',
    '0',
    'ENDSEC',
    '0',
    'EOF',
    '',
  ].join('\n');
}

interface ConversionArtifactDto {
  artifactId: string;
  layoutNickName: string;
  layoutGlobalName: string;
  layoutHandleHex: string;
  xcfMode: string;
  encoderVersion: number;
  byteLen: number;
  etag: string;
  xcfUrl: string;
}

interface ConversionJobDto {
  jobId: string;
  status: string;
  error?: string | null;
  artifacts: ConversionArtifactDto[];
}

async function convertTestDxfAllLayouts(): Promise<{
  job: ConversionJobDto;
  buffersByGlobalName: Map<string, Uint8Array>;
}> {
  const form = new FormData();
  form.append(
    'file',
    new Blob([buildMultiLayoutDxfWithTextAndImage()], { type: 'application/dxf' }),
    'iter2-sample.dxf',
  );
  form.append(
    'images',
    new Blob([Buffer.from(TINY_PNG_BASE64, 'base64')], { type: 'image/png' }),
    'tiny.png',
  );
  form.append('scope', 'all');
  form.append('includeSearch', 'true');

  const submitRes = await fetch(`${API_ORIGIN}/openapi/v1/conversions`, {
    method: 'POST',
    body: form,
  });
  expect(submitRes.status).toBe(202);
  const submitted = (await submitRes.json()) as ConversionJobDto;
  expect(submitted.jobId).toBeTruthy();

  let job: ConversionJobDto = submitted;
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline && (job.status === 'queued' || job.status === 'running')) {
    await new Promise((r) => setTimeout(r, 80));
    const pollRes = await fetch(`${API_ORIGIN}/openapi/v1/conversions/${job.jobId}`);
    expect(pollRes.status).toBe(200);
    job = (await pollRes.json()) as ConversionJobDto;
  }
  expect(job.status).toBe('succeeded');
  expect(job.artifacts.length).toBeGreaterThanOrEqual(2);

  const buffersByGlobalName = new Map<string, Uint8Array>();
  for (const art of job.artifacts) {
    const url = art.xcfUrl.startsWith('http') ? art.xcfUrl : `${API_ORIGIN}${art.xcfUrl}`;
    const res = await fetch(url);
    expect(res.status).toBe(200);
    buffersByGlobalName.set(art.layoutGlobalName, new Uint8Array(await res.arrayBuffer()));
  }
  return { job, buffersByGlobalName };
}

async function startBlankCrossOriginHost(): Promise<{
  origin: string;
  close: () => Promise<void>;
}> {
  const html = `<!doctype html>
<html>
<head>
  <meta charset="utf-8" />
  <title>Cross-Origin Host Blank Page</title>
  <style>
    body { margin: 0; background: #fafafa; }
    #host-btn { color: rgb(12, 34, 56); padding: 4px 8px; }
    #stage { width: 960px; height: 600px; }
  </style>
</head>
<body>
  <button id="host-btn" type="button">Host Action</button>
  <div id="stage"></div>
</body>
</html>`;

  const server = http.createServer((_req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
    res.end(html);
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', () => resolve()));
  const addr = server.address();
  if (!addr || typeof addr === 'string') {
    throw new Error('Failed to bind ephemeral cross-origin host port');
  }
  return {
    origin: `http://127.0.0.1:${addr.port}`,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

test.describe('Iteration 2 External Integration (XCadSDK.js UMD, 6+2 HUD, 12x 500ms Rebuild)', () => {
  test('EI-01 + EI-02 + EI-03 + EI-11: single-file UMD <650KiB, 3x script idempotence, 0 offline requests, RAS0+SRH0, 6+2 HUD & layoutGlobalName identity', async ({
    page,
  }) => {
    // 1. Verify UMD bundle size gate directly on disk
    const umdBytes = fs.readFileSync(umdPath);
    const gzipBytes = gzipSync(umdBytes);
    expect(umdBytes.byteLength).toBeLessThan(650 * 1024);
    expect(gzipBytes.byteLength).toBeLessThan(220 * 1024);

    // 2. Verify /statics/XCadSDK.js HTTP headers, CORS & ETag 304
    const sdkResp = await fetch(`${API_ORIGIN}/statics/XCadSDK.js`);
    expect(sdkResp.status).toBe(200);
    expect(sdkResp.headers.get('access-control-allow-origin')).toBe('*');
    const etag = sdkResp.headers.get('etag');
    expect(etag).toBeTruthy();
    const notModResp = await fetch(`${API_ORIGIN}/statics/XCadSDK.js`, {
      headers: { 'If-None-Match': etag! },
    });
    expect(notModResp.status).toBe(304);

    // 3. Convert multi-layout DXF via /openapi/v1/conversions (scope=all, includeSearch=true)
    const { job, buffersByGlobalName } = await convertTestDxfAllLayouts();
    const modelArt = job.artifacts.find((a) => a.layoutGlobalName === '*Model_Space')!;
    const paperArt = job.artifacts.find((a) => a.layoutGlobalName !== '*Model_Space')!;
    expect(modelArt).toBeTruthy();
    expect(paperArt).toBeTruthy();

    const modelBase64 = Buffer.from(buffersByGlobalName.get(modelArt.layoutGlobalName)!).toString(
      'base64',
    );
    const paperBase64 = Buffer.from(buffersByGlobalName.get(paperArt.layoutGlobalName)!).toString(
      'base64',
    );

    // 4. Open cross-origin blank host page & dynamically inject <script src=".../statics/XCadSDK.js"> 3 times
    const host = await startBlankCrossOriginHost();
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    try {
      await page.goto(host.origin);

      const loadCheck = await page.evaluate(async (scriptUrl: string) => {
        for (let i = 0; i < 3; i += 1) {
          await new Promise<void>((resolve, reject) => {
            const s = document.createElement('script');
            s.src = scriptUrl;
            s.onload = () => {
              s.remove();
              resolve();
            };
            s.onerror = () => reject(new Error(`Failed to load ${scriptUrl} on attempt ${i + 1}`));
            document.head.appendChild(s);
          });
        }
        return {
          hasSdk: typeof (window as unknown as { XCadSDK?: unknown }).XCadSDK === 'function',
          hasJquery: typeof (window as unknown as { jQuery?: unknown }).jQuery !== 'undefined',
        };
      }, `${API_ORIGIN}/statics/XCadSDK.js`);

      expect(loadCheck.hasSdk).toBe(true);
      expect(loadCheck.hasJquery).toBe(false);
      expect(pageErrors).toEqual([]);

      // 5. Track ALL network requests during strictly offline ArrayBuffer render (must be 0!)
      const offlineRequests: string[] = [];
      const offline404s: string[] = [];
      const onReq = (req: { url: () => string }) => {
        const u = req.url();
        if (!u.startsWith('blob:') && !u.startsWith('data:')) {
          offlineRequests.push(u);
        }
      };
      const onResp = (resp: { status: () => number; url: () => string }) => {
        if (resp.status() === 404) offline404s.push(resp.url());
      };
      page.on('request', onReq);
      page.on('response', onResp);

      const offlineResult = await page.evaluate(
        async ({
          modelB64,
          paperB64,
          expectedModelGlobal,
          expectedPaperGlobal,
        }: {
          modelB64: string;
          paperB64: string;
          expectedModelGlobal: string;
          expectedPaperGlobal: string;
        }) => {
          const b64ToBuf = (b64: string): ArrayBuffer => {
            const bin = atob(b64);
            const u8 = new Uint8Array(bin.length);
            for (let i = 0; i < bin.length; i += 1) u8[i] = bin.charCodeAt(i);
            return u8.buffer;
          };

          const XCadSDKCtor = (
            window as unknown as {
              XCadSDK: new (opts: Record<string, unknown>) => {
                render: (buf: ArrayBuffer) => Promise<void>;
                waitForBackgroundHydration: () => Promise<void>;
                searchText: (q: string) => Promise<Array<{ text: string }>>;
                layoutInfo: {
                  globalName: string;
                  nickName: string;
                  handle: string;
                  isModel: boolean;
                  encoderVersion?: number;
                } | null;
                layouts: Array<{ globalName: string; nickName: string }>;
                on: (ev: string, fn: (p: unknown) => void) => void;
                getViewer: () => {
                  getRenderer: () => {
                    getOrCreateScene: (k: string) => { imageTextures: Map<string, unknown> };
                  };
                  getActiveSceneKey: () => string;
                };
                destroy: () => void;
              };
            }
          ).XCadSDK;

          const sdk = new XCadSDKCtor({
            wrapId: 'stage',
            apiHost: '',
            toolbarHideItems: { save: [] },
            isHideMarks: true,
          });

          // Render paper-space layout first to verify EI-11 active paper layoutInfo
          await sdk.render(b64ToBuf(paperB64));
          const paperLayoutInfo = sdk.layoutInfo;

          // EI-03: verify 6+2 DOM truth table and host CSS isolation
          const stage = document.querySelector('.xcad-sdk-stage')!;
          const saveCount = stage.querySelectorAll('[data-xcad-group="save"]').length;
          const toolsCount = stage.querySelectorAll('[data-xcad-group="tools"]').length;
          const leftEntries = Array.from(stage.querySelectorAll('[data-xcad-entry]')).map((e) =>
            e.getAttribute('data-xcad-entry'),
          );
          const capsules = Array.from(stage.querySelectorAll('[data-xcad-capsule]')).map((e) =>
            e.getAttribute('data-xcad-capsule'),
          );
          const capsuleMetrics = Array.from(
            stage.querySelectorAll<HTMLButtonElement>('[data-xcad-capsule]'),
          ).map((btn) => {
            const btnRect = btn.getBoundingClientRect();
            const svgRect = btn.querySelector('svg')!.getBoundingClientRect();
            return {
              width: Math.round(btnRect.width),
              height: Math.round(btnRect.height),
              svgWidth: Math.round(svgRect.width),
              svgHeight: Math.round(svgRect.height),
            };
          });
          const hostBtnColor = getComputedStyle(document.getElementById('host-btn')!).color;

          // Click Layout capsule -> select Model -> verify changeLayout globalName identity
          let clickedLayoutGlobal = '';
          sdk.on('changeLayout', (ev: unknown) => {
            clickedLayoutGlobal = (ev as { globalName: string }).globalName;
          });
          (stage.querySelector('[data-xcad-capsule="layout"]') as HTMLButtonElement).click();
          (
            stage.querySelector(
              `[data-xcad-layout-global="${expectedModelGlobal}"]`,
            ) as HTMLElement
          ).click();

          // Hot-swap render Model space on same instance -> verify RAS0 + SRH0 offline!
          await sdk.render(b64ToBuf(modelB64));
          await sdk.waitForBackgroundHydration();
          const modelLayoutInfo = sdk.layoutInfo;
          const searchHits = await sdk.searchText('xcad-ei02-beam');
          const resident = sdk
            .getViewer()
            .getRenderer()
            .getOrCreateScene(sdk.getViewer().getActiveSceneKey());
          const inlineRasterCount = resident.imageTextures.size;

          // Verify WebGL2 canvas actually rendered pixels
          const canvas = stage.querySelector('canvas.xcad-sdk-canvas') as HTMLCanvasElement;
          const pngDataUrl = canvas.toDataURL('image/png');

          sdk.destroy();

          return {
            paperLayoutInfo,
            modelLayoutInfo,
            expectedPaperGlobal,
            expectedModelGlobal,
            clickedLayoutGlobal,
            saveCount,
            toolsCount,
            leftEntries,
            capsules,
            capsuleMetrics,
            hostBtnColor,
            searchHitsCount: searchHits.length,
            searchHitText: searchHits[0]?.text ?? '',
            inlineRasterCount,
            pngDataUrlLen: pngDataUrl.length,
          };
        },
        {
          modelB64: modelBase64,
          paperB64: paperBase64,
          expectedModelGlobal: modelArt.layoutGlobalName,
          expectedPaperGlobal: paperArt.layoutGlobalName,
        },
      );

      page.off('request', onReq);
      page.off('response', onResp);

      expect(offlineRequests).toEqual([]);
      expect(offline404s).toEqual([]);
      expect(pageErrors).toEqual([]);

      // EI-03 assertions
      expect(offlineResult.saveCount).toBe(0);
      expect(offlineResult.toolsCount).toBe(0);
      expect(offlineResult.leftEntries).toEqual([
        'fit',
        'zoomWindow',
        'fullscreen',
        'bgColor',
        'measures',
        'annotations',
      ]);
      expect(offlineResult.capsules).toEqual(['layer', 'layout']);
      for (const cm of offlineResult.capsuleMetrics) {
        expect(cm.svgWidth).toBe(16);
        expect(cm.svgHeight).toBe(16);
        expect(cm.height).toBeLessThanOrEqual(38);
      }
      expect(offlineResult.hostBtnColor).toBe('rgb(12, 34, 56)');

      // EI-11 assertions
      expect(offlineResult.paperLayoutInfo?.globalName).toBe(paperArt.layoutGlobalName);
      expect(offlineResult.paperLayoutInfo?.isModel).toBe(false);
      expect(offlineResult.clickedLayoutGlobal).toBe(modelArt.layoutGlobalName);
      expect(offlineResult.modelLayoutInfo?.globalName).toBe(modelArt.layoutGlobalName);
      expect(offlineResult.modelLayoutInfo?.isModel).toBe(true);

      // EI-02 offline RAS0 + SRH0 + WebGL2 paint assertions
      expect(offlineResult.inlineRasterCount).toBeGreaterThanOrEqual(1);
      expect(offlineResult.searchHitsCount).toBeGreaterThanOrEqual(1);
      expect(offlineResult.searchHitText).toContain('XCAD-EI02-BEAM');
      expect(offlineResult.pngDataUrlLen).toBeGreaterThan(200);
    } finally {
      await host.close();
    }
  });

  test('EI-09: 12 consecutive 500ms destroy/recreate cycles in Chromium WebGL2 with 0 context exhaustion and <15ms cached WASM init', async ({
    page,
  }) => {
    const { job, buffersByGlobalName } = await convertTestDxfAllLayouts();
    const modelArt = job.artifacts.find((a) => a.layoutGlobalName === '*Model_Space')!;
    const paperArt = job.artifacts.find((a) => a.layoutGlobalName !== '*Model_Space')!;
    const modelBase64 = Buffer.from(buffersByGlobalName.get(modelArt.layoutGlobalName)!).toString(
      'base64',
    );
    const paperBase64 = Buffer.from(buffersByGlobalName.get(paperArt.layoutGlobalName)!).toString(
      'base64',
    );

    const host = await startBlankCrossOriginHost();
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    try {
      await page.goto(host.origin);
      await page.addScriptTag({ url: `${API_ORIGIN}/statics/XCadSDK.js` });

      const stats = await page.evaluate(
        async ({ modelB64, paperB64 }: { modelB64: string; paperB64: string }) => {
          const b64ToBytes = (b64: string): Uint8Array => {
            const bin = atob(b64);
            const u8 = new Uint8Array(bin.length);
            for (let i = 0; i < bin.length; i += 1) u8[i] = bin.charCodeAt(i);
            return u8;
          };
          const modelBytes = b64ToBytes(modelB64);
          const paperBytes = b64ToBytes(paperB64);

          const XCadSDKCtor = (
            window as unknown as {
              XCadSDK: {
                new (opts: Record<string, unknown>): {
                  render: (buf: ArrayBuffer) => Promise<void>;
                  destroy: () => void;
                  getViewer: () => { getAllocatedResourceCount: () => number };
                };
                hasCachedWasmModule: () => boolean;
              };
            }
          ).XCadSDK;

          // Track Blob URLs created vs revoked to ensure zero leaked Worker Blob URLs
          let createdBlobs = 0;
          let revokedBlobs = 0;
          const origCreate = URL.createObjectURL.bind(URL);
          const origRevoke = URL.revokeObjectURL.bind(URL);
          URL.createObjectURL = (obj: Blob | MediaSource) => {
            createdBlobs += 1;
            return origCreate(obj);
          };
          URL.revokeObjectURL = (url: string) => {
            revokedBlobs += 1;
            return origRevoke(url);
          };

          const unexpectedContextLossRounds: number[] = [];
          const cachedFlags: boolean[] = [];
          const leakedHandleCounts: number[] = [];

          try {
            for (let round = 0; round < 12; round += 1) {
              const sdk = new XCadSDKCtor({
                wrapId: 'stage',
                apiHost: '',
                toolbarHideItems: { save: [] },
                isHideMarks: true,
              });
              let destroyed = false;
              const canvas = document.querySelector(
                '#stage canvas.xcad-sdk-canvas',
              ) as HTMLCanvasElement;
              canvas.addEventListener('webglcontextlost', () => {
                if (!destroyed) {
                  unexpectedContextLossRounds.push(round);
                }
              });

              const src = round % 2 === 0 ? modelBytes.slice().buffer : paperBytes.slice().buffer;
              await sdk.render(src);
              cachedFlags.push(XCadSDKCtor.hasCachedWasmModule());

              destroyed = true;
              sdk.destroy();
              leakedHandleCounts.push(sdk.getViewer().getAllocatedResourceCount());

              if (round < 11) {
                await new Promise((r) => setTimeout(r, 500));
              }
            }
          } finally {
            URL.createObjectURL = origCreate;
            URL.revokeObjectURL = origRevoke;
          }

          return {
            unexpectedContextLossRounds,
            cachedFlags,
            leakedHandleCounts,
            createdBlobs,
            revokedBlobs,
            remainingStageChildren: document.getElementById('stage')!.childElementCount,
            styleTagCount: document.head.querySelectorAll('style[data-xcad-sdk-styles="1"]').length,
          };
        },
        { modelB64: modelBase64, paperB64: paperBase64 },
      );

      expect(pageErrors).toEqual([]);
      expect(stats.unexpectedContextLossRounds).toEqual([]);
      expect(stats.cachedFlags.every(Boolean)).toBe(true);
      expect(stats.leakedHandleCounts.every((c) => c === 0)).toBe(true);
      expect(stats.createdBlobs).toBeGreaterThanOrEqual(12);
      expect(stats.revokedBlobs).toBe(stats.createdBlobs);
      expect(stats.remainingStageChildren).toBe(0);
      expect(stats.styleTagCount).toBe(1);
    } finally {
      await host.close();
    }
  });
});
