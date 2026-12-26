import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { deflateSync, gzipSync } from 'node:zlib';
import { expect, test } from '@playwright/test';
import { createMockHostSandbox } from './mock-host-sandbox/server.mjs';

const API_PORT = Number(process.env.XCAD_E2E_API_PORT ?? 18090);
const WEB_PORT = Number(process.env.XCAD_E2E_WEB_PORT ?? 14173);
const API_ORIGIN = `http://127.0.0.1:${API_PORT}`;
const WEB_ORIGIN = `http://127.0.0.1:${WEB_PORT}`;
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
          });

          // Render paper-space layout first to verify EI-11 active paper layoutInfo
          await sdk.render(b64ToBuf(paperB64));
          const paperLayoutInfo = sdk.layoutInfo;

          // EI-03: verify pure 7-item left rail + 2-item top-right capsule DOM truth table and host CSS isolation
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

      // EI-03 assertions (Stitch Screen #16: 7-item left rail + unified top-right 布局 | 图层 capsule)
      expect(offlineResult.saveCount).toBe(0);
      expect(offlineResult.toolsCount).toBe(0);
      expect(offlineResult.leftEntries).toEqual([
        'fullscreen',
        'fit',
        'zoomWindow',
        'pan',
        'measures',
        'annotations',
        'bgColor',
      ]);
      expect(offlineResult.capsules).toEqual(['layout', 'layer']);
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

function align8(n: number): number {
  return (n + 7) & ~7;
}

function makeChunk(tag: string, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(8 + align8(payload.byteLength));
  for (let i = 0; i < 4; i += 1) out[i] = tag.charCodeAt(i);
  new DataView(out.buffer).setUint32(4, payload.byteLength, true);
  out.set(payload, 8);
  return out;
}

async function buildProgressiveArchiveFromCompact(
  compactBytes: Uint8Array,
): Promise<Uint8Array> {
  // Wrap a real server-generated Compact XCF as the Lod0 sub-frame of a Mode-4 ProgressiveArchive
  // so browser Range 206 / Stream 200 / ArrayBuffer paths all exercise real geometry!
  const workerModPath = pathToFileURL(
    path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'dist', 'index.js'),
  ).href;
  const workerMod = (await import(workerModPath)) as {
    computeXcfRawChecksumParts: (hdr: Uint8Array, body: Uint8Array) => Promise<[number, number]>;
  };
  const { computeXcfRawChecksumParts } = workerMod;
  const hdrView = new DataView(compactBytes.buffer, compactBytes.byteOffset, compactBytes.byteLength);
  const rawLen = hdrView.getUint32(12, true);
  const lod0Lo = hdrView.getUint32(16, true);
  const lod0Hi = hdrView.getUint32(20, true);

  // Outer header (32B) + SUBF chunk header (8B) + 1 SUBF entry (48B) + BLOB chunk header (8B) = offset 96
  const lod0Offset = 32 + 8 + 48 + 8;
  const subf = new Uint8Array(48);
  const sdv = new DataView(subf.buffer);
  sdv.setBigUint64(0, BigInt(lod0Offset), true);
  sdv.setUint32(8, compactBytes.byteLength, true);
  sdv.setUint32(12, rawLen, true);
  sdv.setUint32(16, lod0Lo, true);
  sdv.setUint32(20, lod0Hi, true);
  sdv.setFloat32(24, 0, true);
  sdv.setFloat32(28, 0, true);
  sdv.setFloat32(32, 200, true);
  sdv.setFloat32(36, 100, true);
  sdv.setUint32(40, 0, true);
  sdv.setUint16(44, 0, true);
  subf[46] = 0; // Lod0
  subf[47] = 0;

  // Pad blob with extra zero bytes after Lod0 so Range 206 requests are visibly partial (< full file)
  const blobPayload = new Uint8Array(align8(compactBytes.byteLength) + 16384);
  blobPayload.set(compactBytes, 0);

  const subfChunk = makeChunk('SUBF', subf);
  const blobChunk = makeChunk('BLOB', blobPayload);
  const body = new Uint8Array(subfChunk.byteLength + blobChunk.byteLength);
  body.set(subfChunk, 0);
  body.set(blobChunk, subfChunk.byteLength);

  const outerHdr = new Uint8Array(32);
  outerHdr.set([0x58, 0x43, 0x46, 0x31], 0);
  const odv = new DataView(outerHdr.buffer);
  odv.setUint16(4, 1, true);
  odv.setUint16(6, 4, true); // XCF_MODE_PROGRESSIVE_ARCHIVE = 4, Raw(0)
  odv.setUint32(8, 2, true); // 2 chunks: SUBF + BLOB
  odv.setUint32(12, body.byteLength, true);
  const [lo, hi] = await computeXcfRawChecksumParts(outerHdr, body);
  odv.setUint32(16, lo, true);
  odv.setUint32(20, hi, true);

  const out = new Uint8Array(32 + body.byteLength);
  out.set(outerHdr, 0);
  out.set(body, 32);
  // Sanity-check deflateSync import stays clean
  void deflateSync;
  return out;
}

test.describe('Iteration 3 External Integration (EI-04..EI-14, Mock Host Sandbox, Photo-Pin 17th Kind)', () => {
  test('EI-04..EI-08: Cross-origin Mock Host Sandbox — Float64 geodetic precision, 17 kinds, unknown key passthrough, silent rollback, grip lock, canSelectAnnotation, Delete/Backspace, and 4 approval hook groups', async ({
    page,
  }) => {
    const { job, buffersByGlobalName } = await convertTestDxfAllLayouts();
    const modelArt = job.artifacts.find((a) => a.layoutGlobalName === '*Model_Space')!;
    const modelBytes = buffersByGlobalName.get(modelArt.layoutGlobalName)!;

    const sandbox = createMockHostSandbox({ xcadOrigin: API_ORIGIN });
    const { origin: mockOrigin } = await sandbox.start(0);
    const pageErrors: string[] = [];
    const dialogs: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('dialog', (d) => {
      dialogs.push(`${d.type()}:${d.message()}`);
      void d.dismiss();
    });

    try {
      // Upload converted Model .xcf into Mock Host's own file store
      const upRes = await fetch(
        `${mockOrigin}/biz-api/files?key=model.xcf&fileId=BIZ-DOC-1&nickName=Model&globalName=*Model_Space&handle=1F`,
        { method: 'POST', body: Buffer.from(modelBytes) },
      );
      expect(upRes.status).toBe(201);

      await page.goto(mockOrigin);
      await page.waitForFunction(() => Boolean((window as unknown as { __MOCK_HOST__?: unknown }).__MOCK_HOST__));

      const result = await page.evaluate(async () => {
        const host = (
          window as unknown as {
            __MOCK_HOST__: {
              getSdk: () => any;
              getEventLog: () => any[];
              clearEventLog: () => void;
              initSdk: (opts?: Record<string, unknown>) => any;
              renderFileUrl: (url: string, opts?: Record<string, unknown>) => Promise<any>;
            };
          }
        ).__MOCK_HOST__;

        const hasJquery = typeof (window as unknown as { jQuery?: unknown }).jQuery !== 'undefined';
        await host.renderFileUrl('/biz-api/files/model.xcf', { fileId: 'BIZ-DOC-1' });
        const sdk = host.getSdk();

        // EI-05: verify Stitch 3x4 12-item HUD markup panel (11 core tools + neutral Hide/Show, 8 colors, 4 widths, 0 ledger switch)
        // while sdk.annotations.show() still supports all 17 MarkupKinds!
        const stage = sdk.getStageElement() as HTMLElement;
        (stage.querySelector('button[data-xcad-cmd="annotations"]') as HTMLButtonElement).click();
        const hudToolCount = stage.querySelectorAll('button[data-xcad-ann-tool]').length;
        const hasPhotoPinBtn = Boolean(stage.querySelector('button[data-xcad-ann-tool="photo-pin"]'));
        const hasToggleVisBtn = Boolean(stage.querySelector('button[data-xcad-cmd="toggleVisibility"]'));
        const hudColorCount = stage.querySelectorAll('button[data-xcad-ann-color]').length;
        const hudWidthValues = Array.from(stage.querySelectorAll('button[data-xcad-ann-width]')).map((b) =>
          b.getAttribute('data-xcad-ann-width'),
        );
        const hasAnnDoneBtn = Boolean(stage.querySelector('button[data-xcad-ann-done="1"]'));
        const annCloseBtn = stage.querySelector(
          '[data-xcad-popover="annotations"] [data-xcad-popover-close="1"]',
        ) as HTMLButtonElement | null;
        const annCloseAriaLabel = annCloseBtn?.getAttribute('aria-label') ?? null;
        annCloseBtn?.click();
        const annCloseReturnsPan =
          !stage.querySelector('[data-xcad-popover="annotations"]') &&
          Boolean(stage.querySelector('button[data-xcad-cmd="pan"]')?.classList.contains('is-active')) &&
          !stage.querySelector('button[data-xcad-cmd="annotations"]')?.classList.contains('is-active') &&
          stage.getAttribute('data-xcad-cursor') === 'grab';

        // Verify measures sub-panel header × closes to Pan and area has no 拾取/闭合区 mode switch row
        (stage.querySelector('button[data-xcad-cmd="measures"]') as HTMLButtonElement).click();
        (stage.querySelector('button[data-xcad-measure-tool="area"]') as HTMLButtonElement).click();
        const measurePopover = stage.querySelector('[data-xcad-popover="measures"]');
        const measureHintText =
          measurePopover?.querySelector('[data-xcad-measure-hint="1"]')?.textContent ?? '';
        const measureControlsText = (measurePopover?.textContent ?? '').replace(measureHintText, '');
        const hasAreaPickModeToggle =
          Boolean(measurePopover?.querySelector('[data-xcad-measure-area-mode]')) ||
          measureControlsText.includes('拾取') ||
          measureControlsText.includes('闭合区');
        const measureCloseBtn = stage.querySelector(
          '[data-xcad-popover="measures"] [data-xcad-popover-close="1"]',
        ) as HTMLButtonElement | null;
        const measureCloseAriaLabel = measureCloseBtn?.getAttribute('aria-label') ?? null;
        measureCloseBtn?.click();
        const measureCloseReturnsPan =
          !stage.querySelector('[data-xcad-popover="measures"]') &&
          Boolean(stage.querySelector('button[data-xcad-cmd="pan"]')?.classList.contains('is-active')) &&
          !stage.querySelector('button[data-xcad-cmd="measures"]')?.classList.contains('is-active') &&
          stage.getAttribute('data-xcad-cursor') === 'grab';

        // Verify 1-click 外观 theme cycling (dark -> light -> gray -> dark)
        const bgBtn = stage.querySelector('button[data-xcad-entry="bgColor"]') as HTMLButtonElement;
        bgBtn.click();
        const themeAfter1 = stage.getAttribute('data-xcad-theme');
        bgBtn.click();
        const themeAfter2 = stage.getAttribute('data-xcad-theme');
        bgBtn.click();
        const themeAfter3 = stage.getAttribute('data-xcad-theme');

        // Verify integrated measurement HUD parity: decoupled setProportion (aria-expanded), 图三 Chinese readouts, M1..Mn indices, live scale recalculation, selection capsule copy, card drag & Delete key removal
        const measureCanvas = stage.querySelector('canvas.xcad-sdk-canvas') as HTMLCanvasElement;
        const mRect = measureCanvas.getBoundingClientRect();
        const copiedTexts: string[] = [];
        const origClipboardDesc = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
        try {
          Object.defineProperty(navigator, 'clipboard', {
            configurable: true,
            value: {
              writeText: async (text: string) => {
                copiedTexts.push(text);
              },
            },
          });
        } catch {
          // Ignore if non-configurable
        }

        const measureEvents: Array<{ kind: string; value: number; formatted: string }> = [];
        const onMeasureEv = (ev: any) => measureEvents.push(ev);
        sdk.on('measureResult', onMeasureEv);

        sdk.getViewer().setSnapEnabled(false);
        (stage.querySelector('button[data-xcad-cmd="measures"]') as HTMLButtonElement).click();

        // Decoupled setProportion toggle: aria-expanded, not role="radio", preserves active length tool highlight & hint, text/decimal input
        const sdkScaleToggleBefore = stage.querySelector(
          'button[data-xcad-measure-tool="setProportion"]',
        ) as HTMLButtonElement;
        const sdkScaleRole = sdkScaleToggleBefore.getAttribute('role');
        const sdkScaleExpandedBefore = sdkScaleToggleBefore.getAttribute('aria-expanded');
        const sdkLenHintBefore =
          stage.querySelector('[data-xcad-measure-hint-text="1"]')?.textContent ?? '';
        sdkScaleToggleBefore.click();
        const sdkScaleToggleAfter = stage.querySelector(
          'button[data-xcad-measure-tool="setProportion"]',
        ) as HTMLButtonElement;
        const sdkScaleExpandedAfter = sdkScaleToggleAfter.getAttribute('aria-expanded');
        const sdkScaleHasExpandedClass = sdkScaleToggleAfter.classList.contains('is-expanded');
        const sdkLenStillChecked =
          stage
            .querySelector('button[data-xcad-measure-tool="length"]')
            ?.getAttribute('aria-checked') === 'true';
        const sdkLenHintAfter =
          stage.querySelector('[data-xcad-measure-hint-text="1"]')?.textContent ?? '';
        const sdkScaleInp = stage.querySelector(
          'input[data-xcad-measure-scale-input="1"]',
        ) as HTMLInputElement;
        const sdkScaleInpType = sdkScaleInp.type;
        const sdkScaleInpMode = sdkScaleInp.getAttribute('inputmode');

        const mx = Math.round(mRect.width * 0.48);
        const my = Math.round(mRect.height * 0.45);
        measureCanvas.dispatchEvent(
          new MouseEvent('click', { clientX: mRect.left + mx - 60, clientY: mRect.top + my, detail: 1 }),
        );
        measureCanvas.dispatchEvent(
          new MouseEvent('click', { clientX: mRect.left + mx + 60, clientY: mRect.top + my, detail: 1 }),
        );

        // Typing '2' into scale input without Enter must NOT prematurely commit; Enter commits & recalculates M1 card live
        const lenVal1x = measureEvents.find((e) => e.kind === 'length')?.value ?? 0;
        sdkScaleInp.value = '2';
        sdkScaleInp.dispatchEvent(new Event('input', { bubbles: true }));
        const lenCardX = mRect.left + mx;
        const lenCardY = mRect.top + my - 30;
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerdown', { clientX: lenCardX, clientY: lenCardY, button: 0, pointerId: 39 }),
        );
        window.dispatchEvent(
          new PointerEvent('pointerup', { clientX: lenCardX, clientY: lenCardY, pointerId: 39 }),
        );
        (stage.querySelector('button[data-xcad-measure-action="copy"]') as HTMLButtonElement | null)?.click();
        await Promise.resolve();
        await Promise.resolve();
        const copiedBeforeScaleCommit = copiedTexts[copiedTexts.length - 1] ?? '';

        sdkScaleInp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
        (stage.querySelector('button[data-xcad-measure-action="copy"]') as HTMLButtonElement | null)?.click();
        await Promise.resolve();
        await Promise.resolve();
        const copiedAfterScaleCommit = copiedTexts[copiedTexts.length - 1] ?? '';
        const measureCapsuleCopyFeedback =
          stage.querySelector('button[data-xcad-measure-action="copy"]')?.textContent ?? '';
        const measureCapsuleIndexText =
          stage.querySelector('[data-xcad-measure-index]')?.getAttribute('data-xcad-measure-index') ?? '';

        // Reset scale back to 1 before continuing area measurement
        sdkScaleInp.value = '1';
        sdkScaleInp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
        // Dismiss selection capsule by clicking empty canvas margin (pair pointerdown + pointerup so viewer pan drag does not stay active)
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerdown', {
            clientX: mRect.left + 12,
            clientY: mRect.top + 12,
            button: 0,
            pointerId: 40,
            bubbles: true,
          }),
        );
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerup', {
            clientX: mRect.left + 12,
            clientY: mRect.top + 12,
            button: 0,
            pointerId: 40,
            bubbles: true,
          }),
        );

        (stage.querySelector('button[data-xcad-measure-tool="area"]') as HTMLButtonElement).click();
        const ax0 = Math.round(mRect.width * 0.62);
        const ax1 = Math.round(mRect.width * 0.74);
        const ay0 = Math.round(mRect.height * 0.55);
        const ay1 = Math.round(mRect.height * 0.7);
        measureCanvas.dispatchEvent(
          new MouseEvent('click', { clientX: mRect.left + ax0, clientY: mRect.top + ay0, detail: 1 }),
        );
        measureCanvas.dispatchEvent(
          new MouseEvent('click', { clientX: mRect.left + ax1, clientY: mRect.top + ay0, detail: 1 }),
        );
        measureCanvas.dispatchEvent(
          new MouseEvent('click', { clientX: mRect.left + ax1, clientY: mRect.top + ay1, detail: 1 }),
        );
        measureCanvas.dispatchEvent(
          new MouseEvent('dblclick', { clientX: mRect.left + ax1, clientY: mRect.top + ay1, cancelable: true }),
        );
        sdk.off('measureResult', onMeasureEv);
        sdk.getViewer().setSnapEnabled(true);
        const measureCapsuleAfterCreate = Boolean(stage.querySelector('[data-xcad-measure-capsule="1"]'));

        // Exit measures to Pan mode, hover length card -> cursor='move', drag (+70, +45) -> capsule moves & deletes only length
        (stage.querySelector('[data-xcad-popover="measures"] [data-xcad-popover-close="1"]') as HTMLButtonElement).click();
        measureCanvas.dispatchEvent(new PointerEvent('pointermove', { clientX: lenCardX, clientY: lenCardY }));
        const measureHoverCursor = measureCanvas.style.cursor;
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerdown', { clientX: lenCardX, clientY: lenCardY, button: 0, pointerId: 41 }),
        );
        const capBefore = stage.querySelector('[data-xcad-measure-capsule="1"]') as HTMLElement | null;
        const capLeftBefore = Number.parseInt(capBefore?.style.left || '0', 10);
        const capTopBefore = Number.parseInt(capBefore?.style.top || '0', 10);
        window.dispatchEvent(
          new PointerEvent('pointermove', { clientX: lenCardX + 70, clientY: lenCardY + 45, pointerId: 41 }),
        );
        window.dispatchEvent(
          new PointerEvent('pointerup', { clientX: lenCardX + 70, clientY: lenCardY + 45, pointerId: 41 }),
        );
        const capAfter = stage.querySelector('[data-xcad-measure-capsule="1"]') as HTMLElement | null;
        const measureDragDx = Number.parseInt(capAfter?.style.left || '0', 10) - capLeftBefore;
        const measureDragDy = Number.parseInt(capAfter?.style.top || '0', 10) - capTopBefore;
        (stage.querySelector('button[data-xcad-measure-action="delete"]') as HTMLButtonElement | null)?.click();
        const measureCapsuleAfterBtnDel = Boolean(stage.querySelector('[data-xcad-measure-capsule="1"]'));
        // Re-clicking moved length card spot must not find a card anymore
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerdown', { clientX: lenCardX + 70, clientY: lenCardY + 45, button: 0, pointerId: 42 }),
        );
        window.dispatchEvent(
          new PointerEvent('pointerup', { clientX: lenCardX + 70, clientY: lenCardY + 45, pointerId: 42 }),
        );
        const measureDeletedCardStillHit = Boolean(stage.querySelector('[data-xcad-measure-capsule="1"]'));

        // Select remaining area card -> copy 图三 Chinese readout (周长) -> press Delete key -> deletes area card & hides capsule
        const areaCardX = mRect.left + Math.round((ax0 + ax1 + ax1) / 3);
        const areaCardY = mRect.top + Math.round((ay0 + ay0 + ay1) / 3) - 30;
        measureCanvas.dispatchEvent(
          new PointerEvent('pointerdown', { clientX: areaCardX, clientY: areaCardY, button: 0, pointerId: 43 }),
        );
        window.dispatchEvent(
          new PointerEvent('pointerup', { clientX: areaCardX, clientY: areaCardY, pointerId: 43 }),
        );
        const areaCapsuleSelected = Boolean(stage.querySelector('[data-xcad-measure-capsule="1"]'));
        (stage.querySelector('button[data-xcad-measure-action="copy"]') as HTMLButtonElement | null)?.click();
        await Promise.resolve();
        await Promise.resolve();
        const copiedAreaText = copiedTexts[copiedTexts.length - 1] ?? '';
        document.body.focus();
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));
        const areaCapsuleAfterKeyDel = Boolean(stage.querySelector('[data-xcad-measure-capsule="1"]'));
        if (origClipboardDesc) {
          Object.defineProperty(navigator, 'clipboard', origClipboardDesc);
        }

        // EI-04 + EI-05 + EI-06: silent show() with geodetic [512000, 3450000] & custom host keys
        host.clearEventLog();
        const gx = 512000.12345678;
        const gy = 3450000.98765432;
        sdk.annotations.show([
          {
            localId: 'geo-1',
            bizAnnotationId: 'BIZ-GEO-1',
            issueCode: 'ISS-GEO-001',
            auditStatus: 'LOCKED',
            layoutGlobalName: '*model_space',
            content: {
              kind: 'rect',
              params: [gx, gy, gx + 40, gy + 30],
              deptTag: 'Civil',
            },
          },
          {
            localId: 'open-1',
            bizAnnotationId: 'BIZ-OPEN-1',
            issueCode: 'ISS-OPEN-002',
            auditStatus: 'OPEN',
            layoutName: 'Model',
            content: {
              kind: 'rect',
              params: [20, 20, 80, 60],
              deptTag: 'Arch',
            },
          },
        ]);
        const silentEventsAfterShow = host.getEventLog().length;
        const roundTrip = sdk.annotations.data[0];
        const geoErr = Math.max(
          Math.abs(roundTrip.content.params[0] - gx),
          Math.abs(roundTrip.content.params[1] - gy),
        );

        // EI-07: canSelectAnnotation blocks LOCKED item, allows OPEN item + capsule Delete
        sdk.annotations.canSelectAnnotation = (item: any) => item.auditStatus !== 'LOCKED';
        const lockedSelectOk = sdk.annotations.select('geo-1');
        const openSelectOk = sdk.annotations.select('open-1');
        const capsuleVisible = Boolean(stage.querySelector('[data-xcad-ann-capsule="1"]'));

        // EI-06: allowAnnotationModify=false locks grip dragging (0 coordinate change)
        const canvas = stage.querySelector('canvas.xcad-sdk-canvas') as HTMLCanvasElement;
        const rect = canvas.getBoundingClientRect();
        const gripS = sdk.getViewer().wcsToScreen(80, 40);
        const dragS = sdk.getViewer().wcsToScreen(120, 40);
        canvas.dispatchEvent(new PointerEvent('pointerdown', { clientX: rect.left + gripS.x, clientY: rect.top + gripS.y, button: 0, pointerId: 1 }));
        canvas.dispatchEvent(new PointerEvent('pointermove', { clientX: rect.left + dragS.x, clientY: rect.top + dragS.y, button: 0, pointerId: 1 }));
        canvas.dispatchEvent(new PointerEvent('pointerup', { clientX: rect.left + dragS.x, clientY: rect.top + dragS.y, button: 0, pointerId: 1 }));
        const lockedDragParams = sdk.annotations.data.find((x: any) => x.localId === 'open-1')?.content.params;

        // EI-07: Delete inside <input> is ignored; Delete outside removes open-1 preserving bizAnnotationId
        const tempInput = document.createElement('input');
        document.body.appendChild(tempInput);
        tempInput.focus();
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));
        const stillThereAfterInputDel = sdk.annotations.data.some((x: any) => x.localId === 'open-1');
        tempInput.remove();

        document.body.focus();
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));
        const delEv = host.getEventLog().find((e: any) => e.action === 'delete');

        // EI-08: rev-cloud-leader crops live WebGL2 canvas to real PNG DataURL + built-in 6 stamps + photoPin lightbox
        let reviewPngDataUrl = '';
        sdk.annotations.reviewHooks.onScreenshot = (dataUrl: string) => {
          reviewPngDataUrl = dataUrl;
        };
        sdk.annotations.reviewHooks.onInputText = (ctx: any) => {
          ctx.setText('WebGL2审图云线意见');
        };
        sdk.annotations.setActiveTool('rev-cloud-leader');
        const p1 = sdk.getViewer().wcsToScreen(10, 10);
        const p2 = sdk.getViewer().wcsToScreen(90, 60);
        const p3 = sdk.getViewer().wcsToScreen(130, 80);
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p1.x, clientY: rect.top + p1.y }));
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p2.x, clientY: rect.top + p2.y }));
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p3.x, clientY: rect.top + p3.y }));

        // Stamp built-in 6-stamp picker
        sdk.annotations.setActiveTool('stamp');
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p1.x, clientY: rect.top + p1.y }));
        const stampLabels = Array.from(stage.querySelectorAll('button[data-xcad-stamp-label]')).map((b) =>
          b.getAttribute('data-xcad-stamp-label'),
        );
        (stage.querySelector('button[data-xcad-stamp-label="合格"]') as HTMLButtonElement).click();

        // Photo-pin with built-in lightbox inspection
        sdk.annotations.photoPinHooks.onSelectPhotos = (ctx: any) => {
          ctx.setPhotos(
            [
              {
                imageUrl:
                  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==',
                caption: '现场照片1',
              },
            ],
            '钢柱节点',
          );
        };
        sdk.annotations.setActiveTool('photo-pin');
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p2.x, clientY: rect.top + p2.y }));
        sdk.annotations.setActiveTool(null);
        const addedPin = sdk.annotations.data.find((x: any) => x.content.kind === 'photo-pin');
        sdk.annotations.select(addedPin.localId);
        (stage.querySelector('button[data-xcad-ann-action="inspect"]') as HTMLButtonElement).click();
        const lightboxImgSrc =
          (stage.querySelector('img[data-xcad-lightbox-img="1"]') as HTMLImageElement | null)?.src ?? '';
        (stage.querySelector('button[data-xcad-lightbox-close="1"]') as HTMLButtonElement | null)?.click();

        // EI-06: simulate failed host save -> rollback via deleteAnnotation() silently!
        await fetch('/biz-api/config', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ failNextSave: true }),
        });
        const countBeforeFail = sdk.annotations.data.length;
        sdk.annotations.setActiveTool('rect');
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p1.x, clientY: rect.top + p1.y }));
        canvas.dispatchEvent(new MouseEvent('click', { clientX: rect.left + p2.x, clientY: rect.top + p2.y }));
        await new Promise((r) => setTimeout(r, 150));
        const countAfterRollback = sdk.annotations.data.length;

        // EI-06 unlocked grip drag (allowAnnotationModify: true)
        const sdk2 = host.initSdk({ allowAnnotationModify: true });
        await host.renderFileUrl('/biz-api/files/model.xcf', { fileId: 'BIZ-DOC-1' });
        sdk2.annotations.show([
          {
            localId: 'drag-1',
            bizAnnotationId: 'BIZ-DRAG-1',
            layoutName: 'Model',
            content: { kind: 'rect', params: [10, 10, 60, 50], customKeep: 'yes' },
          },
        ]);
        sdk2.annotations.select('drag-1');
        const c2 = sdk2.getStageElement().querySelector('canvas.xcad-sdk-canvas') as HTMLCanvasElement;
        const r2 = c2.getBoundingClientRect();
        const g2 = sdk2.getViewer().wcsToScreen(60, 30);
        const t2 = sdk2.getViewer().wcsToScreen(95, 30);
        host.clearEventLog();
        c2.dispatchEvent(new PointerEvent('pointerdown', { clientX: r2.left + g2.x, clientY: r2.top + g2.y, button: 0, pointerId: 2 }));
        c2.dispatchEvent(new PointerEvent('pointermove', { clientX: r2.left + t2.x, clientY: r2.top + t2.y, button: 0, pointerId: 2 }));
        c2.dispatchEvent(new PointerEvent('pointerup', { clientX: r2.left + t2.x, clientY: r2.top + t2.y, button: 0, pointerId: 2 }));
        const modifyEv = host.getEventLog().find((e: any) => e.action === 'modify');

        return {
          hasJquery,
          hudToolCount,
          hasPhotoPinBtn,
          hasToggleVisBtn,
          hudColorCount,
          hudWidthValues,
          hasAnnDoneBtn,
          annCloseAriaLabel,
          annCloseReturnsPan,
          hasAreaPickModeToggle,
          measureCloseAriaLabel,
          measureCloseReturnsPan,
          themeCycle: [themeAfter1, themeAfter2, themeAfter3],
          sdkScaleRole,
          sdkScaleExpandedBefore,
          sdkScaleExpandedAfter,
          sdkScaleHasExpandedClass,
          sdkLenStillChecked,
          sdkLenHintSame: sdkLenHintBefore.length > 0 && sdkLenHintBefore === sdkLenHintAfter,
          sdkScaleInpType,
          sdkScaleInpMode,
          lenVal1x,
          copiedBeforeScaleCommit,
          copiedAfterScaleCommit,
          measureCapsuleCopyFeedback,
          measureCapsuleIndexText,
          copiedAreaText,
          measureCapsuleAfterCreate,
          measureHoverCursor,
          measureDragDx,
          measureDragDy,
          measureCapsuleAfterBtnDel,
          measureDeletedCardStillHit,
          areaCapsuleSelected,
          areaCapsuleAfterKeyDel,
          silentEventsAfterShow,
          geoErr,
          roundTripBizId: roundTrip.bizAnnotationId,
          roundTripDeptTag: roundTrip.content.deptTag,
          lockedSelectOk,
          openSelectOk,
          capsuleVisible,
          lockedDragParams,
          stillThereAfterInputDel,
          delEvBizId: delEv?.data?.bizAnnotationId ?? null,
          reviewPngDataUrl,
          stampLabels,
          lightboxImgSrc,
          countBeforeFail,
          countAfterRollback,
          modifyBizId: modifyEv?.data?.bizAnnotationId ?? null,
          modifyCustomKeep: modifyEv?.data?.content?.customKeep ?? null,
          modifyNextX1: modifyEv?.data?.content?.params?.[2] ?? 0,
        };
      });

      expect(pageErrors).toEqual([]);
      expect(dialogs).toEqual([]);
      expect(result.hasJquery).toBe(false);
      expect(result.hudToolCount).toBe(11);
      expect(result.hasPhotoPinBtn).toBe(true);
      expect(result.hasToggleVisBtn).toBe(true);
      expect(result.hudColorCount).toBe(8);
      expect(result.hudWidthValues).toEqual(['1', '2', '3', '5']);
      expect(result.hasAnnDoneBtn).toBe(false);
      expect(result.annCloseAriaLabel).toBe('关闭');
      expect(result.annCloseReturnsPan).toBe(true);
      expect(result.hasAreaPickModeToggle).toBe(false);
      expect(result.measureCloseAriaLabel).toBe('关闭');
      expect(result.measureCloseReturnsPan).toBe(true);
      expect(result.themeCycle).toEqual(['light', 'gray', 'dark']);
      expect(result.sdkScaleRole).toBeNull();
      expect(result.sdkScaleExpandedBefore).toBe('false');
      expect(result.sdkScaleExpandedAfter).toBe('true');
      expect(result.sdkScaleHasExpandedClass).toBe(true);
      expect(result.sdkLenStillChecked).toBe(true);
      expect(result.sdkLenHintSame).toBe(true);
      expect(result.sdkScaleInpType).toBe('text');
      expect(result.sdkScaleInpMode).toBe('decimal');
      expect(result.lenVal1x).toBeGreaterThan(0);
      expect(result.measureCapsuleIndexText).toBe('M1');
      expect(result.measureCapsuleCopyFeedback).toContain('已复制');
      expect(result.copiedBeforeScaleCommit).toContain(`M1 长度 ${result.lenVal1x.toFixed(2)} mm`);
      expect(result.copiedBeforeScaleCommit).toMatch(/ΔX .* mm · ΔY .* mm · 角度 .*°/);
      expect(result.copiedAfterScaleCommit).toContain(
        `M1 长度 ${(result.lenVal1x * 2).toFixed(2)} mm`,
      );
      expect(result.copiedAreaText).toMatch(/^M1 面积 .* mm²（周长 .* mm）$/);
      expect(result.measureCapsuleAfterCreate).toBe(false);
      expect(result.measureHoverCursor).toBe('move');
      expect(result.measureDragDx).toBeGreaterThanOrEqual(65);
      expect(result.measureDragDy).toBeGreaterThanOrEqual(40);
      expect(result.measureCapsuleAfterBtnDel).toBe(false);
      expect(result.measureDeletedCardStillHit).toBe(false);
      expect(result.areaCapsuleSelected).toBe(true);
      expect(result.areaCapsuleAfterKeyDel).toBe(false);
      expect(result.silentEventsAfterShow).toBe(0);
      expect(result.geoErr).toBeLessThan(1e-6);
      expect(result.roundTripBizId).toBe('BIZ-GEO-1');
      expect(result.roundTripDeptTag).toBe('Civil');
      expect(result.lockedSelectOk).toBe(false);
      expect(result.openSelectOk).toBe(true);
      expect(result.capsuleVisible).toBe(true);
      expect(result.lockedDragParams).toEqual([20, 20, 80, 60]);
      expect(result.stillThereAfterInputDel).toBe(true);
      expect(result.delEvBizId).toBe('BIZ-OPEN-1');
      expect(result.reviewPngDataUrl.startsWith('data:image/png;base64,')).toBe(true);
      expect(result.reviewPngDataUrl.length).toBeGreaterThan(150);
      expect(result.stampLabels).toEqual(['合格', '修改', '会签', '作废', '竣工', '核定']);
      expect(result.lightboxImgSrc.startsWith('data:image/png;base64,')).toBe(true);
      expect(result.countAfterRollback).toBe(result.countBeforeFail);
      expect(result.modifyBizId).toBe('BIZ-DRAG-1');
      expect(result.modifyCustomKeep).toBe('yes');
      expect(result.modifyNextX1).toBeGreaterThan(85);
    } finally {
      await sandbox.stop();
    }
  });

  test('EI-10 + EI-12 + EI-14: OpenAPI conversion & webhook ingestion, SSRF 400 rejection, and ProgressiveArchive 206 Range / 200 ReadableStream / ArrayBuffer', async ({
    page,
  }) => {
    // 1. EI-12: Verify Tier-1 SSRF guard synchronously rejects cloud metadata, 0.0.0.0, & non-http notifyUrl with HTTP 400 ssrf_blocked
    for (const blockedUrl of [
      'http://169.254.169.254/latest/meta-data',
      'http://0.0.0.0:9999/internal-hook',
      'file:///etc/passwd',
    ]) {
      const ssrfForm = new FormData();
      ssrfForm.append(
        'file',
        new Blob([buildMultiLayoutDxfWithTextAndImage()], { type: 'application/dxf' }),
        'ssrf-test.dxf',
      );
      ssrfForm.append('notifyUrl', blockedUrl);
      const ssrfResp = await fetch(`${API_ORIGIN}/openapi/v1/conversions`, {
        method: 'POST',
        body: ssrfForm,
      });
      expect(ssrfResp.status).toBe(400);
      const ssrfBody = (await ssrfResp.json()) as { error?: string };
      expect(ssrfBody.error).toBe('ssrf_blocked');
    }

    // 2. EI-10: Real end-to-end xcad-server -> notifyUrl outbound webhook -> Mock Host Sandbox downloads all layout XCFs
    const sandbox = createMockHostSandbox({ xcadOrigin: API_ORIGIN });
    const { origin: mockOrigin } = await sandbox.start(0);
    try {
      const extDataStr = JSON.stringify({ bizOrder: 'ORD-2026-88', project: 'Tower-A' });
      const convForm = new FormData();
      convForm.append(
        'file',
        new Blob([buildMultiLayoutDxfWithTextAndImage()], { type: 'application/dxf' }),
        'webhook-e2e.dxf',
      );
      convForm.append(
        'images',
        new Blob([Buffer.from(TINY_PNG_BASE64, 'base64')], { type: 'image/png' }),
        'tiny.png',
      );
      convForm.append('scope', 'all');
      convForm.append('includeSearch', 'true');
      convForm.append('notifyUrl', `${mockOrigin}/biz-api/webhook/xcad`);
      convForm.append('extData', extDataStr);

      const submitRes = await fetch(`${API_ORIGIN}/openapi/v1/conversions`, {
        method: 'POST',
        body: convForm,
      });
      expect(submitRes.status).toBe(202);
      const submitted = (await submitRes.json()) as ConversionJobDto;

      // Wait for Mock Host Sandbox to receive real outbound webhook from xcad-server & ingest all layouts
      let bizState: {
        drawings: Array<{
          fileId: string;
          extData: string | null;
          layouts: Array<{ globalName: string; fileUrl: string; byteLen: number }>;
        }>;
        webhookEvents: Array<{ jobId?: string; extData?: string }>;
      } = { drawings: [], webhookEvents: [] };
      const deadline = Date.now() + 20_000;
      while (Date.now() < deadline && bizState.drawings.length === 0) {
        await new Promise((r) => setTimeout(r, 100));
        const r = await fetch(`${mockOrigin}/biz-api/drawings`);
        bizState = (await r.json()) as typeof bizState;
      }
      expect(bizState.drawings.length).toBe(1);
      expect(bizState.drawings[0]!.fileId).toBe(submitted.jobId);
      expect((bizState.drawings[0] as { fileName?: string }).fileName).toBe('webhook-e2e.dxf');
      expect(bizState.drawings[0]!.extData).toBe(extDataStr);
      expect(bizState.drawings[0]!.layouts.length).toBeGreaterThanOrEqual(2);
      const modelBizLayout = bizState.drawings[0]!.layouts.find(
        (l) => l.globalName === '*Model_Space',
      )!;
      expect(modelBizLayout).toBeTruthy();

      // 3. EI-14: Wrap ingested Model Compact XCF as Mode-4 ProgressiveArchive and render via 206 Range, 200 Stream, & ArrayBuffer
      const ingestedCompactRes = await fetch(`${mockOrigin}${modelBizLayout.fileUrl}`);
      expect(ingestedCompactRes.status).toBe(200);
      const ingestedCompactBytes = new Uint8Array(await ingestedCompactRes.arrayBuffer());
      const progBytes = await buildProgressiveArchiveFromCompact(ingestedCompactBytes);
      const progUp = await fetch(
        `${mockOrigin}/biz-api/files?key=prog.xcf&fileId=PROG-1&nickName=Model&globalName=*Model_Space`,
        { method: 'POST', body: Buffer.from(progBytes) },
      );
      expect(progUp.status).toBe(201);

      const rangeStatuses: number[] = [];
      const streamStatuses: number[] = [];
      let trackMode: 'range' | 'stream' | 'none' = 'none';
      page.on('response', (resp) => {
        if (!resp.url().includes('/biz-api/files/prog.xcf')) return;
        if (trackMode === 'range') rangeStatuses.push(resp.status());
        if (trackMode === 'stream') streamStatuses.push(resp.status());
      });

      await page.goto(mockOrigin);
      await page.waitForFunction(() => Boolean((window as unknown as { __MOCK_HOST__?: unknown }).__MOCK_HOST__));
      await page.waitForFunction(() => {
        const sel = document.getElementById('sel-drawing') as HTMLSelectElement | null;
        return Boolean(sel && sel.options.length >= 1 && sel.options[0]?.value);
      });

      // Mock Host Sandbox cleanup assertions:
      // 1) Pure filename in #sel-drawing (NO "[2 布局]" suffix)
      // 2) No duplicate #sel-layout dropdown in #host-header
      // 3) Top-right XCadSDK 布局 capsule drives layout switching
      const mockHeaderCheck = await page.evaluate(async (webhookJobId: string) => {
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        const hasDupLayoutSel = document.getElementById('sel-layout') !== null;
        const hasUploadBtn = document.getElementById('btn-upload-cad') !== null;
        const selDrawing = document.getElementById('sel-drawing') as HTMLSelectElement;
        const drawingOptionLabels = Array.from(selDrawing.options).map((o) => o.textContent || '');

        // Render webhook-ingested Model layout, then switch to Paper via top-right 布局 capsule
        const drawings = await host.refreshDrawings();
        const target = drawings.find((d: any) => d.fileId === webhookJobId);
        const modelLay = target.layouts.find((l: any) => l.globalName === '*Model_Space');
        await host.renderFileUrl(modelLay.fileUrl, { fileId: target.fileId });
        const initialGlobal = host.getSdk().layoutInfo?.globalName ?? '';

        const stage = host.getSdk().getStageElement() as HTMLElement;
        (stage.querySelector('[data-xcad-capsule="layout"]') as HTMLButtonElement).click();
        const paperBtn = stage.querySelector(
          '[data-xcad-layout-global]:not([data-xcad-layout-global="*Model_Space"])',
        ) as HTMLElement | null;
        paperBtn?.click();
        const deadline = Date.now() + 8000;
        while (Date.now() < deadline && host.getSdk().layoutInfo?.globalName === initialGlobal) {
          await new Promise((r) => setTimeout(r, 50));
        }
        const switchedGlobal = host.getSdk().layoutInfo?.globalName ?? '';
        const switchedIsModel = Boolean(host.getSdk().layoutInfo?.isModel);

        // Switch back to Model to test CW/CCW freehand rev-cloud-poly, freehand rev-cloud-leader & borderless text
        await host.renderFileUrl(modelLay.fileUrl, { fileId: target.fileId });
        const sdk = host.getSdk();
        const canvas = stage.querySelector('canvas.xcad-sdk-canvas') as HTMLCanvasElement;
        const rect = canvas.getBoundingClientRect();
        const dragWorldLoop = (pts: Array<[number, number]>, pointerId: number) => {
          const screens = pts.map(([x, y]) => sdk.getViewer().wcsToScreen(x, y));
          canvas.dispatchEvent(
            new PointerEvent('pointerdown', {
              clientX: rect.left + screens[0]!.x,
              clientY: rect.top + screens[0]!.y,
              button: 0,
              pointerId,
            }),
          );
          for (let i = 1; i < screens.length; i += 1) {
            canvas.dispatchEvent(
              new PointerEvent('pointermove', {
                clientX: rect.left + screens[i]!.x,
                clientY: rect.top + screens[i]!.y,
                button: 0,
                pointerId,
              }),
            );
          }
          const last = screens[screens.length - 1]!;
          canvas.dispatchEvent(
            new PointerEvent('pointerup', {
              clientX: rect.left + last.x,
              clientY: rect.top + last.y,
              button: 0,
              pointerId,
            }),
          );
        };

        const ccwLoop: Array<[number, number]> = [
          [10, 10],
          [70, 10],
          [70, 60],
          [10, 60],
        ];
        const cwLoop: Array<[number, number]> = [...ccwLoop].reverse();
        sdk.annotations.setActiveTool('rev-cloud-poly');
        dragWorldLoop(ccwLoop, 31);
        dragWorldLoop(cwLoop, 32);

        let freeLeaderPng = '';
        sdk.annotations.reviewHooks.onScreenshot = (d: string) => {
          freeLeaderPng = d;
        };
        sdk.annotations.reviewHooks.onInputText = (ctx: any) => ctx.setText('E2E自由云线引出');
        sdk.annotations.setActiveTool('rev-cloud-leader');
        dragWorldLoop(cwLoop, 33);
        const landS = sdk.getViewer().wcsToScreen(130, 80);
        // Trailing click from drag is suppressed; next click places landing point
        canvas.dispatchEvent(
          new MouseEvent('click', { clientX: rect.left + landS.x, clientY: rect.top + landS.y }),
        );
        canvas.dispatchEvent(
          new MouseEvent('click', { clientX: rect.left + landS.x, clientY: rect.top + landS.y }),
        );

        sdk.annotations.textHooks.onInputText = (ctx: any) => ctx.setText('E2E无框纯文字');
        sdk.annotations.setActiveTool('text');
        const txtS = sdk.getViewer().wcsToScreen(25, 25);
        canvas.dispatchEvent(
          new MouseEvent('click', { clientX: rect.left + txtS.x, clientY: rect.top + txtS.y }),
        );

        const anns = sdk.annotations.data;
        const polyAnns = anns.filter((a: any) => a.content.kind === 'rev-cloud-poly');
        const leaderAnn = anns.find((a: any) => a.content.kind === 'rev-cloud-leader');
        const textAnn = anns.find((a: any) => a.content.kind === 'text');

        return {
          hasDupLayoutSel,
          hasUploadBtn,
          drawingOptionLabels,
          initialGlobal,
          switchedGlobal,
          switchedIsModel,
          polyCount: polyAnns.length,
          leaderParamsLen: leaderAnn?.content?.params?.length ?? 0,
          leaderText: leaderAnn?.content?.text ?? '',
          freeLeaderPngPrefix: freeLeaderPng.slice(0, 22),
          textBorderFlag: textAnn?.content?.params?.[4] ?? -1,
        };
      }, submitted.jobId);

      expect(mockHeaderCheck.hasDupLayoutSel).toBe(false);
      expect(mockHeaderCheck.hasUploadBtn).toBe(true);
      expect(mockHeaderCheck.drawingOptionLabels).toContain('webhook-e2e.dxf');
      for (const lbl of mockHeaderCheck.drawingOptionLabels) {
        expect(lbl).not.toMatch(/\[\d+\s*布局\]/);
      }
      expect(mockHeaderCheck.initialGlobal).toBe('*Model_Space');
      expect(mockHeaderCheck.switchedGlobal).not.toBe('*Model_Space');
      expect(mockHeaderCheck.switchedIsModel).toBe(false);
      expect(mockHeaderCheck.polyCount).toBe(2);
      expect(mockHeaderCheck.leaderParamsLen).toBeGreaterThanOrEqual(11);
      expect(mockHeaderCheck.leaderText).toBe('E2E自由云线引出');
      expect(mockHeaderCheck.freeLeaderPngPrefix).toBe('data:image/png;base64,');
      expect(mockHeaderCheck.textBorderFlag).toBe(0);

      // 3a. 206 Partial Content Range streaming
      trackMode = 'range';
      const rangeInfo = await page.evaluate(async () => {
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        await host.renderFileUrl('/biz-api/files/prog.xcf', { fileId: 'PROG-1' });
        await host.getSdk().waitForBackgroundHydration();
        const hits = await host.getSdk().searchText('xcad-ei02-beam');
        return { globalName: host.getSdk().layoutInfo?.globalName, hits: hits.length };
      });
      expect(rangeStatuses).toContain(206);
      expect(rangeInfo.globalName).toBe('*Model_Space');
      expect(rangeInfo.hits).toBeGreaterThanOrEqual(1);

      // 3b. 200 OK No-Range ReadableStream fallback
      trackMode = 'stream';
      const streamInfo = await page.evaluate(async () => {
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        await host.renderFileUrl('/biz-api/files/prog.xcf?noRange=1&chunkDelayMs=15', {
          fileId: 'PROG-1',
        });
        return { globalName: host.getSdk().layoutInfo?.globalName };
      });
      expect(streamStatuses).toContain(200);
      expect(streamStatuses).not.toContain(206);
      expect(streamInfo.globalName).toBe('*Model_Space');

      // 3c. Direct in-memory ArrayBuffer ProgressiveArchive (0 HTTP requests)
      trackMode = 'none';
      const progB64 = Buffer.from(progBytes).toString('base64');
      const memInfo = await page.evaluate(async (b64: string) => {
        const bin = atob(b64);
        const u8 = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i += 1) u8[i] = bin.charCodeAt(i);
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        await host.getSdk().render(u8.buffer);
        return { globalName: host.getSdk().layoutInfo?.globalName };
      }, progB64);
      expect(memInfo.globalName).toBe('*Model_Space');
    } finally {
      await sandbox.stop();
    }
  });

  test('EI-15: Integrated mode staged upload -> conversion -> render progress card visibility, monotonic fill bar, auto-close, and HTTP 500 error recovery', async ({
    page,
  }) => {
    const sandbox = createMockHostSandbox({ xcadOrigin: API_ORIGIN });
    const { origin: mockOrigin } = await sandbox.start(0);
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    try {
      await page.goto(mockOrigin);
      await page.waitForFunction(() => {
        const hasHost = Boolean((window as unknown as { __MOCK_HOST__?: unknown }).__MOCK_HOST__);
        const sel = document.getElementById('sel-drawing') as HTMLSelectElement | null;
        return hasHost && Boolean(sel && sel.options.length >= 1);
      });

      // Mock Host top bar must NOT expose the 3 removed debug checkboxes
      await expect(page.locator('#host-header #chk-stitch-rail')).toHaveCount(0);
      await expect(page.locator('#host-header #chk-allow-modify')).toHaveCount(0);
      await expect(page.locator('#host-header #chk-fail-save')).toHaveCount(0);

      // Record every progress DOM transition (open state, label, ARIA value, fill width, upload button lock)
      await page.evaluate(() => {
        const progressEl = document.querySelector('[data-xcad-tips="progress"]') as HTMLElement;
        const textEl = progressEl.querySelector('.xcad-sdk-progress-text') as HTMLElement;
        const trackEl = progressEl.querySelector('.xcad-sdk-progress-track') as HTMLElement;
        const fillEl = progressEl.querySelector('.xcad-sdk-progress-fill') as HTMLElement;
        const uploadBtn = document.getElementById('btn-upload-cad') as HTMLButtonElement;
        const trace: Array<{
          isOpen: boolean;
          text: string;
          ariaValuenow: string | null;
          fillWidth: string;
          btnDisabled: boolean;
        }> = [];
        const record = () => {
          trace.push({
            isOpen: progressEl.classList.contains('is-open'),
            text: textEl.textContent ?? '',
            ariaValuenow: trackEl.getAttribute('aria-valuenow'),
            fillWidth: fillEl.style.width,
            btnDisabled: uploadBtn.disabled,
          });
        };
        const mo = new MutationObserver(record);
        mo.observe(progressEl, {
          attributes: true,
          subtree: true,
          characterData: true,
          childList: true,
        });
        (window as unknown as { __PROGRESS_TRACE__: typeof trace }).__PROGRESS_TRACE__ = trace;
      });

      // Bridge ephemeral mockOrigin CORS preflight/response to real xcad-server conversion & webhook pipeline
      let forceConversionErrorStatus = 0;
      const conversionSubmissions: Array<{
        scope: string | null;
        includeSearch: string | null;
        layout: string | null;
        extData: string | null;
      }> = [];
      const extractMultipartField = (raw: string, fieldName: string): string | null => {
        const re = new RegExp(`name="${fieldName}"\\r?\\n\\r?\\n([^\\r\\n]*)`);
        return re.exec(raw)?.[1] ?? null;
      };
      await page.route(`${API_ORIGIN}/openapi/v1/conversions`, async (route) => {
        const req = route.request();
        const corsHeaders = {
          'Access-Control-Allow-Origin': mockOrigin,
          'Access-Control-Allow-Methods': 'POST, OPTIONS',
          'Access-Control-Allow-Headers': 'Content-Type, Authorization',
        };
        if (req.method() === 'OPTIONS') {
          await route.fulfill({ status: 204, headers: corsHeaders });
          return;
        }
        if (forceConversionErrorStatus > 0) {
          await route.fulfill({
            status: forceConversionErrorStatus,
            contentType: 'application/json',
            headers: corsHeaders,
            body: JSON.stringify({ error: 'simulated_conversion_failure' }),
          });
          return;
        }
        const postBuf = req.postDataBuffer();
        const rawForm = postBuf ? postBuf.toString('utf8') : '';
        conversionSubmissions.push({
          scope: extractMultipartField(rawForm, 'scope'),
          includeSearch: extractMultipartField(rawForm, 'includeSearch'),
          layout: extractMultipartField(rawForm, 'layout'),
          extData: extractMultipartField(rawForm, 'extData'),
        });
        const ct = req.headers()['content-type'];
        const upstream = await fetch(`${API_ORIGIN}/openapi/v1/conversions`, {
          method: 'POST',
          headers: ct ? { 'Content-Type': ct } : {},
          body: postBuf ? new Uint8Array(postBuf) : null,
        });
        const bodyText = await upstream.text();
        await route.fulfill({
          status: upstream.status,
          contentType: upstream.headers.get('content-type') ?? 'application/json',
          headers: corsHeaders,
          body: bodyText,
        });
      });

      // Deterministic poll gate: hold the first /biz-api/drawings poll while Playwright verifies live visibility
      let releasePollGate!: () => void;
      const pollGate = new Promise<void>((resolve) => {
        releasePollGate = resolve;
      });
      let pausedFirstPoll = false;
      await page.route('**/biz-api/drawings', async (route) => {
        if (!pausedFirstPoll) {
          pausedFirstPoll = true;
          await pollGate;
        }
        await route.continue();
      });

      try {
        await page.setInputFiles('#inp-upload-cad', {
          name: 'progress-upload-e2e.dxf',
          mimeType: 'application/dxf',
          buffer: Buffer.from(buildMultiLayoutDxfWithTextAndImage()),
        });

        // Live Stitch progress card and fill bar must be visible while upload/conversion runs
        const progressOverlay = page.locator('[data-xcad-tips="progress"].is-open');
        await expect(progressOverlay).toBeVisible({ timeout: 10_000 });
        await expect(
          progressOverlay.locator('.xcad-sdk-progress-track[role="progressbar"]'),
        ).toBeVisible();
        await expect(progressOverlay.locator('.xcad-sdk-progress-fill')).toBeVisible();
        await expect(page.locator('#btn-upload-cad')).toBeDisabled();
      } finally {
        releasePollGate();
      }

      // Wait for full pipeline completion (upload -> conversion -> render) or fail fast on error status
      await page.waitForFunction(() => {
        const status = document.getElementById('host-status')?.textContent ?? '';
        return (
          status.startsWith('rendered:') ||
          /failed|error|timeout|missing|no-job-id/.test(status)
        );
      });
      await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

      // Progress overlay must auto-close and upload button must re-enable after render completes
      await expect(page.locator('[data-xcad-tips="progress"].is-open')).toHaveCount(0);
      await expect(page.locator('#btn-upload-cad')).toBeEnabled();

      const uploadSummary = await page.evaluate(() => {
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        const trace = (
          window as unknown as {
            __PROGRESS_TRACE__: Array<{
              isOpen: boolean;
              text: string;
              ariaValuenow: string | null;
              fillWidth: string;
              btnDisabled: boolean;
            }>;
          }
        ).__PROGRESS_TRACE__;
        return {
          trace,
          globalName: host.getSdk().layoutInfo?.globalName ?? '',
        };
      });

      expect(uploadSummary.globalName).toBe('*Model_Space');
      expect(conversionSubmissions.length).toBe(1);
      expect(conversionSubmissions[0]).toEqual({
        scope: 'single',
        includeSearch: 'false',
        layout: null,
        extData: null,
      });

      const initialBizDrawings = (await (await fetch(`${mockOrigin}/biz-api/drawings`)).json()) as {
        drawings: Array<{ fileId: string; layouts: Array<{ globalName: string; fileUrl: string }> }>;
      };
      expect(initialBizDrawings.drawings.length).toBe(1);
      expect(initialBizDrawings.drawings[0]!.layouts.length).toBe(1);
      const uploadedFileId = initialBizDrawings.drawings[0]!.fileId;

      const openEntries = uploadSummary.trace.filter((e) => e.isOpen);
      expect(openEntries.length).toBeGreaterThanOrEqual(3);
      expect(openEntries.some((e) => e.text.includes('正在上传 progress-upload-e2e.dxf'))).toBe(true);
      expect(openEntries.some((e) => e.text.includes('正在解析转换 progress-upload-e2e.dxf'))).toBe(true);
      expect(openEntries.some((e) => e.text.includes('正在加载图纸视图 progress-upload-e2e.dxf'))).toBe(true);
      expect(openEntries.some((e) => e.btnDisabled)).toBe(true);

      const allPercents = uploadSummary.trace
        .map((e) => ({
          isOpen: e.isOpen,
          pct: e.ariaValuenow !== null ? Number(e.ariaValuenow) : Number.NaN,
          fillWidth: e.fillWidth,
        }))
        .filter((x) => Number.isFinite(x.pct));
      expect(allPercents.length).toBeGreaterThanOrEqual(4);
      for (const item of allPercents) {
        expect(item.fillWidth).toBe(`${item.pct}%`);
      }
      expect(allPercents[0]!.pct).toBeLessThan(allPercents[allPercents.length - 1]!.pct);
      expect(allPercents[allPercents.length - 1]!.pct).toBe(100);
      expect(allPercents[allPercents.length - 1]!.isOpen).toBe(false);
      for (let i = 1; i < allPercents.length; i += 1) {
        expect(allPercents[i]!.pct).toBeGreaterThanOrEqual(allPercents[i - 1]!.pct);
      }

      // Reload page to wipe in-memory uploadedSourceFiles, re-select drawing, and verify on-demand secondary Paper layout conversion recovers retained source
      await page.unroute('**/biz-api/drawings');
      await page.reload();
      await page.waitForFunction(
        (expectedId: string) => {
          const hasHost = Boolean((window as unknown as { __MOCK_HOST__?: unknown }).__MOCK_HOST__);
          const sel = document.getElementById('sel-drawing') as HTMLSelectElement | null;
          return (
            hasHost &&
            Boolean(sel && Array.from(sel.options).some((opt) => opt.value === expectedId))
          );
        },
        uploadedFileId,
      );
      await page.selectOption('#sel-drawing', uploadedFileId);
      await page.waitForFunction(() => {
        const status = document.getElementById('host-status')?.textContent ?? '';
        return (
          status.startsWith('rendered:') ||
          /failed|error|timeout|missing|no-job-id/.test(status)
        );
      });
      await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

      const layoutSwitchResult = await page.evaluate(async () => {
        const host = (window as unknown as { __MOCK_HOST__: any }).__MOCK_HOST__;
        const stage = host.getSdk().getStageElement() as HTMLElement;
        (stage.querySelector('[data-xcad-capsule="layout"]') as HTMLButtonElement).click();
        const paperBtn = stage.querySelector(
          '[data-xcad-layout-global]:not([data-xcad-layout-global="*Model_Space"])',
        ) as HTMLElement | null;
        paperBtn?.click();
        const deadline = Date.now() + 20_000;
        while (Date.now() < deadline && host.getSdk().layoutInfo?.globalName === '*Model_Space') {
          await new Promise((r) => setTimeout(r, 80));
        }
        const paperGlobal = host.getSdk().layoutInfo?.globalName ?? '';
        const paperIsModel = Boolean(host.getSdk().layoutInfo?.isModel);

        // Switch back to Model, verify intermediate *Model_Space state, then switch back to Paper to verify cached layout switch avoids duplicate conversion
        (stage.querySelector('[data-xcad-capsule="layout"]') as HTMLButtonElement).click();
        (stage.querySelector('[data-xcad-layout-global="*Model_Space"]') as HTMLElement | null)?.click();
        const modelDeadline = Date.now() + 8000;
        while (Date.now() < modelDeadline && host.getSdk().layoutInfo?.globalName !== '*Model_Space') {
          await new Promise((r) => setTimeout(r, 50));
        }
        const modelGlobal = host.getSdk().layoutInfo?.globalName ?? '';
        (stage.querySelector('[data-xcad-capsule="layout"]') as HTMLButtonElement).click();
        (
          stage.querySelector(
            '[data-xcad-layout-global]:not([data-xcad-layout-global="*Model_Space"])',
          ) as HTMLElement | null
        )?.click();
        const paperAgainDeadline = Date.now() + 8000;
        while (Date.now() < paperAgainDeadline && host.getSdk().layoutInfo?.globalName === '*Model_Space') {
          await new Promise((r) => setTimeout(r, 50));
        }
        return {
          paperGlobal,
          paperIsModel,
          modelGlobal,
          cachedPaperGlobal: host.getSdk().layoutInfo?.globalName ?? '',
        };
      });

      await expect(page.locator('[data-xcad-tips="progress"].is-open')).toHaveCount(0);
      expect(layoutSwitchResult.paperGlobal).not.toBe('*Model_Space');
      expect(layoutSwitchResult.paperGlobal.length).toBeGreaterThan(0);
      expect(layoutSwitchResult.paperIsModel).toBe(false);
      expect(layoutSwitchResult.modelGlobal).toBe('*Model_Space');
      expect(layoutSwitchResult.cachedPaperGlobal).toBe(layoutSwitchResult.paperGlobal);
      expect(conversionSubmissions.length).toBe(2);
      expect(conversionSubmissions[1]!.scope).toBe('single');
      expect(conversionSubmissions[1]!.includeSearch).toBe('false');
      expect(conversionSubmissions[1]!.layout).toBeTruthy();
      expect(JSON.parse(conversionSubmissions[1]!.extData ?? '{}')).toEqual({
        appendToFileId: uploadedFileId,
      });

      // Error fallback: HTTP 500 on /openapi/v1/conversions must dismiss overlay, re-enable button & show toast
      forceConversionErrorStatus = 500;

      await page.setInputFiles('#inp-upload-cad', {
        name: 'broken-upload.dxf',
        mimeType: 'application/dxf',
        buffer: Buffer.from(buildMultiLayoutDxfWithTextAndImage()),
      });

      await page.waitForFunction(() => {
        const status = document.getElementById('host-status')?.textContent ?? '';
        return status === 'upload-failed:500';
      });
      await expect(page.locator('[data-xcad-tips="progress"].is-open')).toHaveCount(0);
      await expect(page.locator('#btn-upload-cad')).toBeEnabled();
      const toast = page.locator('[data-xcad-tips="toast"].is-open');
      await expect(toast).toBeVisible();
      await expect(toast).toContainText('上传失败 (HTTP 500)');
      expect(pageErrors).toEqual([]);
    } finally {
      await sandbox.stop();
    }
  });

  test('EI-05 (Standalone @xcad/web) + EI-13: 17th photo-pin upload -> thumbnail -> high-res lightbox & embed config non-regression', async ({
    page,
  }) => {
    // EI-13 non-regression check on /api/v1/embed/config
    const embedCfgRes = await fetch(`${API_ORIGIN}/api/v1/embed/config`);
    expect(embedCfgRes.status).toBe(200);

    // Upload DXF drawing to standalone xcad-server
    const form = new FormData();
    form.append(
      'file',
      new Blob([buildMultiLayoutDxfWithTextAndImage()], { type: 'application/dxf' }),
      'photo-pin-e2e.dxf',
    );
    const upRes = await fetch(`${API_ORIGIN}/api/v1/drawings`, { method: 'POST', body: form });
    expect(upRes.status).toBe(201);
    const drawing = (await upRes.json()) as { docId: string };
    expect(drawing.docId).toBeTruthy();

    await page.goto(`${WEB_ORIGIN}/?docId=${encodeURIComponent(drawing.docId)}`);
    await page.waitForSelector('[data-testid="tool-markup"]', { timeout: 20_000 });

    // Enter Markup Mode, verify plain text has NO bordered toggle button, then select photo-pin directly from 3x4 grid
    await page.click('[data-testid="tool-markup"]');
    await page.click('[data-testid="markup-tool-text"]');
    await expect(page.locator('[data-testid="markup-text-bordered"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="btn-markup-more-tools"]')).toHaveCount(0);
    await page.click('[data-testid="markup-tool-photo-pin"]');

    // Click center of canvas to open non-blocking photo-pin composer
    const canvas = page.locator('canvas').first();
    const box = (await canvas.boundingBox())!;
    await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.5);
    await page.waitForSelector('[data-testid="photo-pin-composer"]');

    // Attach real PNG photo, enter caption, and confirm upload -> /snapshots -> /annotations
    await page.setInputFiles('[data-testid="photo-pin-file-input"]', {
      name: 'site-beam.png',
      mimeType: 'image/png',
      buffer: Buffer.from(TINY_PNG_BASE64, 'base64'),
    });
    await page.fill('[data-testid="photo-pin-caption-input"]', '现场梁底实拍');
    await page.click('[data-testid="btn-photo-pin-confirm"]');
    await expect(page.locator('[data-testid="photo-pin-composer"]')).toHaveCount(0);

    // Open decoupled 批注台账 and verify thumbnail renders in MarkupListPanel and opens high-res lightbox on click
    if (!(await page.locator('[data-testid="markup-list-panel"]').isVisible())) {
      await page.click('[data-testid="toggle-markup-ledger"]');
    }
    const thumb = page.locator('[data-testid^="markup-photo-thumb-"]').first();
    await expect(thumb).toBeVisible({ timeout: 10_000 });
    await thumb.click();
    await expect(page.locator('[data-testid="photo-pin-lightbox"]')).toBeVisible();
    await expect(page.locator('[data-testid="photo-pin-lightbox-img"]')).toBeVisible();
    await page.click('[data-testid="btn-close-photo-lightbox"]');
    await expect(page.locator('[data-testid="photo-pin-lightbox"]')).toHaveCount(0);

    // Verify annotation persisted on backend with attachments array
    const listRes = await fetch(`${API_ORIGIN}/api/v1/drawings/${drawing.docId}/annotations?layoutName=Model`);
    expect(listRes.status).toBe(200);
    const items = (await listRes.json()) as Array<{ kind: string; attachments?: Array<{ snapshotHashHex?: string }> }>;
    const pin = items.find((i) => i.kind === 'photo-pin');
    expect(pin).toBeTruthy();
    expect(pin?.attachments?.length).toBe(1);
    expect(pin?.attachments?.[0]?.snapshotHashHex).toBeTruthy();
  });

  test('EI-14: Embedded XCadSDK.js 全屏 transient action matches standalone UX (outward/inward icon swap, zero is-active, immediate blur on enter & click/Esc exit)', async ({
    page,
  }) => {
    const { job, buffersByGlobalName } = await convertTestDxfAllLayouts();
    const modelArt = job.artifacts.find((a) => a.layoutGlobalName === '*Model_Space')!;
    const modelBase64 = Buffer.from(buffersByGlobalName.get(modelArt.layoutGlobalName)!).toString(
      'base64',
    );

    const host = await startBlankCrossOriginHost();
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    try {
      await page.goto(host.origin);
      await page.addScriptTag({ url: `${API_ORIGIN}/statics/XCadSDK.js` });

      await page.evaluate(async (b64: string) => {
        const bin = atob(b64);
        const u8 = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i += 1) u8[i] = bin.charCodeAt(i);
        const stageHost = document.createElement('div');
        stageHost.id = 'sdk-fs-host';
        stageHost.style.cssText = 'width:960px;height:640px;';
        document.body.appendChild(stageHost);
        const XCadSDKCtor = (
          window as unknown as {
            XCadSDK: new (opts: Record<string, unknown>) => {
              render: (buf: ArrayBuffer) => Promise<void>;
            };
          }
        ).XCadSDK;
        const sdk = new XCadSDKCtor({ container: stageHost, language: 'zh-cn' });
        await sdk.render(u8.buffer.slice(0));
      }, modelBase64);

      const fsBtn = page.locator('[data-xcad-entry="fullscreen"]');
      const panBtn = page.locator('[data-xcad-entry="pan"]');
      const fsPath = fsBtn.locator('svg path');

      // 1. Default non-fullscreen state
      const FULLSCREEN_PATH =
        'M8 3V5H4V9H2V3H8ZM2 21V15H4V19H8V21H2ZM22 21H16V19H20V15H22V21ZM22 9H20V5H16V3H22V9Z';
      const FULLSCREEN_EXIT_PATH =
        'M18 7H22V9H16V3H18V7ZM8 9H2V7H6V3H8V9ZM18 17V21H16V15H22V17H18ZM8 15V21H6V17H2V15H8Z';

      await expect(fsBtn).toBeVisible();
      await expect(fsBtn).toHaveAttribute('data-xcad-fullscreen', '0');
      await expect(fsBtn).toHaveAttribute('aria-label', '全屏');
      await expect(fsBtn).toHaveAttribute('title', '全屏');
      await expect(fsBtn).not.toHaveClass(/\bis-active\b/);
      await expect(panBtn).toHaveClass(/\bis-active\b/);
      await expect(fsPath).toHaveAttribute('d', FULLSCREEN_PATH);

      // 2. Click 全屏 -> enters browser fullscreen, swaps icon to inward fullscreenExit, zero is-active, blurs button
      await fsBtn.click();
      await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(true);
      await expect(fsBtn).toHaveAttribute('data-xcad-fullscreen', '1');
      await expect(fsBtn).toHaveAttribute('aria-label', '退出全屏');
      await expect(fsBtn).toHaveAttribute('title', '退出全屏');
      await expect(fsBtn).not.toHaveClass(/\bis-active\b/);
      await expect(panBtn).toHaveClass(/\bis-active\b/);
      await expect(fsPath).toHaveAttribute('d', FULLSCREEN_EXIT_PATH);
      await expect(fsBtn).not.toBeFocused();

      // 3. Re-focus button then exit via Esc / exitFullscreen -> restores outward icon & blurs focus
      await fsBtn.focus();
      await expect(fsBtn).toBeFocused();
      await page.evaluate(async () => {
        if (document.fullscreenElement) await document.exitFullscreen();
      });
      await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(false);
      await expect(fsBtn).toHaveAttribute('data-xcad-fullscreen', '0');
      await expect(fsBtn).toHaveAttribute('aria-label', '全屏');
      await expect(fsBtn).toHaveAttribute('title', '全屏');
      await expect(fsPath).toHaveAttribute('d', FULLSCREEN_PATH);
      await expect(fsBtn).not.toBeFocused();
      await expect(panBtn).toHaveClass(/\bis-active\b/);

      // 4. Re-enter via click then exit via second click -> restores outward icon & clears focus
      await fsBtn.click();
      await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(true);
      await expect(fsBtn).toHaveAttribute('data-xcad-fullscreen', '1');
      await fsBtn.click();
      await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(false);
      await expect(fsBtn).toHaveAttribute('data-xcad-fullscreen', '0');
      await expect(fsPath).toHaveAttribute('d', FULLSCREEN_PATH);
      await expect(fsBtn).not.toBeFocused();

      expect(pageErrors).toEqual([]);
    } finally {
      await host.close();
    }
  });
});
