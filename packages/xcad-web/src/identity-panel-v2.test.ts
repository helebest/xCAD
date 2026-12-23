import { flushPromises, mount } from '@vue/test-utils';
import { ALL_WORKBENCH_CAPABILITIES, XCadClient } from '@xcad/sdk';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import App from './App.vue';
import AppTopbar from './components/AppTopbar.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';

function makeOpenStubClient(): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input) => {
      const url = String(input);
      if (url.endsWith('/api/v1/health')) {
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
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
            user: {
              sub: 'open-reviewer',
              displayName: '演示用户 1',
              roleLabel: null,
              capabilities: [...ALL_WORKBENCH_CAPABILITIES],
            },
            watermarkEnforced: false,
            docScope: null,
            embedAllowedOrigins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings/doc-id-1')) {
        return new Response(
          JSON.stringify({
            docId: 'doc-id-1',
            title: 'identity-test.dxf',
            revId: 'rev-id-1',
            revNo: 1,
            sourceSha256: 'sha-id-1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1_700_000_000_000,
            layouts: [
              {
                layoutId: 'lay-id-1',
                layoutIndex: 0,
                name: 'Model',
                isPaper: false,
                primCount: 4,
                xcfRawLen: 64,
                xcfStoredLen: 64,
                etag: 'etag-id-1',
                xcfUrl: '/api/v1/drawings/doc-id-1/layouts/lay-id-1/xcf',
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
}

describe('PR 2 — Dual-Mode Read-Only「审图身份」Panel, Multi-Tab Slot & Single-Slot Mutex', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  afterEach(() => {
    document.body.innerHTML = '';
    window.history.replaceState({}, '', '/');
  });

  it('renders open-mode pure read-only card (no inputs, no role radios, no apply button, no 演示模式 badge, conditional collab online indicator)', async () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        open: true,
        authMode: 'open',
        userName: '演示用户 2',
        avatarText: '2',
        roleLabel: null,
        peerCount: 1,
        connectionState: 'disconnected',
        inCollabRoom: false,
      },
      attachTo: document.body,
    });
    try {
      await flushPromises();

    // Trigger displays numeric slot '2', active ring, invisible 36x36 hit target, and NO offline dot outside collab room
    const trigger = wrapper.get('[data-testid="btn-reviewer-identity"]');
    expect(wrapper.get('[data-testid="reviewer-avatar-initial"]').text()).toBe('2');
    expect(trigger.classes()).toContain('ring-1');
    expect(trigger.classes()).toContain('after:-inset-1');
    expect(trigger.attributes('aria-label')).not.toContain('未连接');
    expect(wrapper.find('[data-testid="reviewer-connection-dot"]').exists()).toBe(false);

    // Body-portaled popover renders clean read-only card with zero inputs, zero apply button, zero 演示模式 badge, zero sessionId
    const popover = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
    expect(popover).not.toBeNull();
    expect(popover?.querySelector('#reviewer-identity-title')?.textContent?.trim()).toBe('审图身份');
    expect(popover?.querySelector('[data-testid="reviewer-identity-name"]')?.textContent?.trim()).toBe(
      '演示用户 2',
    );
    expect(popover?.querySelector('[data-testid="reviewer-connection-badge"]')).toBeNull();
    expect(popover?.querySelector('[data-testid="reviewer-identity-role"]')).toBeNull();
    expect(popover?.querySelector('[data-testid="reviewer-session-id"]')).toBeNull();
    expect(popover?.querySelector('input')).toBeNull();
    expect(popover?.querySelector('[data-testid="btn-apply-identity"]')).toBeNull();
    expect(popover?.textContent).not.toContain('演示模式');
    expect(popover?.textContent).not.toContain('未连接');

    // Enter collab room (connected with 1 peer = 2 在线): dot & online pill appear
    await wrapper.setProps({ inCollabRoom: true, connectionState: 'connected', peerCount: 1 });
    await flushPromises();
    expect(wrapper.find('[data-testid="reviewer-connection-dot"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="reviewer-connection-dot"]').classes()).toContain(
      'bg-status-success',
    );
    expect(
      document.body.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
    ).toBe('2 在线');

    // Reconnecting in collab room: warning dot & 重连中…
    await wrapper.setProps({ connectionState: 'reconnecting' });
    await flushPromises();
    expect(wrapper.get('[data-testid="reviewer-connection-dot"]').classes()).toContain(
      'bg-status-warning',
    );
    expect(
      document.body.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
    ).toBe('重连中…');

    // Terminal unauthorized state MUST NOT misreport as 重连中… or render warning dot
    await wrapper.setProps({ connectionState: 'unauthorized' });
    await flushPromises();
    expect(wrapper.find('[data-testid="reviewer-connection-dot"]').exists()).toBe(false);
    expect(document.body.querySelector('[data-testid="reviewer-connection-badge"]')).toBeNull();
    expect(trigger.attributes('aria-label')).not.toContain('重连');
    } finally {
      wrapper.unmount();
    }
  });

  it('renders bearer-mode read-only card with initial avatar, optional roleLabel badge, and zero sessionId footer', async () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        open: true,
        authMode: 'bearer',
        userName: '张总工',
        avatarText: null,
        roleLabel: '结构专业审核',
        peerCount: 2,
        connectionState: 'connected',
        inCollabRoom: true,
      },
      attachTo: document.body,
    });
    try {
      await flushPromises();

    expect(wrapper.find('[data-testid="reviewer-identity-locked"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="reviewer-avatar-initial"]').text()).toBe('张');
    expect(
      document.body.querySelector('[data-testid="reviewer-identity-name"]')?.textContent?.trim(),
    ).toBe('张总工');
    expect(
      document.body.querySelector('[data-testid="reviewer-identity-role"]')?.textContent?.trim(),
    ).toBe('结构专业审核');
    expect(
      document.body.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
    ).toBe('3 在线');
    expect(document.body.querySelector('[data-testid="reviewer-session-id"]')).toBeNull();
    expect(document.body.querySelector('[data-testid="collab-peer-count"]')).toBeNull();

    // When enterprise omits roleLabel -> badge is omitted cleanly
    await wrapper.setProps({ roleLabel: null });
    await flushPromises();
    expect(document.body.querySelector('[data-testid="reviewer-identity-role"]')).toBeNull();
    } finally {
      wrapper.unmount();
    }
  });

  it('adds ml-auto on AppTopbar right action cluster and enforces bidirectional single-slot mutex in App.vue', async () => {
    const topbarWrap = mount(AppTopbar, {
      props: {
        activeView: 'workbench',
        activeDrawingTitle: 'A-101.dwg',
        activeDrawingRevNo: 1,
        authMode: 'open',
        userName: '演示用户 1',
        avatarText: '1',
        inCollabRoom: true,
        identityOpen: false,
        peerCount: 0,
        connectionState: 'connected',
      },
    });
    const rightZone = topbarWrap.get('[data-testid="app-topbar-right"]');
    expect(rightZone.classes()).toContain('ml-auto');
    topbarWrap.unmount();

    // Full App.vue integration: auto-claims demo slot 1 & enforces bidirectional mutex with DisplaySettingsPanel
    window.history.replaceState({}, '', '/?docId=doc-id-1');
    const client = makeOpenStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    try {
      await flushPromises();
      // Auto-claimed demo slot 1 in open mode
      expect(appWrap.get('[data-testid="reviewer-avatar-initial"]').text()).toBe('1');

      // 1. Open DisplaySettingsPanel -> then click reviewer identity -> DisplaySettingsPanel closes automatically
      await appWrap.get('[data-testid="btn-display-settings"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="display-settings-panel"]').exists()).toBe(true);

      await appWrap.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      expect(document.body.querySelector('[data-testid="reviewer-identity-popover"]')).not.toBeNull();
      expect(appWrap.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

      // 2. While reviewer identity is open, click DisplaySettingsPanel -> reviewer identity closes automatically
      await appWrap.get('[data-testid="btn-display-settings"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
      expect(appWrap.get('[data-testid="btn-reviewer-identity"]').attributes('aria-expanded')).toBe(
        'false',
      );

      // 3. Re-open identity, then switch activeView to library -> identity closes & dot hides
      await appWrap.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      expect(appWrap.get('[data-testid="btn-reviewer-identity"]').attributes('aria-expanded')).toBe(
        'true',
      );
      await appWrap.get('[data-testid="nav-tab-library"]').trigger('click');
      await flushPromises();
      expect(appWrap.get('[data-testid="btn-reviewer-identity"]').attributes('aria-expanded')).toBe(
        'false',
      );
      expect(appWrap.find('[data-testid="reviewer-connection-dot"]').exists()).toBe(false);
    } finally {
      appWrap.unmount();
      client.dispose();
    }
  });

  it('restores preferred active ledger on desktop close, displaces left panels on narrow mobile (<776px), and clears demo headers when switching to bearer mode', async () => {
    // 1. Desktop preferred ledger restoration + narrow-mobile left-overlay mutual exclusion
    window.history.replaceState({}, '', '/?docId=doc-id-1');
    const origWidth = window.innerWidth;
    const openClient = makeOpenStubClient();
    const appWrap = mount(App, {
      props: { client: openClient, initialView: 'workbench' },
      attachTo: document.body,
    });
    try {
      await flushPromises();
      // Enable markup mode & open markup ledger on desktop
      await appWrap.get('[data-testid="tool-markup"]').trigger('click');
      await flushPromises();
      await appWrap.get('[data-testid="toggle-markup-ledger"]').setValue(true);
      await flushPromises();
      expect(appWrap.find('[data-testid="markup-list-panel"]').exists()).toBe(true);

      // Opening 审图身份 temporarily hides markup ledger; closing restores preferred markup ledger on desktop!
      await appWrap.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
      await appWrap.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="markup-list-panel"]').exists()).toBe(true);

      // Narrow mobile (<776px): opening 审图身份 closes Search overlay & hides markup sub-panel
      Object.defineProperty(window, 'innerWidth', { value: 390, configurable: true });
      window.dispatchEvent(new Event('resize'));
      await flushPromises();
      await appWrap.get('[data-testid="tool-search"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="text-search-panel"]').exists()).toBe(true);

      await appWrap.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      expect(appWrap.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      expect(appWrap.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    } finally {
      Object.defineProperty(window, 'innerWidth', { value: origWidth, configurable: true });
      window.dispatchEvent(new Event('resize'));
      appWrap.unmount();
      openClient.dispose();
    }

    // 2. Bearer mode transition clears any demo-installed X-XCad-User-* headers on XCadClient
    const seenSessionHeaders: Array<{ sub: string | null; name: string | null }> = [];
    const bearerClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({ authMode: 'bearer', watermarkEnforced: false, embedAllowedOrigins: [] }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          const hdrs = new Headers(init?.headers);
          seenSessionHeaders.push({
            sub: hdrs.get('X-XCad-User-Sub'),
            name: hdrs.get('X-XCad-User-Name'),
          });
          return new Response(JSON.stringify({ error: 'unauthorized' }), {
            status: 401,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      },
    });
    const bearerWrap = mount(App, { props: { client: bearerClient, initialView: 'library' } });
    try {
      await flushPromises();
      // After getEmbedConfig() reports bearer, releaseOpenDemoIdentitySlot() cleared demo headers before getSession()!
      expect(seenSessionHeaders).toEqual([{ sub: null, name: null }]);
    } finally {
      bearerWrap.unmount();
      bearerClient.dispose();
    }
  });
});
