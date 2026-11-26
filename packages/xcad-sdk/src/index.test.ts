import { describe, expect, it } from 'vitest';
import { SDK_VERSION, XCadClient } from './index.js';

describe('@xcad/sdk XCadClient', () => {
  it('returns real WASM handshake from xcad-core', async () => {
    const client = new XCadClient();
    expect(SDK_VERSION).toBe('0.1.0');
    expect(client.isDisposed()).toBe(false);
    await expect(client.getCoreHandshake()).resolves.toBe('XCF1:v1');
    client.dispose();
  });

  it('checks server health and throws on HTTP error or invalid payload', async () => {
    const okClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090/',
      fetchImpl: async (input) => {
        expect(String(input)).toBe('http://127.0.0.1:8090/api/v1/health');
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      },
    });
    await expect(okClient.checkServerHealth()).resolves.toEqual({
      status: 'ok',
      engine: 'xcad',
      xcfVersion: 1,
    });
    okClient.dispose();

    const failClient = new XCadClient({
      fetchImpl: async () => new Response('Not Found', { status: 404 }),
    });
    await expect(failClient.checkServerHealth()).rejects.toThrow(/404/);
    failClient.dispose();
  });

  it('rejects operations after dispose()', async () => {
    const client = new XCadClient();
    client.dispose();
    client.dispose(); // idempotent
    expect(client.isDisposed()).toBe(true);
    await expect(client.getCoreHandshake()).rejects.toThrow(/disposed/);
    await expect(client.checkServerHealth()).rejects.toThrow(/disposed/);
  });
});
