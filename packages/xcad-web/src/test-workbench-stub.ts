import type { VueWrapper } from '@vue/test-utils';
import type { DrawingDetailDto } from '@xcad/sdk';
import { expect, vi } from 'vitest';

export function makeStubDrawingDetail(
  docId = 'stub-doc-1',
  title = 'stub-sheet.dxf',
): DrawingDetailDto {
  return {
    docId,
    title,
    revId: `rev-${docId}`,
    revNo: 1,
    sourceSha256: `sha-${docId}`,
    sourceFormat: 'dxf',
    status: 'ready',
    createdAtMs: 1_700_000_000_000,
    layouts: [
      {
        layoutId: `lay-${docId}-model`,
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 16,
        xcfRawLen: 64,
        xcfStoredLen: 64,
        etag: `etag-${docId}`,
        xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-${docId}-model/xcf`,
      },
    ],
  };
}

export function handleStubDrawingFetch(
  input: RequestInfo | URL,
  init?: RequestInit,
  docId = 'stub-doc-1',
  title = 'stub-sheet.dxf',
): Response | null {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
  const method = (init?.method ?? 'GET').toUpperCase();
  if (url.endsWith('/api/v1/drawings') && method === 'POST') {
    return new Response(JSON.stringify(makeStubDrawingDetail(docId, title)), {
      status: 201,
      headers: { 'Content-Type': 'application/json' },
    });
  }
  if (url.includes('/xcf')) {
    return new Response(new Uint8Array(64), { status: 200 });
  }
  if (url.includes('/annotations') || url.includes('/bookmarks') || url.includes('/revisions')) {
    return new Response(JSON.stringify([]), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  }
  return null;
}

export async function openStubDrawingInApp(
  wrapper: VueWrapper,
  filename = 'stub-sheet.dxf',
): Promise<void> {
  const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
  Object.defineProperty(inputEl, 'files', {
    value: [new File(['0\nSECTION\n0\nEOF\n'], filename, { type: 'application/dxf' })],
    configurable: true,
  });
  await wrapper.get('[data-testid="file-input"]').trigger('change');
  await vi.waitFor(() => {
    expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(true);
  });
}
