import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { expect, test } from '@playwright/test';

const REPO_ROOT = path.resolve(import.meta.dirname, '..');
const WEB_DIST_DIR = path.join(REPO_ROOT, 'packages', 'xcad-web', 'dist');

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

function signBearerV2(
  secret: string,
  claims: {
    sub: string;
    display_name: string;
    role_label: string | null;
    capabilities: string[];
    watermark_enforced?: boolean;
    doc_scope?: string | null;
  },
): string {
  const v2Key = crypto
    .createHash('sha256')
    .update(Buffer.concat([Buffer.from('xcad-bearer-v2-key\0', 'utf8'), Buffer.from(secret, 'utf8')]))
    .digest();
  const payloadClaims = {
    sub: claims.sub,
    display_name: claims.display_name,
    role_label: claims.role_label,
    capabilities: claims.capabilities,
    watermark_enforced: claims.watermark_enforced ?? false,
    doc_scope: claims.doc_scope ?? null,
  };
  const exp = Math.floor(Date.now() / 1000) + 3600;
  const claimsHex = Buffer.from(JSON.stringify(payloadClaims), 'utf8').toString('hex');
  const payload = `v2.${claimsHex}.${exp}`;
  const sig = crypto.createHmac('sha256', v2Key).update(payload).digest('hex');
  return `${payload}.${sig}`;
}

function buildMinimalDxf(): string {
  return [
    '0', 'SECTION', '2', 'HEADER',
    '9', '$INSUNITS', '70', '4',
    '0', 'ENDSEC',
    '0', 'SECTION', '2', 'ENTITIES',
    '0', 'LINE', '8', '0',
    '10', '0', '20', '0', '30', '0',
    '11', '120', '21', '80', '31', '0',
    '0', 'ENDSEC',
    '0', 'EOF',
    '',
  ].join('\r\n');
}

async function readRequestBody(req: http.IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

async function stopServerAndCleanup(proc: ChildProcess | null, dataDir: string): Promise<void> {
  try {
    if (proc && proc.exitCode === null) proc.kill();
  } catch {
    // Ignore shutdown errors
  }
  await new Promise((r) => setTimeout(r, 250));
  try {
    fs.rmSync(dataDir, { recursive: true, force: true });
  } catch {
    // Ignore Windows file-handle release race
  }
}

test.describe('Standalone Enterprise IAM SSO E2E (OIDC, External Bridge & Iframe Isolation)', () => {
  test('SSO-OIDC-01 & SSO-ISO-01: built-in OIDC+PKCE redirects to target ?docId=, scrubs hash, displays roleLabel, and isolates iframe embeds', async ({
    page,
  }) => {
    const iamPort = await getFreePort();
    const serverPort = await getFreePort();
    const hostPort = await getFreePort();
    const secret = 'e2e-oidc-bearer-secret-0123456789abcdef';
    const tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-e2e-sso-oidc-'));
    const serverOrigin = `http://127.0.0.1:${serverPort}`;
    const hostOrigin = `http://127.0.0.1:${hostPort}`;

    let authorizeHits = 0;
    let recordedChallenge = '';
    const issuedCode = 'mock-oidc-code-e2e-1';
    const issuedAccessToken = 'mock-oidc-access-token-e2e-1';

    const mockIamServer = http.createServer(async (req, res) => {
      const reqUrl = new URL(req.url ?? '/', `http://127.0.0.1:${iamPort}`);
      if (req.method === 'GET' && reqUrl.pathname === '/oauth/authorize') {
        authorizeHits += 1;
        const redirectUri = reqUrl.searchParams.get('redirect_uri') ?? '';
        const state = reqUrl.searchParams.get('state') ?? '';
        const challenge = reqUrl.searchParams.get('code_challenge') ?? '';
        const method = reqUrl.searchParams.get('code_challenge_method') ?? '';
        if (!redirectUri || !state || !challenge || method !== 'S256') {
          res.writeHead(400, { 'Content-Type': 'text/plain' });
          res.end('invalid authorize params');
          return;
        }
        recordedChallenge = challenge;
        const sep = redirectUri.includes('?') ? '&' : '?';
        res.writeHead(302, {
          Location: `${redirectUri}${sep}code=${encodeURIComponent(issuedCode)}&state=${encodeURIComponent(state)}`,
        });
        res.end();
        return;
      }

      if (req.method === 'POST' && reqUrl.pathname === '/oauth/token') {
        const body = new URLSearchParams(await readRequestBody(req));
        const code = body.get('code');
        const verifier = body.get('code_verifier') ?? '';
        const expectedChallenge = crypto
          .createHash('sha256')
          .update(verifier, 'utf8')
          .digest('base64url');
        if (code !== issuedCode || !verifier || expectedChallenge !== recordedChallenge) {
          res.writeHead(400, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ error: 'invalid_grant' }));
          return;
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            access_token: issuedAccessToken,
            token_type: 'Bearer',
            expires_in: 3600,
          }),
        );
        return;
      }

      if (req.method === 'GET' && reqUrl.pathname === '/oauth/userinfo') {
        if (req.headers.authorization !== `Bearer ${issuedAccessToken}`) {
          res.writeHead(401, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ error: 'invalid_token' }));
          return;
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            sub: 'iam-oidc-u1',
            name: '张审图',
            title: '结构专业审图',
            groups: ['cad-reviewers'],
          }),
        );
        return;
      }

      res.writeHead(404);
      res.end('Not Found');
    });

    const hostServer = http.createServer((_req, res) => {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end(`<!doctype html>
        <html>
          <body style="margin:0">
            <iframe
              id="xcad-embed-frame"
              src="${serverOrigin}/?parentOrigin=${encodeURIComponent(hostOrigin)}"
              style="width:100vw;height:100vh;border:0"
            ></iframe>
          </body>
        </html>`);
    });

    await new Promise<void>((resolve) => mockIamServer.listen(iamPort, '127.0.0.1', resolve));
    await new Promise<void>((resolve) => hostServer.listen(hostPort, '127.0.0.1', resolve));

    const bin = resolveServerBinary();
    const serverProc = spawn(bin.command, bin.args, {
      cwd: REPO_ROOT,
      env: {
        ...process.env,
        XCAD_ADDR: `127.0.0.1:${serverPort}`,
        XCAD_DATA_DIR: tempDataDir,
        XCAD_STATIC_DIR: WEB_DIST_DIR,
        XCAD_AUTH_MODE: 'bearer',
        XCAD_AUTH_SECRET: secret,
        XCAD_EMBED_ALLOWED_ORIGINS: hostOrigin,
        XCAD_SSO_AUTH_URL: `http://127.0.0.1:${iamPort}/oauth/authorize`,
        XCAD_SSO_TOKEN_URL: `http://127.0.0.1:${iamPort}/oauth/token`,
        XCAD_SSO_USERINFO_URL: `http://127.0.0.1:${iamPort}/oauth/userinfo`,
        XCAD_SSO_CLIENT_ID: 'xcad-e2e-client',
        XCAD_SSO_CLIENT_SECRET: 'xcad-e2e-secret',
        XCAD_SSO_REDIRECT_URI: `${serverOrigin}/api/v1/auth/sso/callback`,
        XCAD_SSO_ROLE_LABEL_CLAIM: 'title',
        XCAD_SSO_GROUP_CLAIM: 'groups',
        XCAD_SSO_CAPABILITY_MAP: 'cad-reviewers=workbench',
      },
      stdio: 'pipe',
    });

    try {
      await waitForHttpOk(`${serverOrigin}/api/v1/health`);

      // Seed a drawing via admin Bearer token so we can test ?docId= recovery across SSO redirect
      const adminToken = signBearerV2(secret, {
        sub: 'seed-admin',
        display_name: 'Seed Admin',
        role_label: '管理员',
        capabilities: ['drawing:read', 'drawing:upload'],
      });
      const form = new FormData();
      form.append(
        'file',
        new Blob([buildMinimalDxf()], { type: 'application/dxf' }),
        'xcad-oidc-target.dxf',
      );
      const uploadRes = await fetch(`${serverOrigin}/api/v1/drawings`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${adminToken}` },
        body: form,
      });
      expect(uploadRes.status).toBe(201);
      const uploaded = (await uploadRes.json()) as { docId: string };

      // 1. SSO-OIDC-01: top-level browser visit auto-redirects through Mock IAM and returns to target drawing
      await page.goto(`${serverOrigin}/?docId=${encodeURIComponent(uploaded.docId)}`);
      await expect(page.getByTestId('active-drawing-title')).toContainText('xcad-oidc-target.dxf');
      await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

      // URL hash scrubbed and token persisted in sessionStorage
      const currentUrl = new URL(page.url());
      expect(currentUrl.hash).toBe('');
      expect(currentUrl.searchParams.get('docId')).toBe(uploaded.docId);
      expect(authorizeHits).toBe(1);

      // Topbar identity popover shows IAM userName + roleLabel + 退出登录
      await page.getByTestId('reviewer-identity-locked').click();
      await expect(page.getByTestId('reviewer-identity-name')).toContainText('张审图');
      await expect(page.getByTestId('reviewer-identity-role')).toContainText('结构专业审图');
      await expect(page.getByTestId('btn-sso-logout')).toBeVisible();

      // 2. SSO-ISO-01: embedded iframe with ?parentOrigin= NEVER triggers SSO redirect
      const hitsBeforeEmbed = authorizeHits;
      const embedContext = await page.context().browser()!.newContext();
      const embedPage = await embedContext.newPage();
      try {
        await embedPage.goto(hostOrigin);
        const frame = embedPage.frameLocator('#xcad-embed-frame');
        await expect(frame.getByTestId('app-topbar')).toBeVisible();
        await embedPage.waitForTimeout(400);
        expect(authorizeHits).toBe(hitsBeforeEmbed);
        await expect(frame.getByTestId('standalone-sso-gate')).toHaveCount(0);
      } finally {
        await embedContext.close();
      }
    } finally {
      mockIamServer.close();
      hostServer.close();
      await stopServerAndCleanup(serverProc, tempDataDir);
    }
  });

  test('SSO-EXT-01: external SSO bridge redirects with state, verifies callback, scrubs hash, and redirects on logout', async ({
    page,
  }) => {
    const portalPort = await getFreePort();
    const serverPort = await getFreePort();
    const secret = 'e2e-ext-sso-bearer-secret-abcdef0123456789';
    const tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-e2e-sso-ext-'));
    const serverOrigin = `http://127.0.0.1:${serverPort}`;

    let loginHits = 0;
    let logoutHits = 0;

    const mockPortalServer = http.createServer((req, res) => {
      const reqUrl = new URL(req.url ?? '/', `http://127.0.0.1:${portalPort}`);
      if (req.method === 'GET' && reqUrl.pathname === '/portal/login') {
        loginHits += 1;
        const redirectUri = reqUrl.searchParams.get('redirect_uri') ?? '';
        const state = reqUrl.searchParams.get('state') ?? '';
        if (!redirectUri || !state) {
          res.writeHead(400, { 'Content-Type': 'text/plain' });
          res.end('missing redirect_uri or state');
          return;
        }
        const v2Token = signBearerV2(secret, {
          sub: 'ext-portal-u2',
          display_name: '王总工',
          role_label: '外部门户审图',
          capabilities: ['drawing:read', 'drawing:export'],
        });
        res.writeHead(302, {
          Location: `${redirectUri}#xcad_token=${encodeURIComponent(v2Token)}&state=${encodeURIComponent(state)}`,
        });
        res.end();
        return;
      }

      if (req.method === 'GET' && reqUrl.pathname === '/portal/logout') {
        logoutHits += 1;
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(
          '<!doctype html><html><body><h1 data-testid="portal-logged-out">External Portal Logged Out</h1></body></html>',
        );
        return;
      }

      res.writeHead(404);
      res.end('Not Found');
    });

    await new Promise<void>((resolve) => mockPortalServer.listen(portalPort, '127.0.0.1', resolve));

    const bin = resolveServerBinary();
    const serverProc = spawn(bin.command, bin.args, {
      cwd: REPO_ROOT,
      env: {
        ...process.env,
        XCAD_ADDR: `127.0.0.1:${serverPort}`,
        XCAD_DATA_DIR: tempDataDir,
        XCAD_STATIC_DIR: WEB_DIST_DIR,
        XCAD_AUTH_MODE: 'bearer',
        XCAD_AUTH_SECRET: secret,
        XCAD_SSO_LOGIN_URL: `http://127.0.0.1:${portalPort}/portal/login`,
        XCAD_SSO_LOGOUT_URL: `http://127.0.0.1:${portalPort}/portal/logout`,
      },
      stdio: 'pipe',
    });

    try {
      await waitForHttpOk(`${serverOrigin}/api/v1/health`);

      await page.goto(`${serverOrigin}/`);
      await expect(page.getByTestId('drawing-library-view')).toBeVisible();
      expect(loginHits).toBe(1);
      expect(new URL(page.url()).hash).toBe('');

      // Verify identity & click 退出登录 -> redirects to external portal logout
      await page.getByTestId('reviewer-identity-locked').click();
      await expect(page.getByTestId('reviewer-identity-name')).toContainText('王总工');
      await expect(page.getByTestId('reviewer-identity-role')).toContainText('外部门户审图');

      await page.getByTestId('btn-sso-logout').click();
      await expect(page.getByTestId('portal-logged-out')).toBeVisible();
      expect(logoutHits).toBe(1);
    } finally {
      mockPortalServer.close();
      await stopServerAndCleanup(serverProc, tempDataDir);
    }
  });
});
