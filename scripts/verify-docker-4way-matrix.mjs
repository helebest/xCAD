#!/usr/bin/env node
/**
 * Real Docker Container + Host 2x2 Topology Matrix Regression Verifier for xCAD Integrated Mode:
 *   [1/4] Host xcad-server   x Host mock-host
 *   [2/4] Docker xcad-server x Host mock-host
 *   [3/4] Host xcad-server   x Docker mock-host
 *   [4/4] Docker xcad-server x Docker mock-host (shared Docker bridge network)
 *
 * Exercises real DWG conversion (`sample_r2000_cp936.dwg`), cross-boundary OpenAPI webhook delivery,
 * `.xcf` proxy streaming (`200 OK` + `206 Partial Content` `XCF1` magic), and optional Chromium WebGL2 render (`--browser`).
 */
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createMockHostSandbox } from '../e2e/mock-host-sandbox/server.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
const sampleDwgPath = path.join(
  repoRoot,
  'crates/xcad-dwg-sandbox/tests/fixtures/sample_r2000_cp936.dwg',
);

function parseArgs(argv) {
  let xcadImage = 'xcad:0.1.0';
  let nodeImage = 'node:24-bookworm-slim';
  let xcadBin = '';
  let useBrowser = false;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--xcad-image' && argv[i + 1]) {
      xcadImage = argv[i + 1];
      i += 1;
    } else if (argv[i] === '--node-image' && argv[i + 1]) {
      nodeImage = argv[i + 1];
      i += 1;
    } else if (argv[i] === '--xcad-bin' && argv[i + 1]) {
      xcadBin = path.resolve(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--browser') {
      useBrowser = true;
    }
  }
  if (!xcadBin) {
    const ext = process.platform === 'win32' ? '.exe' : '';
    const rel = path.join(repoRoot, 'target', 'release', `xcad-server${ext}`);
    const dbg = path.join(repoRoot, 'target', 'debug', `xcad-server${ext}`);
    if (fs.existsSync(rel) && fs.existsSync(dbg)) {
      xcadBin = fs.statSync(rel).mtimeMs >= fs.statSync(dbg).mtimeMs ? rel : dbg;
    } else {
      xcadBin = fs.existsSync(rel) ? rel : dbg;
    }
  }
  return { xcadImage, nodeImage, xcadBin, useBrowser };
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      if (!addr || typeof addr === 'string') {
        srv.close(() => reject(new Error('Failed to allocate free port')));
        return;
      }
      const p = addr.port;
      srv.close((err) => (err ? reject(err) : resolve(p)));
    });
  });
}

async function waitForHttpOk(url, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
      lastErr = new Error(`HTTP ${res.status}`);
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`Timed out waiting for ${url}: ${String(lastErr)}`);
}

function dockerRmForce(name) {
  try {
    execFileSync('docker', ['rm', '-f', name], { stdio: 'ignore' });
  } catch {
    // ignore
  }
}

function dockerNetworkRm(name) {
  try {
    execFileSync('docker', ['network', 'rm', name], { stdio: 'ignore' });
  } catch {
    // ignore
  }
}

async function stopProcess(proc, tempDir) {
  if (proc && proc.exitCode === null) {
    proc.kill('SIGTERM');
    await new Promise((resolve) => {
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
  if (tempDir) {
    for (let i = 0; i < 10; i += 1) {
      try {
        fs.rmSync(tempDir, { recursive: true, force: true });
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 150));
      }
    }
  }
}

async function verifyDwgConversionAndStream({
  label,
  browserXcadOrigin,
  browserMockOrigin,
  notifyUrl,
  browserInstance,
}) {
  const dwgBytes = fs.readFileSync(sampleDwgPath);

  if (browserInstance) {
    const page = await browserInstance.newPage({ viewport: { width: 1280, height: 800 } });
    try {
      await page.goto(browserMockOrigin);
      await page.waitForFunction(
        () => document.getElementById('host-status')?.textContent === 'sdk-ready',
        null,
        { timeout: 15_000 },
      );
      await page.setInputFiles('#inp-upload-cad', sampleDwgPath);
      await page.waitForFunction(
        () => {
          const s = document.getElementById('host-status')?.textContent ?? '';
          return s.startsWith('rendered:') || /failed|error|timeout|no-job-id/.test(s);
        },
        null,
        { timeout: 30_000 },
      );
      const finalStatus = (await page.locator('#host-status').textContent()) ?? '';
      if (!finalStatus.startsWith('rendered:')) {
        throw new Error(`[${label}] browser upload failed with status "${finalStatus}"`);
      }
    } finally {
      await page.close();
    }
  } else {
    const form = new FormData();
    form.append('file', new Blob([dwgBytes]), 'matrix-sample.dwg');
    form.append('scope', 'single');
    form.append('includeSearch', 'false');
    form.append('notifyUrl', notifyUrl);

    const submitRes = await fetch(`${browserXcadOrigin}/openapi/v1/conversions`, {
      method: 'POST',
      headers: { Origin: browserMockOrigin },
      body: form,
    });
    if (submitRes.status !== 202) {
      const errText = await submitRes.text();
      throw new Error(`[${label}] expected 202 on /openapi/v1/conversions, got ${submitRes.status}: ${errText}`);
    }
  }

  // Wait for real server-push webhook delivery on mock-host AND verify both .xcf 206 Range + 200 stream proxy modes
  const deadline = Date.now() + 20_000;
  let drawing = null;
  let pushWebhookCount = 0;
  while (Date.now() < deadline) {
    const stateRes = await fetch(`${browserMockOrigin}/biz-api/drawings`);
    const stateJson = await stateRes.json();
    const events = Array.isArray(stateJson.webhookEvents) ? stateJson.webhookEvents : [];
    const pushEvents = events.filter((ev) => ev && ev._deliverySource === 'server-push');
    pushWebhookCount = pushEvents.length;
    if (pushWebhookCount > 0 && Array.isArray(stateJson.drawings) && stateJson.drawings.length > 0) {
      drawing = stateJson.drawings[0];
      break;
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  if (!drawing || !Array.isArray(drawing.layouts) || drawing.layouts.length === 0) {
    throw new Error(
      `[${label}] real server-push webhook did not populate drawings on mock-host (${browserMockOrigin}); pushWebhooks=${pushWebhookCount}`,
    );
  }

  const fileUrl = `${browserMockOrigin}${drawing.layouts[0].fileUrl}`;
  const rangeRes = await fetch(fileUrl, { headers: { Range: 'bytes=0-3' } });
  if (rangeRes.status !== 206) {
    throw new Error(`[${label}] expected 206 Partial Content on .xcf Range fetch, got ${rangeRes.status}`);
  }
  const contentRange = rangeRes.headers.get('content-range') || '';
  if (!/^bytes 0-3\/\d+$/.test(contentRange)) {
    throw new Error(`[${label}] expected Content-Range "bytes 0-3/<total>", got "${contentRange}"`);
  }
  const rangeBuf = Buffer.from(await rangeRes.arrayBuffer());
  if (rangeBuf.byteLength !== 4) {
    throw new Error(`[${label}] expected 4-byte Range slice, got ${rangeBuf.byteLength} bytes`);
  }
  const magic = rangeBuf.toString('ascii');
  if (magic !== 'XCF1') {
    throw new Error(`[${label}] expected XCF1 magic from Range ${fileUrl}, got "${magic}"`);
  }

  const streamRes = await fetch(fileUrl);
  if (streamRes.status !== 200) {
    throw new Error(`[${label}] expected 200 OK on full .xcf stream fetch, got ${streamRes.status}`);
  }
  const streamBuf = Buffer.from(await streamRes.arrayBuffer());
  if (streamBuf.byteLength <= 4 || streamBuf.subarray(0, 4).toString('ascii') !== 'XCF1') {
    throw new Error(`[${label}] invalid full .xcf stream payload (${streamBuf.byteLength} bytes)`);
  }
  console.log(
    `[PASS] ${label} (pushWebhooks=${pushWebhookCount}, range=206, streamBytes=${streamBuf.byteLength}, xcfMagic=${magic})`,
  );
}

async function main() {
  const { xcadImage, nodeImage, xcadBin, useBrowser } = parseArgs(process.argv.slice(2));
  if (!fs.existsSync(xcadBin)) {
    throw new Error(`xcad-server binary not found at ${xcadBin}`);
  }

  let browserInstance = null;
  if (useBrowser) {
    const req = createRequire(path.join(repoRoot, 'package.json'));
    const { chromium } = req('@playwright/test');
    browserInstance = await chromium.launch({
      args: [
        '--enable-unsafe-swiftshader',
        '--use-gl=angle',
        '--use-angle=swiftshader-webgl',
        '--enable-webgl',
        '--ignore-gpu-blocklist',
      ],
    });
  }

  const mockDirPosix = path.join(repoRoot, 'e2e', 'mock-host-sandbox').replace(/\\/g, '/');

  try {
    // 1/4: Host xcad-server x Host mock-host
    {
      const apiPort = await getFreePort();
      const mockPort = await getFreePort();
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-4way-c1-'));
      const apiOrigin = `http://127.0.0.1:${apiPort}`;
      const mockOrigin = `http://127.0.0.1:${mockPort}`;

      const proc = spawn(xcadBin, [], {
        cwd: repoRoot,
        env: {
          ...process.env,
          XCAD_ADDR: `127.0.0.1:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_CORS_ALLOWED_ORIGINS: mockOrigin,
          XCAD_OPENAPI_ALLOWED_HOSTS: `127.0.0.1:${mockPort}`,
        },
        stdio: 'ignore',
      });
      const sandbox = createMockHostSandbox({ xcadOrigin: apiOrigin, autoRenderLatest: true });
      await sandbox.start(mockPort, '127.0.0.1');
      try {
        await waitForHttpOk(`${apiOrigin}/healthz`);
        await verifyDwgConversionAndStream({
          label: '[1/4] Host xcad-server x Host mock-host',
          browserXcadOrigin: apiOrigin,
          browserMockOrigin: mockOrigin,
          notifyUrl: `${mockOrigin}/biz-api/webhook/xcad`,
          browserInstance,
        });
      } finally {
        await sandbox.stop();
        await stopProcess(proc, dataDir);
      }
    }

    // 2/4: Docker xcad-server x Host mock-host
    {
      const apiPort = await getFreePort();
      const mockPort = await getFreePort();
      const containerName = `xcad-4way-c2-${process.pid}`;
      const apiOrigin = `http://127.0.0.1:${apiPort}`;
      const mockOrigin = `http://127.0.0.1:${mockPort}`;
      const webhookOrigin = `http://host.docker.internal:${mockPort}`;

      const sandbox = createMockHostSandbox({
        xcadOrigin: apiOrigin,
        webhookOrigin,
        autoRenderLatest: true,
      });
      await sandbox.start(mockPort, '0.0.0.0');
      dockerRmForce(containerName);
      try {
        execFileSync(
          'docker',
          [
            'run', '-d', '--name', containerName,
            '--add-host=host.docker.internal:host-gateway',
            '-e', `XCAD_ALLOWED_HOSTS=127.0.0.1:${apiPort},localhost:${apiPort}`,
            '-e', `XCAD_CORS_ALLOWED_ORIGINS=${mockOrigin}`,
            '-e', `XCAD_OPENAPI_ALLOWED_HOSTS=host.docker.internal:${mockPort}`,
            '-p', `${apiPort}:8090`,
            xcadImage,
          ],
          { stdio: 'ignore' },
        );
        await waitForHttpOk(`${apiOrigin}/healthz`);
        await verifyDwgConversionAndStream({
          label: '[2/4] Docker xcad-server x Host mock-host',
          browserXcadOrigin: apiOrigin,
          browserMockOrigin: mockOrigin,
          notifyUrl: `${webhookOrigin}/biz-api/webhook/xcad`,
          browserInstance,
        });
      } finally {
        dockerRmForce(containerName);
        await sandbox.stop();
      }
    }

    // 3/4: Host xcad-server x Docker mock-host (also tests automatic 127.0.0.1 -> host.docker.internal upstream .xcf fallback!)
    {
      const apiPort = await getFreePort();
      const mockPort = await getFreePort();
      const containerName = `xcad-4way-c3-mock-${process.pid}`;
      const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-4way-c3-'));
      const apiOrigin = `http://127.0.0.1:${apiPort}`;
      const mockOrigin = `http://127.0.0.1:${mockPort}`;

      const proc = spawn(xcadBin, [], {
        cwd: repoRoot,
        env: {
          ...process.env,
          XCAD_ADDR: `0.0.0.0:${apiPort}`,
          XCAD_DATA_DIR: dataDir,
          XCAD_AUTH_MODE: 'open',
          XCAD_ALLOW_INSECURE_OPEN: '1',
          XCAD_ALLOWED_HOSTS: `127.0.0.1:${apiPort},localhost:${apiPort},host.docker.internal,host.docker.internal:${apiPort}`,
          XCAD_CORS_ALLOWED_ORIGINS: mockOrigin,
          XCAD_OPENAPI_ALLOWED_HOSTS: `127.0.0.1:${mockPort}`,
        },
        stdio: 'ignore',
      });
      dockerRmForce(containerName);
      try {
        execFileSync(
          'docker',
          [
            'run', '-d', '--name', containerName,
            '--add-host=host.docker.internal:host-gateway',
            '-v', `${mockDirPosix}:/mock:ro`,
            '-e', 'XCAD_MOCK_HOST_PORT=8095',
            '-e', 'XCAD_MOCK_HOST_BIND=0.0.0.0',
            '-e', `XCAD_SERVER_ORIGIN=${apiOrigin}`,
            '-p', `${mockPort}:8095`,
            nodeImage,
            'node', '/mock/server.mjs',
          ],
          { stdio: 'ignore' },
        );
        await waitForHttpOk(`${apiOrigin}/healthz`);
        await waitForHttpOk(`${mockOrigin}/health`);
        await verifyDwgConversionAndStream({
          label: '[3/4] Host xcad-server x Docker mock-host',
          browserXcadOrigin: apiOrigin,
          browserMockOrigin: mockOrigin,
          notifyUrl: `${mockOrigin}/biz-api/webhook/xcad`,
          browserInstance,
        });
      } finally {
        dockerRmForce(containerName);
        await stopProcess(proc, dataDir);
      }
    }

    // 4/4: Docker xcad-server x Docker mock-host (isolated Docker bridge network)
    {
      const apiPort = await getFreePort();
      const mockPort = await getFreePort();
      const netName = `xcad-4way-net-${process.pid}`;
      const xcadContainer = `xcad-4way-c4-srv-${process.pid}`;
      const mockContainer = `xcad-4way-c4-mock-${process.pid}`;
      const apiOrigin = `http://127.0.0.1:${apiPort}`;
      const mockOrigin = `http://127.0.0.1:${mockPort}`;

      dockerRmForce(xcadContainer);
      dockerRmForce(mockContainer);
      dockerNetworkRm(netName);
      try {
        execFileSync('docker', ['network', 'create', netName], { stdio: 'ignore' });
        execFileSync(
          'docker',
          [
            'run', '-d', '--name', xcadContainer,
            '--network', netName,
            '--network-alias', 'xcad-server',
            '-e', `XCAD_ALLOWED_HOSTS=127.0.0.1:${apiPort},localhost:${apiPort},xcad-server,xcad-server:8090`,
            '-e', `XCAD_CORS_ALLOWED_ORIGINS=${mockOrigin}`,
            '-e', 'XCAD_OPENAPI_ALLOWED_HOSTS=mock-host:8095',
            '-p', `${apiPort}:8090`,
            xcadImage,
          ],
          { stdio: 'ignore' },
        );
        execFileSync(
          'docker',
          [
            'run', '-d', '--name', mockContainer,
            '--network', netName,
            '--network-alias', 'mock-host',
            '-v', `${mockDirPosix}:/mock:ro`,
            '-e', 'XCAD_MOCK_HOST_PORT=8095',
            '-e', 'XCAD_MOCK_HOST_BIND=0.0.0.0',
            '-e', `XCAD_SERVER_ORIGIN=${apiOrigin}`,
            '-e', 'XCAD_INTERNAL_ORIGIN=http://xcad-server:8090',
            '-e', 'XCAD_WEBHOOK_ORIGIN=http://mock-host:8095',
            '-p', `${mockPort}:8095`,
            nodeImage,
            'node', '/mock/server.mjs',
          ],
          { stdio: 'ignore' },
        );
        await waitForHttpOk(`${apiOrigin}/healthz`);
        await waitForHttpOk(`${mockOrigin}/health`);
        await verifyDwgConversionAndStream({
          label: '[4/4] Docker xcad-server x Docker mock-host',
          browserXcadOrigin: apiOrigin,
          browserMockOrigin: mockOrigin,
          notifyUrl: 'http://mock-host:8095/biz-api/webhook/xcad',
          browserInstance,
        });
      } finally {
        dockerRmForce(mockContainer);
        dockerRmForce(xcadContainer);
        dockerNetworkRm(netName);
      }
    }
  } finally {
    if (browserInstance) {
      await browserInstance.close();
    }
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
