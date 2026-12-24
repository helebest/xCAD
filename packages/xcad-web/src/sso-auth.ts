import { normalizeEmbedOrigin } from '@xcad/sdk';

export const SSO_BEARER_TOKEN_STORAGE_KEY = 'xcad.sso.bearer_token';
export const SSO_EXPECTED_STATE_STORAGE_KEY = 'xcad.sso.expected_state';
export const SSO_PENDING_OIDC_STORAGE_KEY = 'xcad.sso.pending_oidc';

export type SsoMode = 'oidc' | 'external';

export interface StandaloneSsoConfig {
  ssoMode: SsoMode | null;
  ssoLoginUrl: string | null;
  ssoLogoutUrl: string | null;
}

export type StandaloneSsoStatus =
  | { kind: 'error'; reason: string }
  | { kind: 'logged-out' }
  | { kind: 'auth-required' }
  | null;

export type SsoNavigateFn = (url: string) => void;

export type SsoHashExtractionResult =
  | { kind: 'none' }
  | { kind: 'token'; token: string }
  | { kind: 'error'; reason: string };

export interface StandaloneSsoEnv {
  search?: string | undefined;
  isEmbeddedFrame?: boolean | undefined;
}

let customSsoNavigator: SsoNavigateFn | null = null;

export function setSsoNavigator(fn: SsoNavigateFn | null): void {
  customSsoNavigator = fn;
}

export function navigateSso(url: string): void {
  if (customSsoNavigator) {
    customSsoNavigator(url);
    return;
  }
  if (typeof window !== 'undefined' && window.location) {
    window.location.replace(url);
  }
}

export function isStandaloneSsoEligible(env: StandaloneSsoEnv = {}): boolean {
  const search =
    env.search ?? (typeof window !== 'undefined' ? (window.location?.search ?? '') : '');
  const params = new URLSearchParams(search);
  if (normalizeEmbedOrigin(params.get('parentOrigin')) !== null) {
    return false;
  }
  if ((params.get('share')?.trim() ?? '').length > 0) {
    return false;
  }
  let embedded = env.isEmbeddedFrame;
  if (embedded === undefined && typeof window !== 'undefined') {
    try {
      embedded = window.self !== window.top;
    } catch {
      embedded = true;
    }
  }
  return !embedded;
}

export function readStoredSsoToken(): string | null {
  try {
    if (typeof window === 'undefined' || !window.sessionStorage) return null;
    const raw = window.sessionStorage.getItem(SSO_BEARER_TOKEN_STORAGE_KEY)?.trim() ?? '';
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}

export function writeStoredSsoToken(token: string): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.setItem(SSO_BEARER_TOKEN_STORAGE_KEY, token);
    }
  } catch {
    // Ignore storage quota or restricted-mode errors.
  }
}

export function clearStoredSsoToken(): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.removeItem(SSO_BEARER_TOKEN_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors.
  }
}

export function writeExpectedSsoState(state: string): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.setItem(SSO_EXPECTED_STATE_STORAGE_KEY, state);
    }
  } catch {
    // Ignore storage errors.
  }
}

export function clearExpectedSsoState(): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.removeItem(SSO_EXPECTED_STATE_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors.
  }
}

export function readAndConsumeExpectedSsoState(): string | null {
  try {
    if (typeof window === 'undefined' || !window.sessionStorage) return null;
    const raw = window.sessionStorage.getItem(SSO_EXPECTED_STATE_STORAGE_KEY)?.trim() ?? '';
    window.sessionStorage.removeItem(SSO_EXPECTED_STATE_STORAGE_KEY);
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}

export function writePendingOidcLogin(oidcState: string): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.setItem(SSO_PENDING_OIDC_STORAGE_KEY, oidcState);
    }
  } catch {
    // Ignore storage errors.
  }
}

export function clearPendingOidcLogin(): void {
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.removeItem(SSO_PENDING_OIDC_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors.
  }
}

export function readAndConsumePendingOidcLogin(): string | null {
  try {
    if (typeof window === 'undefined' || !window.sessionStorage) return null;
    const raw = window.sessionStorage.getItem(SSO_PENDING_OIDC_STORAGE_KEY)?.trim() ?? '';
    window.sessionStorage.removeItem(SSO_PENDING_OIDC_STORAGE_KEY);
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}

function scrubLocationHash(): void {
  if (typeof window === 'undefined' || !window.location || !window.history) return;
  const cleanUrl = `${window.location.pathname || '/'}${window.location.search || ''}`;
  try {
    window.history.replaceState(null, '', cleanUrl);
  } catch {
    // Ignore restricted history API environments.
  }
}

function sanitizeSsoErrorReason(raw: string | null): string {
  const trimmed = raw?.trim() ?? '';
  if (/^[a-zA-Z0-9._-]{1,64}$/.test(trimmed)) {
    return trimmed;
  }
  return 'sso_failed';
}

export function consumeStandaloneSsoHash(): SsoHashExtractionResult {
  if (typeof window === 'undefined' || !window.location) {
    return { kind: 'none' };
  }
  const rawHash = window.location.hash ?? '';
  if (!rawHash || rawHash.length <= 1) {
    return { kind: 'none' };
  }
  const params = new URLSearchParams(rawHash.slice(1));
  if (params.has('xcad_token')) {
    scrubLocationHash();
    const expectedState = readAndConsumeExpectedSsoState();
    const pendingOidcState = readAndConsumePendingOidcLogin();
    const hasReturnedState = params.has('state');
    const returnedState = params.get('state')?.trim() ?? '';
    const returnedOidcState = params.get('oidc_state')?.trim() ?? '';
    const validExternal = expectedState !== null && returnedState === expectedState;
    const validOidc =
      pendingOidcState !== null &&
      !hasReturnedState &&
      returnedOidcState.length > 0 &&
      returnedOidcState === pendingOidcState;
    if (!validExternal && !validOidc) {
      clearStoredSsoToken();
      return { kind: 'error', reason: 'state_mismatch' };
    }
    const token = params.get('xcad_token')?.trim() ?? '';
    if (!token) {
      clearStoredSsoToken();
      return { kind: 'error', reason: 'missing_token' };
    }
    writeStoredSsoToken(token);
    return { kind: 'token', token };
  }

  if (params.has('sso_error')) {
    scrubLocationHash();
    clearStoredSsoToken();
    clearExpectedSsoState();
    clearPendingOidcLogin();
    return { kind: 'error', reason: sanitizeSsoErrorReason(params.get('sso_error')) };
  }

  return { kind: 'none' };
}

export function generateSsoStateHex(byteLength = 16): string {
  const bytes = new Uint8Array(byteLength);
  if (
    typeof globalThis.crypto !== 'undefined' &&
    typeof globalThis.crypto.getRandomValues === 'function'
  ) {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < byteLength; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

export function buildSsoRedirectTarget(
  config: { ssoMode: SsoMode | null; ssoLoginUrl: string },
  loc: { origin: string; pathname: string; search: string },
): { url: string; expectedState: string | null; pendingOidcState: string | null } {
  const loginUrl = config.ssoLoginUrl.trim();
  const relativeReturn = `${loc.pathname || '/'}${loc.search || ''}`;
  const u = new URL(loginUrl, loc.origin);
  if (config.ssoMode === 'oidc' || loginUrl.startsWith('/')) {
    const oidcState = generateSsoStateHex(16);
    u.searchParams.set('return_to', relativeReturn);
    u.searchParams.set('client_state', oidcState);
    const url = loginUrl.startsWith('/') ? `${u.pathname}${u.search}${u.hash}` : u.toString();
    return {
      url,
      expectedState: null,
      pendingOidcState: oidcState,
    };
  }
  const state = generateSsoStateHex(16);
  const absoluteRedirect = `${loc.origin}${relativeReturn}`;
  u.searchParams.set('redirect_uri', absoluteRedirect);
  u.searchParams.set('state', state);
  return {
    url: u.toString(),
    expectedState: state,
    pendingOidcState: null,
  };
}

export function isUnauthorizedHttpError(err: unknown): boolean {
  if (!err) return false;
  if (typeof err === 'object' && 'status' in err && (err as { status?: unknown }).status === 401) {
    return true;
  }
  const msg = err instanceof Error ? err.message : String(err);
  return /\bHTTP\s*401\b/i.test(msg) || /\btoken_expired\b/i.test(msg);
}

export function describeSsoGateCopy(
  status: Exclude<StandaloneSsoStatus, null>,
  hasSsoLoginUrl: boolean,
): { title: string; detail: string } {
  if (status.kind === 'logged-out') {
    return {
      title: '已退出企业单点登录',
      detail: '当前浏览器会话凭证已清除。如需继续审阅图纸，请重新登录。',
    };
  }
  if (status.kind === 'error') {
    switch (status.reason) {
      case 'state_mismatch':
        return {
          title: '企业单点登录校验失败',
          detail: '回调状态参数不匹配（已拦截潜在登录伪造），请重新发起企业单点登录。',
        };
      case 'iam_denied':
        return {
          title: '企业单点登录未完成',
          detail: '企业身份认证已取消或被拒绝，请确认访问权限后重试。',
        };
      case 'exchange_failed':
        return {
          title: '企业单点登录未完成',
          detail: '企业身份令牌交换失败，请稍后重试或联系系统管理员。',
        };
      default:
        return {
          title: '企业单点登录未完成',
          detail: '未能完成企业身份验证，请重新登录或联系系统管理员。',
        };
    }
  }
  if (hasSsoLoginUrl) {
    return {
      title: '需要企业身份认证',
      detail: '当前服务已启用企业单点登录，请点击下方按钮完成身份验证。',
    };
  }
  return {
    title: '需要企业身份认证',
    detail: '当前服务已启用 Bearer 集成鉴权，请从业务系统或企业单点登录入口访问。',
  };
}
