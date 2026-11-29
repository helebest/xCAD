import { describe, expect, it } from 'vitest';
import { XCadClient, normalizeRasterBasename } from './index.js';

describe('M2d @xcad/sdk client & normalizeRasterBasename', () => {
  it('normalizes Windows/POSIX paths, NFD/NFC Unicode, and case identically to Rust vectorizer', () => {
    expect(normalizeRasterBasename('C:\\Site\\Cafe\u0301_Plan.PNG')).toBe('caf\u00e9_plan.png');
    expect(normalizeRasterBasename('/ref/nested/Caf\u00e9_Plan.png')).toBe('caf\u00e9_plan.png');
    expect(normalizeRasterBasename('  folder\\sub/Floor_01.JPG  ')).toBe('floor_01.jpg');
    expect(normalizeRasterBasename('   ')).toBe('');
  });

  it('uploads drawing with companion images, uploads stage-2 companion images, fetches tiles/search/raster with Bearer auth', async () => {
    const requests: Array<{
      method: string;
      url: string;
      auth: string | null;
      partNames?: string[];
    }> = [];

    let tileCalls = 0;
    const mockFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      const method = init?.method ?? 'GET';
      const hdrs = new Headers(init?.headers);
      const auth = hdrs.get('Authorization');

      if (method === 'POST' && url.endsWith('/api/v1/drawings')) {
        const form = init?.body as FormData;
        const partNames: string[] = [];
        form.forEach((val, key) => {
          const fname = val instanceof File ? val.name : '';
          partNames.push(`${key}:${fname}`);
        });
        requests.push({ method, url, auth, partNames });
        return new Response(
          JSON.stringify({
            docId: 'd1',
            title: 'plan.dxf',
            revId: 'r1',
            revNo: 1,
            sourceSha256: 'abc',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1,
            layouts: [],
            missingImages: ['missing.png'],
            rasterBindings: { 'site.png': '0123456789abcdef' },
          }),
          { status: 201, headers: { 'Content-Type': 'application/json' } },
        );
      }

      if (method === 'POST' && url.endsWith('/api/v1/drawings/d1/images')) {
        const form = init?.body as FormData;
        const partNames: string[] = [];
        form.forEach((val, key) => {
          const fname = val instanceof File ? val.name : '';
          partNames.push(`${key}:${fname}`);
        });
        requests.push({ method, url, auth, partNames });
        return new Response(
          JSON.stringify({
            docId: 'd1',
            title: 'plan.dxf',
            revId: 'r1',
            revNo: 1,
            sourceSha256: 'abc',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1,
            layouts: [],
            missingImages: [],
            rasterBindings: {
              'site.png': '0123456789abcdef',
              'missing.png': 'fedcba9876543210',
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }

      if (method === 'GET' && url.endsWith('/api/v1/drawings/d1/layouts/l1/tiles')) {
        requests.push({ method, url, auth });
        return new Response(
          JSON.stringify({
            docId: 'd1',
            layoutId: 'l1',
            xcfMode: 1,
            conversionState: 'ready',
            layoutGeneration: 1,
            searchState: 'ready',
            searchEtag: 'aaaa',
            searchUrl: '/api/v1/drawings/d1/layouts/l1/search.xcf',
            tileCount: 1,
            tiles: [
              {
                tileId: 0,
                hilbertCode: 0,
                bboxRte: [0, 0, 10, 10],
                primCount: 5,
                xcfRawLen: 128,
                xcfStoredLen: 64,
                etagXxh3: '0000000000000001',
                state: 'ready',
                xcfUrl: '/api/v1/drawings/d1/layouts/l1/tiles/0/xcf',
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }

      if (method === 'GET' && url.endsWith('/tiles/0/xcf')) {
        tileCalls += 1;
        requests.push({ method, url, auth });
        if (tileCalls === 1) {
          return new Response(JSON.stringify({ status: 'building' }), {
            status: 202,
            headers: { 'Retry-After': '0.005', 'Cache-Control': 'no-store' },
          });
        }
        return new Response(new Uint8Array([0x58, 0x43, 0x46, 0x31]), { status: 200 });
      }

      if (method === 'GET' && url.endsWith('/search.xcf')) {
        requests.push({ method, url, auth });
        return new Response(new Uint8Array([0x58, 0x43, 0x46, 0x31]), { status: 200 });
      }

      if (method === 'GET' && url.endsWith('/api/v1/drawings/d1/images/0123456789abcdef')) {
        requests.push({ method, url, auth });
        return new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { 'Content-Type': 'image/png' },
        });
      }

      return new Response('Not Found', { status: 404 });
    };

    const client = new XCadClient({
      baseUrl: 'https://cad.local',
      authToken: 'tok-xyz',
      fetchImpl: mockFetch,
    });

    const detail1 = await client.uploadDrawingWithAssets(
      new Blob(['dxf']),
      'plan.dxf',
      [{ file: new Blob(['png']), filename: 'site.png' }],
    );
    expect(detail1.missingImages).toEqual(['missing.png']);
    expect(detail1.rasterBindings).toEqual({ 'site.png': '0123456789abcdef' });

    const detail2 = await client.uploadCompanionImages('d1', [
      { file: new Blob(['png2']), filename: 'missing.png' },
    ]);
    expect(detail2.missingImages).toEqual([]);
    expect(detail2.rasterBindings?.['missing.png']).toBe('fedcba9876543210');

    const manifest = await client.getLayoutTiles('d1', 'l1');
    expect(manifest.tileCount).toBe(1);
    expect(manifest.tiles[0]!.tileId).toBe(0);

    const tileBuf = await client.fetchTileXcf('/api/v1/drawings/d1/layouts/l1/tiles/0/xcf');
    expect(tileBuf.byteLength).toBe(4);
    expect(tileCalls).toBe(2);

    const searchBuf = await client.fetchSearchXcf('/api/v1/drawings/d1/layouts/l1/search.xcf');
    expect(searchBuf.byteLength).toBe(4);

    const imgBlob = await client.fetchRasterImageBlob('d1', '0123456789abcdef');
    expect(imgBlob.size).toBe(4);

    // Every single same-origin request must carry the Authorization Bearer token.
    for (const r of requests) {
      expect(r.auth).toBe('Bearer tok-xyz');
    }

    // AbortSignal must abort fetchTileXcf cleanly.
    const ac = new AbortController();
    ac.abort();
    await expect(
      client.fetchTileXcf('/api/v1/drawings/d1/layouts/l1/tiles/0/xcf', ac.signal),
    ).rejects.toThrow();

    client.dispose();
  });
});
