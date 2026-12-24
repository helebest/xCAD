import { flushPromises, mount } from '@vue/test-utils';
import { XCadClient } from '@xcad/sdk';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import {
  SSO_BEARER_TOKEN_STORAGE_KEY,
  SSO_EXPECTED_STATE_STORAGE_KEY,
  SSO_PENDING_OIDC_STORAGE_KEY,
  buildSsoRedirectTarget,
  setSsoNavigator,
} from './sso-auth';

function makeOidcBearerClient(options: {
  ssoMode?: 'oidc' | 'external' | null;
  ssoLoginUrl?: string | null;
  ssoLogoutUrl?: string | null;
  validToken?: string;
  docId?: string;
  onAuthHeader?: (url: string, auth: string | null) => void;
}) {
  const validToken = options.validToken ?? 'v2.oidc-valid-token';
  const docId = options.docId ?? 'doc-sso-1';
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input, init) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      const auth = headers.get('Authorization');
      options.onAuthHeader?.(url, auth);

      if (url.endsWith('/api/v1/health')) {
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/embed/config')) {
        return new Response(
          JSON.stringify({
            authMode: 'bearer',
            watermarkEnforced: false,
            embedAllowedOrigins: [],
            ...(options.ssoMode ? { ssoMode: options.ssoMode } : {}),
            ...(options.ssoLoginUrl ? { ssoLoginUrl: options.ssoLoginUrl } : {}),
            ...(options.ssoLogoutUrl ? { ssoLogoutUrl: options.ssoLogoutUrl } : {}),
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (auth !== `Bearer ${validToken}`) {
        return new Response(
          JSON.stringify({ error: 'unauthorized', message: 'token_expired' }),
          { status: 401, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/session')) {
        return new Response(
          JSON.stringify({
            authMode: 'bearer',
            userSub: 'iam-user-42',
            userName: '李审图',
            roleLabel: '暖通专业审图',
            capabilities: ['drawing:read', 'drawing:export', 'annotation:create'],
            watermarkEnforced: false,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith(`/api/v1/drawings/${docId}`)) {
        return new Response(
          JSON.stringify({
            docId,
            title: 'xcad-sso-target-plan.dxf',
            revId: 'rev-sso-1',
            revNo: 1,
            sourceSha256: 'sha-sso-1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1_700_000_000_000,
            layouts: [
              {
                layoutId: 'lay-sso-model',
                layoutIndex: 0,
                name: 'Model',
                isPaper: false,
                primCount: 12,
                xcfRawLen: 64,
                xcfStoredLen: 64,
                etag: 'etag-sso-1',
                xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-sso-model/xcf`,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/xcf')) {
        return new Response(new Uint8Array(64), { status: 200 });
      }
      if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('Not Found', { status: 404 });
    },
  });
}

describe('Standalone Enterprise IAM SSO (@xcad/web)', () => {
  let prevUrl = '/';

  beforeEach(() => {
    prevUrl = `${window.location.pathname}${window.location.search}${window.location.hash}`;
    window.sessionStorage.clear();
    setSsoNavigator(null);
  });

  afterEach(() => {
    setSsoNavigator(null);
    window.sessionStorage.clear();
    window.history.replaceState(null, '', prevUrl || '/');
  });

  it('SSO-OIDC-01: redirects unauthenticated top-level bearer user to /api/v1/auth/sso/login preserving return_to, then scrubs #xcad_token and loads target drawing', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.history.replaceState(null, '', '/?docId=doc-sso-1');
    const client1 = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
    });

    const wrap1 = mount(App, { props: { client: client1 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(navigated).toHaveLength(1);
    });
    const loginUrl = new URL(navigated[0]!, window.location.origin);
    expect(loginUrl.pathname).toBe('/api/v1/auth/sso/login');
    expect(loginUrl.searchParams.get('return_to')).toBe('/?docId=doc-sso-1');
    const issuedClientState = loginUrl.searchParams.get('client_state') ?? '';
    expect(issuedClientState).toMatch(/^[0-9a-f]{32}$/);
    expect(window.sessionStorage.getItem(SSO_PENDING_OIDC_STORAGE_KEY)).toBe(issuedClientState);
    wrap1.unmount();
    client1.dispose();

    // Simulate OIDC callback returning to /?docId=doc-sso-1#xcad_token=v2.oidc-valid-token&oidc_state=<client_state>
    navigated.length = 0;
    window.history.replaceState(
      null,
      '',
      `/?docId=doc-sso-1#xcad_token=v2.oidc-valid-token&oidc_state=${issuedClientState}`,
    );
    const client2 = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
    });

    const wrap2 = mount(App, { props: { client: client2 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap2.find('[data-testid="active-drawing-title"]').exists()).toBe(true);
    });

    // Hash scrubbed immediately, token persisted in sessionStorage, pending OIDC state consumed, zero redirect loop
    expect(window.location.hash).toBe('');
    expect(window.location.search).toBe('?docId=doc-sso-1');
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBe('v2.oidc-valid-token');
    expect(window.sessionStorage.getItem(SSO_PENDING_OIDC_STORAGE_KEY)).toBeNull();
    expect(navigated).toHaveLength(0);
    expect(wrap2.get('[data-testid="active-drawing-title"]').text()).toContain(
      'xcad-sso-target-plan.dxf',
    );

    // Topbar identity popover displays IAM userName, roleLabel, and 退出登录 action
    await wrap2.get('[data-testid="reviewer-identity-locked"]').trigger('click');
    await flushPromises();
    const popover = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
    expect(popover?.textContent).toContain('李审图');
    expect(popover?.textContent).toContain('暖通专业审图');
    expect(document.body.querySelector('[data-testid="btn-sso-logout"]')).not.toBeNull();

    wrap2.unmount();
    client2.dispose();
  });

  it('SSO-OIDC-03: scrubs #sso_error, halts auto-redirect loop, and allows manual retry via btn-sso-retry', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.stale-token');
    window.sessionStorage.setItem(SSO_EXPECTED_STATE_STORAGE_KEY, 'old-state');
    window.history.replaceState(null, '', '/?docId=doc-sso-1#sso_error=iam_denied');

    const client = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
    });
    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });

    expect(window.location.hash).toBe('');
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY)).toBeNull();
    expect(navigated).toHaveLength(0);

    const retryBtn = wrap.get('[data-testid="btn-sso-retry"]');
    expect(retryBtn.text()).toContain('重新单点登录');
    await retryBtn.trigger('click');
    expect(navigated).toHaveLength(1);
    const retryUrl = new URL(navigated[0]!, window.location.origin);
    expect(retryUrl.pathname).toBe('/api/v1/auth/sso/login');
    expect(retryUrl.searchParams.get('return_to')).toBe('/?docId=doc-sso-1');
    expect(retryUrl.searchParams.get('client_state')).toBe(
      window.sessionStorage.getItem(SSO_PENDING_OIDC_STORAGE_KEY),
    );

    wrap.unmount();
    client.dispose();
  });

  it('SSO-EXT-01: runs external SSO redirect with CSRF state, validates matching callback state, and supports SSO logout with & without ssoLogoutUrl', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.history.replaceState(null, '', '/?view=library');
    const client1 = makeOidcBearerClient({
      ssoMode: 'external',
      ssoLoginUrl: 'https://iam.example.com/sso/login',
      ssoLogoutUrl: 'https://iam.example.com/sso/logout',
      validToken: 'v2.ext-valid-token',
    });

    const wrap1 = mount(App, { props: { client: client1 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(navigated).toHaveLength(1);
    });
    const redirectUrl = new URL(navigated[0]!);
    expect(redirectUrl.origin + redirectUrl.pathname).toBe('https://iam.example.com/sso/login');
    expect(redirectUrl.searchParams.get('redirect_uri')).toBe(
      `${window.location.origin}/?view=library`,
    );
    const issuedState = redirectUrl.searchParams.get('state') ?? '';
    expect(issuedState).toMatch(/^[0-9a-f]{32}$/);
    expect(window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY)).toBe(issuedState);
    wrap1.unmount();
    client1.dispose();

    // Callback with matching state succeeds, scrubs hash, consumes state, and allows logout redirect
    navigated.length = 0;
    window.history.replaceState(
      null,
      '',
      `/?view=library#xcad_token=v2.ext-valid-token&state=${issuedState}`,
    );
    const client2 = makeOidcBearerClient({
      ssoMode: 'external',
      ssoLoginUrl: 'https://iam.example.com/sso/login',
      ssoLogoutUrl: 'https://iam.example.com/sso/logout',
      validToken: 'v2.ext-valid-token',
    });

    const wrap2 = mount(App, { props: { client: client2 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap2.get('[data-testid="reviewer-identity-locked"]').attributes('aria-label')).toContain(
        '李审图',
      );
    });
    expect(window.location.hash).toBe('');
    expect(window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY)).toBeNull();
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBe('v2.ext-valid-token');
    expect(navigated).toHaveLength(0);

    // Click 退出登录 -> clears sessionStorage & redirects to ssoLogoutUrl
    await wrap2.get('[data-testid="reviewer-identity-locked"]').trigger('click');
    await flushPromises();
    const logoutBtn = document.body.querySelector(
      '[data-testid="btn-sso-logout"]',
    ) as HTMLButtonElement | null;
    expect(logoutBtn).not.toBeNull();
    logoutBtn!.click();
    await vi.waitFor(() => {
      expect(navigated).toEqual(['https://iam.example.com/sso/logout']);
    });
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(client2.getAuthToken()).toBeUndefined();

    wrap2.unmount();
    client2.dispose();

    // Logout without ssoLogoutUrl shows logged-out gate with retry button instead of redirecting
    navigated.length = 0;
    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.ext-valid-token');
    window.history.replaceState(null, '', '/?docId=doc-sso-1');
    const client3 = makeOidcBearerClient({
      ssoMode: 'external',
      ssoLoginUrl: 'https://iam.example.com/sso/login',
      ssoLogoutUrl: null,
      validToken: 'v2.ext-valid-token',
    });
    const wrap3 = mount(App, { props: { client: client3 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap3.find('[data-testid="active-drawing-title"]').exists()).toBe(true);
    });
    await wrap3.get('[data-testid="reviewer-identity-locked"]').trigger('click');
    await flushPromises();
    (document.body.querySelector('[data-testid="btn-sso-logout"]') as HTMLButtonElement).click();
    await vi.waitFor(() => {
      expect(wrap3.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });
    expect(navigated).toHaveLength(0);
    expect(wrap3.get('[data-testid="standalone-sso-gate"]').text()).toContain('已退出企业单点登录');
    expect(wrap3.find('[data-testid="btn-sso-retry"]').exists()).toBe(true);

    wrap3.unmount();
    client3.dispose();
  });

  it('SSO-EXT-02: blocks Login CSRF on missing/mismatched state and re-triggers SSO login on runtime 401 token_expired', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    // 1. Mismatched state blocks Login CSRF
    const seenAuthHeaders: Array<string | null> = [];
    window.sessionStorage.setItem(SSO_EXPECTED_STATE_STORAGE_KEY, 'expected-csrf-state-123');
    window.history.replaceState(null, '', '/?view=library#xcad_token=v2.attacker-forged&state=wrong');
    const client1 = makeOidcBearerClient({
      ssoMode: 'external',
      ssoLoginUrl: 'https://iam.example.com/sso/login',
      validToken: 'v2.attacker-forged',
      onAuthHeader: (_url, auth) => seenAuthHeaders.push(auth),
    });
    const wrap1 = mount(App, { props: { client: client1 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap1.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });
    expect(window.location.hash).toBe('');
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY)).toBeNull();
    expect(seenAuthHeaders.some((h) => h?.includes('attacker-forged'))).toBe(false);
    expect(navigated).toHaveLength(0);
    wrap1.unmount();
    client1.dispose();

    // 2. Runtime 401 token_expired during library refresh clears token and re-triggers external SSO redirect
    let tokenExpired = false;
    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.session-live');
    window.history.replaceState(null, '', '/?view=library');
    const client2 = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const auth = new Headers(init?.headers).get('Authorization');
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
              ssoMode: 'external',
              ssoLoginUrl: 'https://iam.example.com/sso/login',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (tokenExpired || auth !== 'Bearer v2.session-live') {
          return new Response(
            JSON.stringify({ error: 'unauthorized', message: 'token_expired' }),
            { status: 401, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              userSub: 'iam-user-42',
              userName: '李审图',
              roleLabel: '暖通专业审图',
              capabilities: ['drawing:read'],
              watermarkEnforced: false,
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrap2 = mount(App, { props: { client: client2 }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap2.find('[data-testid="library-refresh-btn"]').exists()).toBe(true);
    });
    expect(navigated).toHaveLength(0);

    // Expire token server-side and trigger library refresh -> 401 clears token & re-initiates SSO redirect
    tokenExpired = true;
    await wrap2.get('[data-testid="library-refresh-btn"]').trigger('click');
    await vi.waitFor(() => {
      expect(navigated).toHaveLength(1);
    });
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(client2.getAuthToken()).toBeUndefined();
    const reLoginUrl = new URL(navigated[0]!);
    expect(reLoginUrl.origin + reLoginUrl.pathname).toBe('https://iam.example.com/sso/login');
    expect(reLoginUrl.searchParams.get('redirect_uri')).toBe(
      `${window.location.origin}/?view=library`,
    );
    expect(reLoginUrl.searchParams.get('state')).toBe(
      window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY),
    );

    wrap2.unmount();
    client2.dispose();
  });

  it('SSO-ISO-01: never redirects or mounts standalone SSO gate inside iframe, ?parentOrigin=, or ?share= contexts', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    // 1. ?parentOrigin= embed isolation
    window.history.replaceState(null, '', '/?parentOrigin=https%3A%2F%2Ferp.example.com');
    const c1 = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
    });
    const w1 = mount(App, { props: { client: c1 }, attachTo: document.body });
    await flushPromises();
    expect(navigated).toHaveLength(0);
    expect(w1.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);
    w1.unmount();
    c1.dispose();

    // 2. ?share= link isolation
    window.history.replaceState(null, '', '/?share=share-ticket-abc');
    const c2 = makeOidcBearerClient({
      ssoMode: 'external',
      ssoLoginUrl: 'https://iam.example.com/sso/login',
    });
    const w2 = mount(App, { props: { client: c2 }, attachTo: document.body });
    await flushPromises();
    expect(navigated).toHaveLength(0);
    expect(w2.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);
    w2.unmount();
    c2.dispose();

    // 3. Embedded iframe (window.self !== window.top) isolation
    window.history.replaceState(null, '', '/?docId=doc-sso-1');
    const origTopDesc = Object.getOwnPropertyDescriptor(window, 'top');
    Object.defineProperty(window, 'top', { value: {} as Window, configurable: true });
    const c3 = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
    });
    try {
      const w3 = mount(App, { props: { client: c3 }, attachTo: document.body });
      await flushPromises();
      expect(navigated).toHaveLength(0);
      expect(w3.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);
      w3.unmount();
    } finally {
      if (origTopDesc) {
        Object.defineProperty(window, 'top', origTopDesc);
      }
      c3.dispose();
    }
  });

  it('rejects unsolicited #xcad_token without an active OIDC or external login transaction in sessionStorage', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    // No pending_oidc and no expected_state in sessionStorage -> unsolicited #xcad_token MUST be rejected
    const seenAuthHeaders: Array<string | null> = [];
    window.history.replaceState(null, '', '/?docId=doc-sso-1#xcad_token=v2.unsolicited-attacker');
    const client = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
      validToken: 'v2.unsolicited-attacker',
      onAuthHeader: (_url, auth) => seenAuthHeaders.push(auth),
    });

    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });

    expect(window.location.hash).toBe('');
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(client.getAuthToken()).toBeUndefined();
    expect(seenAuthHeaders.some((h) => h?.includes('unsolicited-attacker'))).toBe(false);
    expect(navigated).toHaveLength(0);
    expect(wrap.get('[data-testid="standalone-sso-gate"]').text()).toContain('校验失败');

    wrap.unmount();
    client.dispose();
  });

  it('preserves stored SSO token and avoids redirect loop when getSession fails with non-401 (500/network) error', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.valid-stored-tok');
    window.history.replaceState(null, '', '/?view=library');

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
              ssoMode: 'oidc',
              ssoLoginUrl: '/api/v1/auth/sso/login',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({ error: 'internal_error', message: 'Upstream temporary outage' }),
            { status: 500, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(
            JSON.stringify({ error: 'internal_error', message: 'Upstream temporary outage' }),
            { status: 500, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="error-banner"]').exists()).toBe(true);
    });

    expect(navigated).toHaveLength(0);
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBe('v2.valid-stored-tok');
    expect(client.getAuthToken()).toBe('v2.valid-stored-tok');
    expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);

    wrap.unmount();
    client.dispose();
  });

  it('clears stray #sso_error and completes initial auto-load when server confirms open auth mode', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.history.replaceState(null, '', '/?docId=doc-open-1#sso_error=stale_err');
    let drawingFetched = false;
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'open',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({
              authMode: 'open',
              userSub: 'open-reviewer',
              userName: '演示用户',
              roleLabel: null,
              capabilities: ['drawing:read', 'drawing:upload'],
              watermarkEnforced: false,
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-open-1')) {
          drawingFetched = true;
          return new Response(
            JSON.stringify({
              docId: 'doc-open-1',
              title: 'xcad-open-sheet.dxf',
              revId: 'rev-open-1',
              revNo: 1,
              sourceSha256: 'sha-open-1',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 1_700_000_000_000,
              layouts: [
                {
                  layoutId: 'lay-open-model',
                  layoutIndex: 0,
                  name: 'Model',
                  isPaper: false,
                  primCount: 8,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'etag-open-1',
                  xcfUrl: '/api/v1/drawings/doc-open-1/layouts/lay-open-model/xcf',
                },
              ],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(64), { status: 200 });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(drawingFetched).toBe(true);
      expect(wrap.find('[data-testid="active-drawing-title"]').exists()).toBe(true);
    });
    expect(wrap.get('[data-testid="active-drawing-title"]').text()).toContain('xcad-open-sheet.dxf');
    expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);
    expect(navigated).toHaveLength(0);

    wrap.unmount();
    client.dispose();
  });

  it('rejects #xcad_token when pending_oidc exists but oidc_state is missing or mismatched, and preserves #fragment in buildSsoRedirectTarget', async () => {
    // URL.searchParams keeps #fragment after query params
    const built = buildSsoRedirectTarget(
      { ssoMode: 'external', ssoLoginUrl: 'https://iam.example.com/portal/login#sso-tab' },
      { origin: 'https://cad.example.com', pathname: '/workbench', search: '?docId=d1' },
    );
    const parsed = new URL(built.url);
    expect(parsed.hash).toBe('#sso-tab');
    expect(parsed.searchParams.get('redirect_uri')).toBe('https://cad.example.com/workbench?docId=d1');
    expect(parsed.searchParams.get('state')).toBe(built.expectedState);

    // Abandoned pending_oidc MUST NOT accept an unrelated #xcad_token missing oidc_state
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));
    window.sessionStorage.setItem(SSO_PENDING_OIDC_STORAGE_KEY, 'expected-oidc-tx-1');
    window.history.replaceState(null, '', '/?docId=doc-sso-1#xcad_token=v2.stale-attack');
    const client = makeOidcBearerClient({
      ssoMode: 'oidc',
      ssoLoginUrl: '/api/v1/auth/sso/login',
      validToken: 'v2.stale-attack',
    });
    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });
    expect(window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)).toBeNull();
    expect(window.sessionStorage.getItem(SSO_PENDING_OIDC_STORAGE_KEY)).toBeNull();
    expect(client.getAuthToken()).toBeUndefined();
    expect(navigated).toHaveLength(0);
    wrap.unmount();
    client.dispose();
  });

  it('keeps standalone-sso-gate visible over an active drawing on token expiry when ssoLoginUrl is unset, and preserves caller authToken on 500 getSession outage', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    // 1. Caller-supplied XCadClient({ authToken }) preserved on 500 getSession outage
    window.history.replaceState(null, '', '/?view=library');
    const callerClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      authToken: 'v2.caller-injected-token',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
              ssoMode: 'oidc',
              ssoLoginUrl: '/api/v1/auth/sso/login',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response(JSON.stringify({ message: 'Service temporarily unavailable' }), {
          status: 500,
          headers: { 'Content-Type': 'application/json' },
        });
      },
    });
    const wrap1 = mount(App, { props: { client: callerClient }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap1.find('[data-testid="error-banner"]').exists()).toBe(true);
    });
    expect(navigated).toHaveLength(0);
    expect(callerClient.getAuthToken()).toBe('v2.caller-injected-token');
    expect(wrap1.find('[data-testid="standalone-sso-gate"]').exists()).toBe(false);
    wrap1.unmount();
    callerClient.dispose();

    // 2. Token expires while a drawing is active & ssoLoginUrl is unset -> standalone-sso-gate overlays active drawing
    let expired = false;
    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.active-drawing-tok');
    window.history.replaceState(null, '', '/?docId=doc-active-exp');
    const activeClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (expired) {
          return new Response(JSON.stringify({ error: 'unauthorized', message: 'token_expired' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              userSub: 'u-exp-1',
              userName: '张工',
              roleLabel: '审图',
              capabilities: ['drawing:read'],
              watermarkEnforced: false,
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-active-exp')) {
          return new Response(
            JSON.stringify({
              docId: 'doc-active-exp',
              title: 'xcad-active-exp.dxf',
              revId: 'rev-1',
              revNo: 1,
              sourceSha256: 'sha-exp',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 1_700_000_000_000,
              layouts: [
                {
                  layoutId: 'lay-1',
                  layoutIndex: 0,
                  name: 'Model',
                  isPaper: false,
                  primCount: 8,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'e1',
                  xcfUrl: '/api/v1/drawings/doc-active-exp/layouts/lay-1/xcf',
                },
                {
                  layoutId: 'lay-2',
                  layoutIndex: 1,
                  name: 'Layout1',
                  isPaper: true,
                  primCount: 4,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'e2',
                  xcfUrl: '/api/v1/drawings/doc-active-exp/layouts/lay-2/xcf',
                },
              ],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(64), { status: 200 });
        }
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      },
    });
    const wrap2 = mount(App, { props: { client: activeClient }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap2.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
    });
    expired = true;
    await wrap2.get('[data-testid="btn-layout-switcher"]').trigger('click');
    await flushPromises();
    await wrap2.get('[data-testid="layout-option-Layout1"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrap2.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });
    // Cached active drawing remains mounted underneath the auth-required gate
    expect(wrap2.find('[data-testid="active-drawing-title"]').exists()).toBe(true);
    wrap2.unmount();
    activeClient.dispose();
  });

  it('sets logged-out status before closing multiple open drawings during logout so sibling 401 never triggers SSO redirect', async () => {
    const navigated: string[] = [];
    setSsoNavigator((url) => navigated.push(url));

    window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, 'v2.multi-tab-tok');
    window.history.replaceState(null, '', '/?docId=doc-a');
    let rejectSecondaryXcf = false;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const auth = new Headers(init?.headers).get('Authorization');
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [],
              ssoMode: 'oidc',
              ssoLoginUrl: '/api/v1/auth/sso/login',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (auth !== 'Bearer v2.multi-tab-tok') {
          return new Response(JSON.stringify({ error: 'unauthorized', message: 'token_expired' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              userSub: 'u-multi',
              userName: '多图用户',
              roleLabel: '审图',
              capabilities: ['drawing:read'],
              watermarkEnforced: false,
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(
            JSON.stringify([
              {
                docId: 'doc-a',
                title: 'sheet-a.dxf',
                latestRevId: 'rev-a',
                createdAtMs: 1_700_000_000_000,
                updatedAtMs: 1_700_000_000_000,
              },
              {
                docId: 'doc-b',
                title: 'sheet-b.dxf',
                latestRevId: 'rev-b',
                createdAtMs: 1_700_000_000_000,
                updatedAtMs: 1_700_000_000_000,
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-a') || url.endsWith('/api/v1/drawings/doc-b')) {
          const docId = url.endsWith('/doc-a') ? 'doc-a' : 'doc-b';
          return new Response(
            JSON.stringify({
              docId,
              title: `${docId}.dxf`,
              revId: `rev-${docId}`,
              revNo: 1,
              sourceSha256: `sha-${docId}`,
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 1_700_000_000_000,
              layouts: [
                {
                  layoutId: `lay-${docId}`,
                  layoutIndex: 0,
                  name: 'Model',
                  isPaper: false,
                  primCount: 6,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: `e-${docId}`,
                  xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-${docId}/xcf`,
                },
              ],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/xcf')) {
          if (rejectSecondaryXcf) {
            return new Response(JSON.stringify({ message: 'token_expired' }), { status: 401 });
          }
          return new Response(new Uint8Array(64), { status: 200 });
        }
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      },
    });

    const wrap = mount(App, { props: { client }, attachTo: document.body });
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="active-drawing-title"]').exists()).toBe(true);
    });

    // Open a second drawing so drawings.value has 2 entries before logout
    await wrap.get('[data-testid="nav-tab-library"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="library-open-doc-b"]').exists()).toBe(true);
    });
    await wrap.get('[data-testid="library-open-doc-b"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrap.get('[data-testid="active-drawing-title"]').text()).toContain('doc-b.dxf');
    });

    // Trigger logout -> closing doc-b tries to switch to uncached doc-a and hits 401, MUST NOT redirect!
    rejectSecondaryXcf = true;
    await wrap.get('[data-testid="reviewer-identity-locked"]').trigger('click');
    await flushPromises();
    (document.body.querySelector('[data-testid="btn-sso-logout"]') as HTMLButtonElement).click();
    await vi.waitFor(() => {
      expect(wrap.find('[data-testid="standalone-sso-gate"]').exists()).toBe(true);
    });
    expect(navigated).toHaveLength(0);
    expect(wrap.get('[data-testid="standalone-sso-gate"]').text()).toContain('已退出企业单点登录');

    wrap.unmount();
    client.dispose();
  });
});
