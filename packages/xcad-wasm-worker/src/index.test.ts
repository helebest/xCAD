import { describe, expect, it } from 'vitest';
import { getCoreHandshake } from './index.js';

describe('xcad-wasm-worker', () => {
  it('loads real xcad-core WASM and returns XCF1:v1 handshake', async () => {
    const handshake = await getCoreHandshake();
    expect(handshake).toBe('XCF1:v1');
  });
});
