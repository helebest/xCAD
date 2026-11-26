import { mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { XCadClient } from '@xcad/sdk';
import App from './App.vue';

describe('@xcad/web App', () => {
  it('displays SDK status, real xcad-core WASM handshake, and healthy backend status', async () => {
    const client = new XCadClient({
      fetchImpl: async () =>
        new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
    });

    const wrapper = mount(App, { props: { client } });

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="sdk-card"]').text()).toContain('0.1.0');
      expect(wrapper.get('[data-testid="sdk-card"]').text()).toContain('active');
      expect(wrapper.get('[data-testid="wasm-card"]').text()).toContain('XCF1:v1');
      expect(wrapper.get('[data-testid="server-card"]').text()).toContain('ok');
      expect(wrapper.get('[data-testid="server-card"]').text()).toContain('XCF v1');
    });

    wrapper.unmount();
    client.dispose();
  });

  it('gracefully displays offline error state when health fetch fails', async () => {
    const client = new XCadClient({
      fetchImpl: async () => {
        throw new Error('ECONNREFUSED');
      },
    });

    const wrapper = mount(App, { props: { client } });

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="wasm-card"]').text()).toContain('XCF1:v1');
      const serverText = wrapper.get('[data-testid="server-card"]').text();
      expect(serverText).toContain('Offline / Unavailable');
      expect(serverText).toContain('ECONNREFUSED');
    });

    wrapper.unmount();
    client.dispose();
  });
});
