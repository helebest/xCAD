import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import { createMockHostSandbox } from './mock-host-sandbox/server.mjs';

const REPO_ROOT = path.resolve(import.meta.dirname, '..');
const SAMPLE_DWG_PATH = path.join(
  REPO_ROOT,
  'crates/xcad-dwg-sandbox/tests/fixtures/sample_r2000_cp936.dwg',
);

function resolveServerBinary(): { command: string; args: string[] } {
  const exeSuffix = process.platform === 'win32' ? '.exe' : '';
  const candidates: string[] = [];
  if (process.env.CARGO_TARGET_DIR?.trim()) {
    candidates.push(
      path.join(process.env.CARGO_TARGET_DIR.trim(), 'debug', `xcad-server${exeSuffix}`),
      path.join(process.env.CARGO_TARGET_DIR.trim(), 'release', `xcad-server${exeSuffix}`),
    );
  }
  candidates.push(
    path.join(REPO_ROOT, 'target', 'debug', `xcad-server${exeSuffix}`),
    path.join(REPO_ROOT, 'target', 'release', `xcad-server${exeSuffix}`),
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

function buildTwoLayoutDxf(): string {
  return [
    '0', 'SECTION', '2', 'HEADER', '9', '$INSUNITS', '70', '4', '0', 'ENDSEC',
    '0', 'SECTION', '2', 'BLOCKS',
    '0', 'BLOCK', '8', '0', '2', '*Model_Space', '70', '0', '10', '0.0', '20', '0.0', '30', '0.0', '3', '*Model_Space', '1', '', '0', 'ENDBLK', '8', '0',
    '0', 'BLOCK', '8', '0', '2', '*Paper_Space', '70', '0', '10', '0.0', '20', '0.0', '30', '0.0', '3', '*Paper_Space', '1', '', '0', 'ENDBLK', '8', '0',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'ENTITIES',
    '0', 'LINE', '8', '0', '67', '0', '10', '0.0', '20', '0.0', '30', '0.0', '11', '200.0', '21', '100.0', '31', '0.0',
    '0', 'LINE', '8', '0', '67', '1', '10', '0.0', '20', '0.0', '30', '0.0', '11', '297.0', '21', '210.0', '31', '0.0',
    '0', 'ENDSEC',
    '0', 'EOF', '',
  ].join('\r\n');
}

async function stopChild(proc: ChildProcess | null, dataDir: string): Promise<void> {
  if (proc && proc.exitCode === null) {
    proc.kill('SIGTERM');
    await new Promise<void>((resolve) => {
      const t = setTimeout(() => {
        try {
          proc.kill('SIGKILL');
        } catch {
          // ignore
        }
        resolve();
      }, 3_000);
      proc.once('exit', () => {
        clearTimeout(t);
        resolve();
      });
    });
  }
  for (let i = 0; i < 10; i += 1) {
    try {
      fs.rmSync(dataDir, { recursive: true, force: true });
      break;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }
}

// Host-level cross-platform Playwright WebGL2 E2E coverage for the 4 front-channel / back-channel
// origin-routing & SSRF-fallback modes (real Linux Docker container network namespace coverage runs
// in `scripts/verify-docker-4way-matrix.mjs`).
test.describe('EI-16: Integrated upload origin-routing & SSRF-fallback matrix (host-level E2E)', () => {
  test('covers strict SSRF polling fallback + 3 split front-channel/back-channel webhook & .xcf proxy routing modes with real DWG & multi-layout DXF', async ({
    page,
  }) => {
    const bin = resolveServerBinary();
    const dwgBuffer = fs.readFileSync(SAMPLE_DWG_PATH);

    // =========================================================================
    // Case 1: Host xcad-server x Host mock-host (strict SSRF fallback + multi-layout switch)
    // =========================================================================
    {
      const mockPort = await getFreePort();
      const mockOrigin = `http://127.0.0.1:${mockPort}`;
      const apiPort = await getFreePort();
      const apiOrigin = `http://127.0.0.1:${apiPort}`;
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-ei16-c1-'));

      const proc = spawn(bin.command, bin.args, {
        cwd: REPO_ROOT,
        env: {
          ...process.env,
          XCAD_ADDR: `127.0.0.1:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_CORS_ALLOWED_ORIGINS: mockOrigin,
          XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY: '0',
          XCAD_OPENAPI_ALLOWED_HOSTS: '',
        },
        stdio: 'pipe',
      });
      const sandbox = createMockHostSandbox({ xcadOrigin: apiOrigin, autoRenderLatest: true });
      await sandbox.start(mockPort, '127.0.0.1');

      try {
        await waitForHttpOk(`${apiOrigin}/healthz`);
        await page.goto(mockOrigin);
        await page.waitForFunction(() => document.getElementById('host-status')?.textContent === 'sdk-ready');

        await page.setInputFiles('#inp-upload-cad', {
          name: 'case1-host-host.dxf',
          mimeType: 'application/dxf',
          buffer: Buffer.from(buildTwoLayoutDxf()),
        });
        await page.waitForFunction(() => {
          const s = document.getElementById('host-status')?.textContent ?? '';
          return s.startsWith('rendered:') || /failed|error|timeout|no-job-id/.test(s);
        });
        await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

        await page.click('[data-xcad-capsule="layout"]');
        const paperOption = page
          .locator('[data-xcad-layout-global]:not([data-xcad-layout-global="*Model_Space"])')
          .first();
        await expect(paperOption).toBeVisible();
        await paperOption.click();
        await page.waitForFunction(() => {
          const host = (window as unknown as { __MOCK_HOST__?: { getSdk?: () => { layoutInfo?: { globalName?: string } } } }).__MOCK_HOST__;
          const globalName = host?.getSdk?.()?.layoutInfo?.globalName ?? '';
          const s = document.getElementById('host-status')?.textContent ?? '';
          return (
            (s.startsWith('rendered:') && globalName !== '' && globalName !== '*Model_Space') ||
            /failed|error|timeout/.test(s)
          );
        });
        await expect(page.locator('#host-status')).toHaveText(/^rendered:/);
      } finally {
        await sandbox.stop();
        await stopChild(proc, dataDir);
      }
    }

    // =========================================================================
    // Case 2: Split webhook authority (models Docker xcad-server -> Host mock-host webhookOrigin routing)
    // Browser accesses mock-host at 127.0.0.1:<mockPort> and xcad-server at 127.0.0.1:<apiPort>,
    // while xcad-server delivers webhooks via distinct authority (`localhost:<mockPort>`).
    // =========================================================================
    {
      const mockPort = await getFreePort();
      const browserMockOrigin = `http://127.0.0.1:${mockPort}`;
      const containerToHostWebhookOrigin = `http://localhost:${mockPort}`;
      const apiPort = await getFreePort();
      const browserApiOrigin = `http://127.0.0.1:${apiPort}`;
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-ei16-c2-'));

      const proc = spawn(bin.command, bin.args, {
        cwd: REPO_ROOT,
        env: {
          ...process.env,
          XCAD_ADDR: `127.0.0.1:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_CORS_ALLOWED_ORIGINS: browserMockOrigin,
          XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY: '0',
          XCAD_OPENAPI_ALLOWED_HOSTS: `localhost:${mockPort}`,
        },
        stdio: 'pipe',
      });
      const sandbox = createMockHostSandbox({
        xcadOrigin: browserApiOrigin,
        webhookOrigin: containerToHostWebhookOrigin,
        autoRenderLatest: true,
      });
      await sandbox.start(mockPort, '0.0.0.0');

      try {
        await waitForHttpOk(`${browserApiOrigin}/healthz`);
        await page.goto(browserMockOrigin);
        await page.waitForFunction(() => document.getElementById('host-status')?.textContent === 'sdk-ready');

        await page.setInputFiles('#inp-upload-cad', {
          name: 'case2-docker-xcad-host-mock.dwg',
          mimeType: 'application/acad',
          buffer: dwgBuffer,
        });
        await page.waitForFunction(() => {
          const s = document.getElementById('host-status')?.textContent ?? '';
          return s.startsWith('rendered:') || /failed|error|timeout|no-job-id/.test(s);
        });
        await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

        const stateJson = (await (await fetch(`${browserMockOrigin}/biz-api/drawings`)).json()) as {
          webhookEvents: Array<{ status?: string; _deliverySource?: string }>;
        };
        expect(stateJson.webhookEvents.length).toBe(1);
        expect(stateJson.webhookEvents[0]?.status).toBe('succeeded');
        expect(stateJson.webhookEvents[0]?._deliverySource).toBe('server-push');
      } finally {
        await sandbox.stop();
        await stopChild(proc, dataDir);
      }
    }

    // =========================================================================
    // Case 3: Split .xcf proxy authority (models Host xcad-server <- containerized mock-host xcadInternalOrigin routing)
    // Browser front-channel uses `xcadOrigin = 127.0.0.1:<apiPort>`, while mock-host server-side
    // back-channel fetches `.xcf` artifacts via separate `xcadInternalOrigin = localhost:<apiPort>`.
    // =========================================================================
    {
      const mockPort = await getFreePort();
      const browserMockOrigin = `http://127.0.0.1:${mockPort}`;
      const apiPort = await getFreePort();
      const browserApiOrigin = `http://127.0.0.1:${apiPort}`;
      const containerToHostXcadInternalOrigin = `http://localhost:${apiPort}`;
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-ei16-c3-'));

      const proc = spawn(bin.command, bin.args, {
        cwd: REPO_ROOT,
        env: {
          ...process.env,
          XCAD_ADDR: `0.0.0.0:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_ALLOWED_HOSTS: `127.0.0.1:${apiPort},localhost:${apiPort}`,
          XCAD_CORS_ALLOWED_ORIGINS: browserMockOrigin,
          XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY: '0',
          XCAD_OPENAPI_ALLOWED_HOSTS: `127.0.0.1:${mockPort}`,
        },
        stdio: 'pipe',
      });
      const sandbox = createMockHostSandbox({
        xcadOrigin: browserApiOrigin,
        xcadInternalOrigin: containerToHostXcadInternalOrigin,
        autoRenderLatest: true,
      });
      await sandbox.start(mockPort, '0.0.0.0');

      try {
        await waitForHttpOk(`${browserApiOrigin}/healthz`);
        await page.goto(browserMockOrigin);
        await page.waitForFunction(() => document.getElementById('host-status')?.textContent === 'sdk-ready');

        await page.setInputFiles('#inp-upload-cad', {
          name: 'case3-host-xcad-docker-mock.dwg',
          mimeType: 'application/acad',
          buffer: dwgBuffer,
        });
        await page.waitForFunction(() => {
          const s = document.getElementById('host-status')?.textContent ?? '';
          return s.startsWith('rendered:') || /failed|error|timeout|no-job-id/.test(s);
        });
        await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

        const stateJson = (await (await fetch(`${browserMockOrigin}/biz-api/drawings`)).json()) as {
          webhookEvents: Array<{ status?: string; _deliverySource?: string }>;
        };
        expect(stateJson.webhookEvents.length).toBe(1);
        expect(stateJson.webhookEvents[0]?.status).toBe('succeeded');
        expect(stateJson.webhookEvents[0]?._deliverySource).toBe('server-push');
      } finally {
        await sandbox.stop();
        await stopChild(proc, dataDir);
      }
    }

    // =========================================================================
    // Case 4: 4-origin split (models front-channel vs internal service-DNS back-channel for both directions)
    // Browser front-channel uses `127.0.0.1:<apiPort>` & `127.0.0.1:<mockPort>`, while server-to-server
    // back-channel uses distinct authorities for BOTH `webhookOrigin` AND `xcadInternalOrigin`.
    // =========================================================================
    {
      const mockPort = await getFreePort();
      const browserMockOrigin = `http://127.0.0.1:${mockPort}`;
      const containerDnsMockOrigin = `http://localhost:${mockPort}`;
      const apiPort = await getFreePort();
      const browserApiOrigin = `http://127.0.0.1:${apiPort}`;
      const containerDnsXcadOrigin = `http://localhost:${apiPort}`;
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-ei16-c4-'));

      const proc = spawn(bin.command, bin.args, {
        cwd: REPO_ROOT,
        env: {
          ...process.env,
          XCAD_ADDR: `0.0.0.0:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_ALLOWED_HOSTS: `127.0.0.1:${apiPort},localhost:${apiPort}`,
          XCAD_CORS_ALLOWED_ORIGINS: browserMockOrigin,
          XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY: '0',
          XCAD_OPENAPI_ALLOWED_HOSTS: `localhost:${mockPort}`,
        },
        stdio: 'pipe',
      });
      const sandbox = createMockHostSandbox({
        xcadOrigin: browserApiOrigin,
        xcadInternalOrigin: containerDnsXcadOrigin,
        webhookOrigin: containerDnsMockOrigin,
        autoRenderLatest: true,
      });
      await sandbox.start(mockPort, '0.0.0.0');

      try {
        await waitForHttpOk(`${browserApiOrigin}/healthz`);
        await page.goto(browserMockOrigin);
        await page.waitForFunction(() => document.getElementById('host-status')?.textContent === 'sdk-ready');

        await page.setInputFiles('#inp-upload-cad', {
          name: 'case4-docker-xcad-docker-mock.dwg',
          mimeType: 'application/acad',
          buffer: dwgBuffer,
        });
        await page.waitForFunction(() => {
          const s = document.getElementById('host-status')?.textContent ?? '';
          return s.startsWith('rendered:') || /failed|error|timeout|no-job-id/.test(s);
        });
        await expect(page.locator('#host-status')).toHaveText(/^rendered:/);

        const stateJson = (await (await fetch(`${browserMockOrigin}/biz-api/drawings`)).json()) as {
          webhookEvents: Array<{ status?: string; _deliverySource?: string }>;
        };
        expect(stateJson.webhookEvents.length).toBe(1);
        expect(stateJson.webhookEvents[0]?.status).toBe('succeeded');
        expect(stateJson.webhookEvents[0]?._deliverySource).toBe('server-push');
      } finally {
        await sandbox.stop();
        await stopChild(proc, dataDir);
      }
    }
  });
});
