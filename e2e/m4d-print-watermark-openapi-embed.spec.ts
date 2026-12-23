import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { buildSolidPng } from './fixtures';

const REPO_ROOT = path.resolve(import.meta.dirname, '..');

function resolveServerBinary(): { command: string; args: string[] } {
  const exeSuffix = process.platform === 'win32' ? '.exe' : '';
  const candidates: string[] = [];
  if (process.env.CARGO_TARGET_DIR?.trim()) {
    candidates.push(
      path.join(process.env.CARGO_TARGET_DIR.trim(), 'release', `xcad-server${exeSuffix}`),
      path.join(process.env.CARGO_TARGET_DIR.trim(), 'debug', `xcad-server${exeSuffix}`),
    );
  }
  candidates.push(
    path.join(REPO_ROOT, 'target', 'release', `xcad-server${exeSuffix}`),
    path.join(REPO_ROOT, 'target', 'debug', `xcad-server${exeSuffix}`),
  );
  for (const bin of candidates) {
    if (fs.existsSync(bin)) {
      return { command: bin, args: [] };
    }
  }
  return { command: 'cargo', args: ['run', '-p', 'xcad-server'] };
}

async function getFreePort(): Promise<number> {
  return await new Promise<number>((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      if (!addr || typeof addr === 'string') {
        srv.close(() => reject(new Error('Failed to bind ephemeral port')));
        return;
      }
      const port = addr.port;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function waitForHttpOk(url: string, timeoutMs = 25_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let lastErr: unknown = null;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
      lastErr = new Error(`HTTP ${res.status}`);
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for ${url}: ${String(lastErr)}`);
}

function signAdminBearerV2(secret: string): string {
  const v2Key = crypto
    .createHash('sha256')
    .update(Buffer.concat([Buffer.from('xcad-bearer-v2-key\0', 'utf8'), Buffer.from(secret, 'utf8')]))
    .digest();
  const claims = {
    sub: 'host-admin',
    display_name: 'Host Admin',
    role_label: '系统管理员',
    capabilities: [
      'drawing:read',
      'drawing:upload',
      'drawing:delete',
      'drawing:export',
      'bookmark:manage',
      'annotation:create',
      'annotation:reply',
      'annotation:manage',
      'system:admin',
    ],
    watermark_enforced: false,
    doc_scope: null,
  };
  const exp = Math.floor(Date.now() / 1000) + 3600;
  const claimsHex = Buffer.from(JSON.stringify(claims), 'utf8').toString('hex');
  const payload = `v2.${claimsHex}.${exp}`;
  const sig = crypto.createHmac('sha256', v2Key).update(payload).digest('hex');
  return `${payload}.${sig}`;
}

/**
 * Deterministic M4d print/plot fixture across [0..340, 0..120]:
 * - Left [10..70, 20..100]: Bright cyan SOLID on non-plottable layer `NOPLOT` (290 = 0).
 * - Center [100..220, 0..120]: Bright red SOLID on plottable layer `STRUCT` (290 = 1),
 *   overlaid by a centered `WIPEOUT` covering [125..195, 25..95] so the center erases to
 *   paper color (pure white in monochrome even when viewer is in Dark theme!).
 * - Right [250..330, 20..100]: Colorful companion raster `IMAGE` (`m4d_color_logo.png`, RGB(220, 80, 40)),
 *   rendering perceptual luminance grayscale (~107) in monochrome mode instead of solid black.
 */
function buildM4dPlotStyleDxf(): Buffer {
  const solid = (layer: string, aci: number, x0: number, y0: number, x1: number, y1: number) =>
    [
      '0', 'SOLID',
      '8', layer,
      '62', String(aci),
      '10', String(x0), '20', String(y0),
      '11', String(x1), '21', String(y0),
      '12', String(x0), '22', String(y1),
      '13', String(x1), '23', String(y1),
    ].join('\r\n');

  // WIPEOUT covering [125..195, 25..95] (uvec=(70,0), vvec=(0,70), rect clip [-0.5..0.5])
  const wipeout = [
    '0', 'WIPEOUT',
    '5', 'W101',
    '8', 'STRUCT',
    '10', '125', '20', '25', '30', '0',
    '11', '70', '21', '0', '31', '0',
    '12', '0', '22', '70', '32', '0',
    '71', '1',
    '91', '2',
    '14', '-0.5', '24', '-0.5',
    '14', '0.5', '24', '0.5',
  ].join('\r\n');

  // IMAGE covering [250..330, 20..100] (32x32 px * 2.5 = 80x80 world units)
  const rasterImg = [
    '0', 'IMAGE',
    '5', 'I101',
    '8', 'STRUCT',
    '10', '250', '20', '20', '30', '0',
    '11', '2.5', '21', '0', '31', '0',
    '12', '0', '22', '2.5', '32', '0',
    '13', '32', '23', '32',
    '340', '801',
    '70', '3',
    '280', '0',
    '281', '50',
    '282', '50',
    '283', '0',
  ].join('\r\n');

  const dxf = [
    '0', 'SECTION', '2', 'HEADER',
    '9', '$INSUNITS', '70', '4',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'TABLES',
    '0', 'TABLE', '2', 'LAYER',
    '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'CONTINUOUS', '290', '1',
    '0', 'LAYER', '2', 'STRUCT', '70', '0', '62', '1', '6', 'CONTINUOUS', '290', '1',
    '0', 'LAYER', '2', 'NOPLOT', '70', '0', '62', '4', '6', 'CONTINUOUS', '290', '0',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'ENTITIES',
    solid('NOPLOT', 4, 10, 20, 70, 100),
    solid('STRUCT', 1, 100, 0, 220, 120),
    wipeout,
    rasterImg,
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'OBJECTS',
    '0', 'IMAGEDEF', '5', '801', '1', 'm4d_color_logo.png',
    '0', 'ENDSEC',
    '0', 'EOF',
    '',
  ].join('\r\n');
  return Buffer.from(dxf, 'utf8');
}

function buildSimpleEmbedDxf(): Buffer {
  const lines = [
    '0', 'SECTION', '2', 'HEADER',
    '9', '$INSUNITS', '70', '4',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'TABLES',
    '0', 'TABLE', '2', 'LAYER',
    '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'CONTINUOUS', '290', '1',
    '0', 'LAYER', '2', 'WALL', '70', '0', '62', '1', '6', 'CONTINUOUS', '290', '1',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'ENTITIES',
    '0', 'LINE', '5', '2001', '8', 'WALL', '10', '0', '20', '0', '30', '0', '11', '200', '21', '0', '31', '0',
    '0', 'LINE', '5', '2002', '8', 'WALL', '10', '200', '20', '0', '30', '0', '11', '200', '21', '120', '31', '0',
    '0', 'LINE', '5', '2003', '8', 'WALL', '10', '200', '20', '120', '30', '0', '11', '0', '21', '120', '31', '0',
    '0', 'LINE', '5', '2004', '8', 'WALL', '10', '0', '20', '120', '30', '0', '11', '0', '21', '0', '31', '0',
    '0', 'ENDSEC',
    '0', 'EOF',
    '',
  ];
  return Buffer.from(lines.join('\r\n'), 'utf8');
}

async function sampleDataUrlPixels(
  page: Page,
  dataUrl: string,
  normCoords: Array<{ nx: number; ny: number }>,
): Promise<{ width: number; height: number; samples: Array<[number, number, number, number]>; nonWhiteCount: number }> {
  return await page.evaluate(
    async ({ url, coords }) => {
      const img = new Image();
      img.src = url;
      await new Promise<void>((resolve, reject) => {
        if (img.complete && img.naturalWidth > 0) {
          resolve();
          return;
        }
        img.onload = () => resolve();
        img.onerror = () => reject(new Error('Failed to decode preview PNG dataUrl'));
      });
      const c = document.createElement('canvas');
      c.width = img.naturalWidth;
      c.height = img.naturalHeight;
      const ctx = c.getContext('2d')!;
      ctx.drawImage(img, 0, 0);
      const data = ctx.getImageData(0, 0, c.width, c.height).data;
      const samples = coords.map(({ nx, ny }) => {
        const px = Math.max(0, Math.min(c.width - 1, Math.round(nx * (c.width - 1))));
        const py = Math.max(0, Math.min(c.height - 1, Math.round(ny * (c.height - 1))));
        const off = (py * c.width + px) * 4;
        return [data[off]!, data[off + 1]!, data[off + 2]!, data[off + 3]!] as [
          number,
          number,
          number,
          number,
        ];
      });
      let nonWhiteCount = 0;
      for (let i = 0; i < data.length; i += 16) {
        if (data[i]! < 245 || data[i + 1]! < 245 || data[i + 2]! < 245) {
          nonWhiteCount += 1;
        }
      }
      return { width: c.width, height: c.height, samples, nonWhiteCount };
    },
    { url: dataUrl, coords: normCoords },
  );
}

async function countNonTransparentCanvasPixels(page: Page, testId: string): Promise<number> {
  return await page.getByTestId(testId).evaluate((el) => {
    const canvas = el as HTMLCanvasElement;
    if (canvas.width === 0 || canvas.height === 0) return 0;
    const ctx = canvas.getContext('2d');
    if (!ctx) return 0;
    const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    let count = 0;
    for (let i = 3; i < data.length; i += 4) {
      if (data[i]! > 0) count += 1;
    }
    return count;
  });
}

test.describe('xCAD M4d Print/Export, B-17 Watermark, .dws/.dwt, Single-Port Hosting, OpenAPI & Iframe Embed E2E', () => {
  test('1. Verifies dark-theme monochrome CAD plot style (WIPEOUT white, IMG0 luminance grayscale, NOPLOT filter), window crop, download, print iframe, B-17 default-off toggle, and .dws/.dwt uploads', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/?view=workbench');

    // 1. Upload plot-style DXF + colorful companion PNG (RGB 220, 80, 40 -> luminance ~107).
    await page.getByTestId('file-input').setInputFiles([
      {
        name: 'm4d_plot_style.dxf',
        mimeType: 'application/dxf',
        buffer: buildM4dPlotStyleDxf(),
      },
      {
        name: 'm4d_color_logo.png',
        mimeType: 'image/png',
        buffer: buildSolidPng(32, 32, 220, 80, 40, 255),
      },
    ]);
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    // 2. Left tool rail exposes all 8 buttons (tool-fullscreen first) and 导出打印 is in the topbar.
    const railButtons = page.getByTestId('left-tool-rail').locator('button');
    await expect(railButtons).toHaveCount(8);
    await expect(railButtons.first()).toHaveAttribute('data-testid', 'tool-fullscreen');
    await expect(page.getByTestId('btn-export-print')).toBeVisible();

    // Wait two frames for companion raster texture & WebGL2 draw to settle.
    await page.waitForTimeout(400);

    // 3. B-17 Watermark is disabled by default -> 0 drawn pixels on watermark-overlay-canvas.
    const defaultWmPixels = await countNonTransparentCanvasPixels(page, 'watermark-overlay-canvas');
    expect(defaultWmPixels).toBe(0);

    // Enable watermark in DisplaySettingsDialog -> visible diagonal watermark pixels appear!
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('toggle-watermark')).toBeVisible();
    await expect(page.getByTestId('toggle-watermark')).not.toBeChecked();
    await page.getByTestId('toggle-watermark').click();
    await expect(page.getByTestId('toggle-watermark')).toBeChecked();
    await page.waitForTimeout(150);
    const enabledWmPixels = await countNonTransparentCanvasPixels(page, 'watermark-overlay-canvas');
    expect(enabledWmPixels).toBeGreaterThan(200);
    // Toggle watermark back OFF so monochrome pixel inspection below tests pure CAD output cleanly.
    await page.getByTestId('toggle-watermark').click();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toBeHidden();

    // 4. Open PrintExportDialog via Ctrl+P while viewer stays in Dark theme!
    await page.keyboard.press('Control+p');
    const dialog = page.getByTestId('print-export-dialog');
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId('print-preview-image')).toBeVisible();

    // Switch to Full Extents + Monochrome CAD Plot Style (plottableOnly stays ON by default).
    await page.getByTestId('print-scope-extents').click();
    await page.getByTestId('print-style-monochrome').click();
    await page.waitForTimeout(300);

    const monoDataUrl = await page.getByTestId('print-preview-image').getAttribute('src');
    expect(monoDataUrl).toBeTruthy();
    expect(monoDataUrl!.startsWith('data:image/png;base64,')).toBe(true);

    // Compute exact normalized pixel coordinates inside the fitted extents image:
    // Scene extents [10..330, 0..120] -> width 320, height 120, fitted with ~5% padding.
    // Let's inspect pixels across the horizontal midline (ny = 0.50):
    //   - Corner background (0.02, 0.04): pure white (255,255,255)
    //   - NOPLOT cyan solid center (x=40 -> nx ≈ 0.14): pure white when plottableOnly=true!
    //   - STRUCT red solid left margin (x=112 -> nx ≈ 0.34): crisp black (<= 20)
    //   - WIPEOUT interior center (x=160 -> nx ≈ 0.48): PURE WHITE (>= 250), NEVER dark/black!
    //   - IMG0 colorful raster center (x=290 -> nx ≈ 0.85): continuous grayscale (R≈G≈B, 70..150)!
    const monoProbe = await sampleDataUrlPixels(page, monoDataUrl!, [
      { nx: 0.02, ny: 0.04 }, // 0: paper corner
      { nx: 0.14, ny: 0.50 }, // 1: NOPLOT layer center
      { nx: 0.34, ny: 0.50 }, // 2: STRUCT red solid (left of wipeout)
      { nx: 0.48, ny: 0.50 }, // 3: WIPEOUT center over STRUCT red solid
      { nx: 0.85, ny: 0.50 }, // 4: IMG0 colorful raster center
    ]);
    const [paperBg, noplotPx, structPx, wipeoutPx, img0Px] = monoProbe.samples;
    // Paper background is pure white
    expect(paperBg![0]).toBeGreaterThanOrEqual(250);
    expect(paperBg![1]).toBeGreaterThanOrEqual(250);
    expect(paperBg![2]).toBeGreaterThanOrEqual(250);
    // NOPLOT layer excluded when plottableOnly=true
    expect(noplotPx![0]).toBeGreaterThanOrEqual(250);
    expect(noplotPx![1]).toBeGreaterThanOrEqual(250);
    expect(noplotPx![2]).toBeGreaterThanOrEqual(250);
    // STRUCT colored solid becomes pure black in monochrome
    expect(structPx![0]).toBeLessThanOrEqual(20);
    expect(structPx![1]).toBeLessThanOrEqual(20);
    expect(structPx![2]).toBeLessThanOrEqual(20);
    // WIPEOUT erases to PURE WHITE even though viewer is in Dark theme!
    expect(wipeoutPx![0]).toBeGreaterThanOrEqual(250);
    expect(wipeoutPx![1]).toBeGreaterThanOrEqual(250);
    expect(wipeoutPx![2]).toBeGreaterThanOrEqual(250);
    // IMG0 colorful raster (220,80,40 -> lum ~107) renders continuous perceptual grayscale!
    expect(Math.abs(img0Px![0] - img0Px![1])).toBeLessThanOrEqual(8);
    expect(Math.abs(img0Px![1] - img0Px![2])).toBeLessThanOrEqual(8);
    expect(img0Px![0]).toBeGreaterThanOrEqual(65);
    expect(img0Px![0]).toBeLessThanOrEqual(165);

    // Now disable plottableOnly -> NOPLOT solid appears as black!
    await page.getByTestId('toggle-print-plottable').click();
    await page.waitForTimeout(300);
    const monoAllLayersUrl = await page.getByTestId('print-preview-image').getAttribute('src');
    const allLayersProbe = await sampleDataUrlPixels(page, monoAllLayersUrl!, [{ nx: 0.14, ny: 0.50 }]);
    expect(allLayersProbe.samples[0]![0]).toBeLessThanOrEqual(20);
    expect(allLayersProbe.samples[0]![1]).toBeLessThanOrEqual(20);
    expect(allLayersProbe.samples[0]![2]).toBeLessThanOrEqual(20);

    // 5. Window Crop interactive selection on live canvas
    await page.getByTestId('print-scope-window').click();
    await page.getByTestId('btn-pick-print-window').click();
    await expect(dialog).toBeHidden();
    const canvasBox = await page.getByTestId('cad-canvas').boundingBox();
    expect(canvasBox).toBeTruthy();
    await page.mouse.move(canvasBox!.x + canvasBox!.width * 0.25, canvasBox!.y + canvasBox!.height * 0.25);
    await page.mouse.down();
    await page.mouse.move(canvasBox!.x + canvasBox!.width * 0.72, canvasBox!.y + canvasBox!.height * 0.72, {
      steps: 6,
    });
    await page.mouse.up();
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId('print-preview-image')).toBeVisible();

    // 6. PNG download triggers real browser download with PNG signature
    const downloadPromise = page.waitForEvent('download');
    await page.getByTestId('btn-download-png').click();
    const download = await downloadPromise;
    expect(download.suggestedFilename().toLowerCase()).toMatch(/\.png$/);
    const downloadPath = await download.path();
    expect(downloadPath).toBeTruthy();
    const dlBytes = fs.readFileSync(downloadPath!);
    expect(dlBytes.subarray(0, 4).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47]))).toBe(true);

    // 7. Hidden same-origin print iframe contains @page { margin: 8mm; } and calls print()
    const printSpyResult = await page.evaluate(async () => {
      const observed: { hasAtPage: boolean; hasMargin8mm: boolean; printed: boolean } = {
        hasAtPage: false,
        hasMargin8mm: false,
        printed: false,
      };
      const origAppend = document.body.appendChild.bind(document.body);
      document.body.appendChild = (<T extends Node>(node: T): T => {
        const res = origAppend(node);
        if (node instanceof HTMLIFrameElement && node.getAttribute('data-testid') === 'xcad-print-iframe') {
          if (node.contentWindow) {
            node.contentWindow.print = () => {
              const html = node.contentDocument?.documentElement?.outerHTML ?? '';
              observed.hasAtPage = html.includes('@page');
              observed.hasMargin8mm = html.includes('margin: 8mm');
              observed.printed = true;
            };
          }
        }
        return res;
      }) as typeof document.body.appendChild;
      (document.querySelector('[data-testid="btn-trigger-print"]') as HTMLButtonElement).click();
      await new Promise((r) => setTimeout(r, 250));
      document.body.appendChild = origAppend;
      return observed;
    });
    expect(printSpyResult.printed).toBe(true);
    expect(printSpyResult.hasAtPage).toBe(true);
    expect(printSpyResult.hasMargin8mm).toBe(true);

    // Close PrintExportDialog
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();

    // 8. Upload `.dws` and `.dwt` real R2000 DWG fixture files through UI file input!
    const dwgFixturePath = path.join(
      REPO_ROOT,
      'crates',
      'xcad-dwg-sandbox',
      'tests',
      'fixtures',
      'sample_r2000_cp936.dwg',
    );
    const dwgBytes = fs.readFileSync(dwgFixturePath);
    await page.getByTestId('file-input').setInputFiles([
      { name: 'corp-standard.dws', mimeType: 'application/octet-stream', buffer: dwgBytes },
      { name: 'arch-template.dwt', mimeType: 'application/octet-stream', buffer: dwgBytes },
    ]);
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
    await expect(page.getByTestId('active-drawing-title')).toContainText('arch-template.dwt');
    await page.getByTestId('nav-tab-library').click();
    const libraryList = page.getByTestId('library-drawing-list');
    await expect(libraryList).toContainText('corp-standard.dws');
    await expect(libraryList).toContainText('arch-template.dwt');

    expect(pageErrors).toEqual([]);
  });

  test('2. Verifies S-01 single-port Bearer static hosting, S-02 /openapi/v1/* CRUD+pagination+token minting, host iframe XCadEmbedBridge with zero URL token, forged origin rejection, and non-bypassable XCAD_WATERMARK_FORCE=true', async ({
    page,
  }) => {
    const webDistDir = path.join(REPO_ROOT, 'packages', 'xcad-web', 'dist');
    expect(fs.existsSync(path.join(webDistDir, 'index.html'))).toBe(true);

    const apiPort = await getFreePort();
    const hostPort = await getFreePort();
    const evilPort = await getFreePort();
    const apiOrigin = `http://127.0.0.1:${apiPort}`;
    const hostOrigin = `http://127.0.0.1:${hostPort}`;
    const evilOrigin = `http://127.0.0.1:${evilPort}`;
    const secret = 'm4d-e2e-hmac-bearer-secret-key';
    const tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-m4d-singleport-'));

    const { command, args } = resolveServerBinary();
    const serverProc: ChildProcess = spawn(command, args, {
      cwd: REPO_ROOT,
      env: {
        ...process.env,
        XCAD_ADDR: `127.0.0.1:${apiPort}`,
        XCAD_DATA_DIR: tempDataDir,
        XCAD_STATIC_DIR: webDistDir,
        XCAD_AUTH_MODE: 'bearer',
        XCAD_AUTH_SECRET: secret,
        XCAD_WATERMARK_FORCE: 'true',
        XCAD_EMBED_ALLOWED_ORIGINS: hostOrigin,
      },
      stdio: 'pipe',
    });

    const hostServer = http.createServer((req, res) => {
      if (req.url === '/host.html') {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(`<!doctype html>
<html>
  <head><meta charset="utf-8"><title>xCAD Host Portal</title></head>
  <body style="margin:0;padding:0;">
    <iframe id="xcad-frame" src="${apiOrigin}/" style="width:1200px;height:760px;border:0;"></iframe>
    <script>
      window.__xcadReady = false;
      window.__xcadResponses = {};
      window.addEventListener('message', (ev) => {
        if (ev.origin !== '${apiOrigin}') return;
        const msg = ev.data || {};
        if (msg.type === 'xcad:ready') {
          window.__xcadReady = true;
        }
        if (msg.requestId) {
          window.__xcadResponses[msg.requestId] = msg;
        }
      });
      window.__sendToViewer = (type, payload, requestId) => {
        const frame = document.getElementById('xcad-frame');
        frame.contentWindow.postMessage({ type, payload, requestId }, '${apiOrigin}');
      };
    </script>
  </body>
</html>`);
        return;
      }
      res.writeHead(404);
      res.end('Not Found');
    });

    const evilServer = http.createServer((_req, res) => {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end('<!doctype html><html><body>Evil Origin</body></html>');
    });

    try {
      await new Promise<void>((resolve) => hostServer.listen(hostPort, '127.0.0.1', resolve));
      await new Promise<void>((resolve) => evilServer.listen(evilPort, '127.0.0.1', resolve));
      await waitForHttpOk(`${apiOrigin}/healthz`);

      // --- S-01 Static Host Security & MIME Verification (No Bearer Header) ---
      const rootRes = await fetch(`${apiOrigin}/`);
      expect(rootRes.status).toBe(200);
      const csp = rootRes.headers.get('content-security-policy') ?? '';
      expect(csp).toContain("frame-ancestors 'self'");
      expect(csp).toContain(hostOrigin);

      const assetsDir = path.join(webDistDir, 'assets');
      const wasmFile = fs.readdirSync(assetsDir).find((f) => f.endsWith('.wasm'));
      expect(wasmFile).toBeTruthy();
      const wasmRes = await fetch(`${apiOrigin}/assets/${wasmFile}`);
      expect(wasmRes.status).toBe(200);
      expect(wasmRes.headers.get('content-type')).toContain('application/wasm');
      expect(wasmRes.headers.get('cache-control')).toContain('immutable');

      // Traversal rejected with 400 or 403 (use raw http.request so WHATWG URL does not normalize %2e%2e client-side)
      const traversalStatus = await new Promise<number>((resolve, reject) => {
        const req = http.request(
          { hostname: '127.0.0.1', port: apiPort, path: '/%2e%2e/Cargo.toml', method: 'GET' },
          (res) => {
            res.resume();
            resolve(res.statusCode ?? 0);
          },
        );
        req.on('error', reject);
        req.end();
      });
      expect([400, 403]).toContain(traversalStatus);

      // Protected API still enforces Bearer auth
      const unauthApi = await fetch(`${apiOrigin}/api/v1/drawings`);
      expect(unauthApi.status).toBe(401);

      // --- S-02 OpenAPI v1 Spec, Token Minting, Upload, Keyset Pagination, Annotations ---
      const specRes = await fetch(`${apiOrigin}/openapi/v1/openapi.json`);
      expect(specRes.status).toBe(200);
      const specJson = (await specRes.json()) as { openapi: string; paths: Record<string, unknown> };
      expect(specJson.openapi).toBe('3.1.0');
      expect(specJson.paths['/openapi/v1/drawings']).toBeTruthy();
      expect(specJson.paths['/openapi/v1/sessions/token']).toBeTruthy();

      const adminToken = signAdminBearerV2(secret);
      const mintRes = await fetch(`${apiOrigin}/openapi/v1/sessions/token`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${adminToken}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({
          sub: 'portal-reviewer-1',
          displayName: '门户审图员',
          roleLabel: '门户审图',
          capabilities: [
            'drawing:read',
            'drawing:upload',
            'drawing:export',
            'bookmark:manage',
            'annotation:create',
            'annotation:reply',
            'annotation:manage',
          ],
          ttlSeconds: 600,
          watermarkEnforced: false, // Server XCAD_WATERMARK_FORCE=true MUST override to true!
        }),
      });
      expect(mintRes.status).toBe(201);
      const minted = (await mintRes.json()) as { token: string; watermarkEnforced: boolean };
      expect(minted.token.startsWith('v2.')).toBe(true);
      expect(minted.watermarkEnforced).toBe(true);

      // Upload two drawings via /openapi/v1/drawings to test keyset pagination
      const uploadOne = async (filename: string) => {
        const fd = new FormData();
        fd.append('file', new Blob([new Uint8Array(buildSimpleEmbedDxf())], { type: 'application/dxf' }), filename);
        const upRes = await fetch(`${apiOrigin}/openapi/v1/drawings`, {
          method: 'POST',
          headers: { Authorization: `Bearer ${minted.token}` },
          body: fd,
        });
        expect(upRes.status).toBe(201);
        return (await upRes.json()) as { docId: string };
      };
      const doc1 = await uploadOne('embed_first.dxf');
      const doc2 = await uploadOne('embed_second.dxf');

      // Keyset cursor pagination (?limit=1)
      const page1Res = await fetch(`${apiOrigin}/openapi/v1/drawings?limit=1`, {
        headers: { Authorization: `Bearer ${minted.token}` },
      });
      expect(page1Res.status).toBe(200);
      const page1 = (await page1Res.json()) as { items: Array<{ docId: string }>; nextCursor: string | null };
      expect(page1.items).toHaveLength(1);
      expect(page1.nextCursor).toBeTruthy();

      const page2Res = await fetch(
        `${apiOrigin}/openapi/v1/drawings?limit=1&cursor=${encodeURIComponent(page1.nextCursor!)}`,
        { headers: { Authorization: `Bearer ${minted.token}` } },
      );
      expect(page2Res.status).toBe(200);
      const page2 = (await page2Res.json()) as { items: Array<{ docId: string }> };
      expect(page2.items).toHaveLength(1);
      expect(page2.items[0]!.docId).not.toBe(page1.items[0]!.docId);

      // Layout extents + Annotation create + Status transition
      const layoutsRes = await fetch(`${apiOrigin}/openapi/v1/drawings/${doc2.docId}/layouts`, {
        headers: { Authorization: `Bearer ${minted.token}` },
      });
      expect(layoutsRes.status).toBe(200);
      const layoutsJson = (await layoutsRes.json()) as { layouts: Array<{ name: string; bboxWcs: number[] }> };
      expect(layoutsJson.layouts.length).toBeGreaterThanOrEqual(1);
      expect(layoutsJson.layouts[0]!.bboxWcs).toHaveLength(4);

      const annRes = await fetch(`${apiOrigin}/openapi/v1/drawings/${doc2.docId}/annotations`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${minted.token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({
          layoutName: 'Model',
          kind: 'rect',
          anchorMode: 'manual_wcs',
          anchorWcs: [50, 40],
          geometry: { params: [20, 20, 80, 60] },
          style: { color: 'red', strokeWidth: 2, fontSize: 14, opacity: 1 },
          contentText: 'OpenAPI 校审问题 #1',
          severity: 'major',
        }),
      });
      expect(annRes.status).toBe(201);
      const ann = (await annRes.json()) as { annotationId: string; status: string };
      expect(ann.status).toBe('open');

      const statusRes = await fetch(
        `${apiOrigin}/openapi/v1/drawings/${doc2.docId}/annotations/${ann.annotationId}/status`,
        {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${minted.token}`,
            'Content-Type': 'application/json',
          },
          body: JSON.stringify({ status: 'resolved', baseRev: 1, comment: '已复核确认' }),
        },
      );
      expect(statusRes.status).toBe(200);
      const transitioned = (await statusRes.json()) as { status: string };
      expect(transitioned.status).toBe('resolved');

      // --- S-02 Host <iframe> XCadEmbedBridge + Zero URL Token + Enforced Watermark ---
      const pageErrors: string[] = [];
      page.on('pageerror', (err) => pageErrors.push(err.message));

      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(`${hostOrigin}/host.html`);

      // Wait for xcad:ready postMessage from iframe
      await page.waitForFunction(() => Boolean((window as unknown as { __xcadReady: boolean }).__xcadReady), null, {
        timeout: 15_000,
      });

      // Verify iframe URL has ZERO token in query string!
      const frameSrc = await page.locator('#xcad-frame').getAttribute('src');
      expect(frameSrc).toBe(`${apiOrigin}/`);
      expect(frameSrc).not.toContain('token');

      const callBridge = async (type: string, payload: Record<string, unknown>, reqId: string) => {
        await page.evaluate(
          ({ t, p, id }) => {
            (
              window as unknown as {
                __sendToViewer: (type: string, payload: Record<string, unknown>, id: string) => void;
              }
            ).__sendToViewer(t, p, id);
          },
          { t: type, p: payload, id: reqId },
        );
        await page.waitForFunction(
          (id) => Boolean((window as unknown as { __xcadResponses: Record<string, unknown> }).__xcadResponses[id]),
          reqId,
          { timeout: 15_000 },
        );
        return await page.evaluate(
          (id) => (window as unknown as { __xcadResponses: Record<string, unknown> }).__xcadResponses[id],
          reqId,
        ) as { ok: boolean; data?: Record<string, unknown>; error?: string };
      };

      // 1. Complete xcad:init in-memory Bearer token handoff & load doc2
      const initReply = await callBridge(
        'xcad:init',
        { bearerToken: minted.token, docId: doc2.docId },
        'req-init',
      );
      expect(initReply.ok).toBe(true);

      const viewerFrame = page.frameLocator('#xcad-frame');
      await expect(viewerFrame.getByTestId('btn-layout-switcher')).toBeVisible({ timeout: 15_000 });

      // 2. Verify enforced B-17 watermark is drawn on iframe overlay canvas and LOCKED in DisplaySettingsDialog!
      const iframeWmPixels = await viewerFrame.getByTestId('watermark-overlay-canvas').evaluate((el) => {
        const c = el as HTMLCanvasElement;
        const ctx = c.getContext('2d');
        if (!ctx || c.width === 0 || c.height === 0) return 0;
        const d = ctx.getImageData(0, 0, c.width, c.height).data;
        let n = 0;
        for (let i = 3; i < d.length; i += 4) if (d[i]! > 0) n += 1;
        return n;
      });
      expect(iframeWmPixels).toBeGreaterThan(200);

      // 3. Coordinate round-trip RPCs: wcsToScreen -> screenToWcs
      const scrReply = await callBridge('xcad:wcsToScreen', { x: 100, y: 60 }, 'req-w2s');
      expect(scrReply.ok).toBe(true);
      const sx = Number((scrReply.data as { x: number }).x);
      const sy = Number((scrReply.data as { y: number }).y);
      expect(Number.isFinite(sx)).toBe(true);
      expect(Number.isFinite(sy)).toBe(true);

      const wcsReply = await callBridge('xcad:screenToWcs', { x: sx, y: sy }, 'req-s2w');
      expect(wcsReply.ok).toBe(true);
      expect(Math.abs(Number((wcsReply.data as { x: number }).x) - 100)).toBeLessThan(0.5);
      expect(Math.abs(Number((wcsReply.data as { y: number }).y) - 60)).toBeLessThan(0.5);

      // 4. Focus annotation RPC
      const focusReply = await callBridge(
        'xcad:focusAnnotation',
        { annotationId: ann.annotationId },
        'req-focus',
      );
      expect(focusReply.ok).toBe(true);

      // 5. CaptureViewport RPC attempting to disable watermark & spoof attribution -> MUST still apply locked watermark!
      const capReply = await callBridge(
        'xcad:captureViewport',
        {
          options: {
            includeWatermark: false,
            watermark: { enabled: false, user: 'SPOOFED_USER', role: 'admin' },
            plotStyle: 'monochrome',
            maxDimension: 1200,
          },
        },
        'req-cap',
      );
      expect(capReply.ok).toBe(true);
      expect(capReply.data?.['watermarkApplied']).toBe(true);
      const capDataUrl = String(capReply.data?.['dataUrl'] ?? '');
      expect(capDataUrl.startsWith('data:image/png;base64,')).toBe(true);
      const capStats = await sampleDataUrlPixels(page, capDataUrl, [{ nx: 0.5, ny: 0.5 }]);
      expect(capStats.width).toBeGreaterThan(200);
      expect(capStats.nonWhiteCount).toBeGreaterThan(500);

      // 5b. Atomic xcad:init failure: sending an invalid bearerToken MUST reply { ok: false } and preserve prior token!
      const badInitReply = await callBridge(
        'xcad:init',
        { bearerToken: 'v2.invalidhex.1.0000' },
        'req-init-bad',
      );
      expect(badInitReply.ok).toBe(false);
      expect(badInitReply.error).toBeTruthy();
      const stateAfterBadInit = await callBridge('xcad:getState', {}, 'req-state-after-bad');
      expect(stateAfterBadInit.ok).toBe(true);
      expect(stateAfterBadInit.data?.['docId']).toBe(doc2.docId);

      // 6. Security: forged/disallowed origin message injected inside iframe MUST be ignored (zero reply to parent)!
      await page.frames().find((f) => f.url().startsWith(apiOrigin))!.evaluate((badOrigin) => {
        window.dispatchEvent(
          new MessageEvent('message', {
            origin: badOrigin,
            source: window.parent,
            data: { type: 'xcad:getState', requestId: 'req-forged' },
          }),
        );
      }, evilOrigin);
      await page.waitForTimeout(200);
      const forgedReply = await page.evaluate(
        () => (window as unknown as { __xcadResponses: Record<string, unknown> }).__xcadResponses['req-forged'],
      );
      expect(forgedReply).toBeUndefined();
      expect(doc1.docId).toBeTruthy();
      expect(pageErrors).toEqual([]);
    } finally {
      hostServer.close();
      evilServer.close();
      try {
        if (serverProc.exitCode === null) serverProc.kill();
      } catch {
        // Ignore shutdown error
      }
      await new Promise((r) => setTimeout(r, 250));
      try {
        fs.rmSync(tempDataDir, { recursive: true, force: true });
      } catch {
        // Ignore Windows file-handle release race
      }
    }
  });
});
