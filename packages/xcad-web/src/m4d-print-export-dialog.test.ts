import { mount, flushPromises } from '@vue/test-utils';
import { XCadClient } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import PrintExportDialog, {
  type PrintExportPreviewResult,
  type PrintExportRequest,
} from './components/PrintExportDialog.vue';

const MOCK_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2f0AAAAASUVORK5CYII=';

describe('PrintExportDialog.vue (O-02 / O-04 / B-17)', () => {
  it('opens native <dialog>, captures live preview, switches scope/plotStyle/plottable, and locks enforced watermark', async () => {
    const requests: PrintExportRequest[] = [];
    const capturePreview = vi.fn(
      async (req: PrintExportRequest): Promise<PrintExportPreviewResult> => {
        requests.push({ ...req });
        return {
          width: req.maxDimension,
          height: Math.round(req.maxDimension * 0.75),
          dataUrl: MOCK_DATA_URL,
          blob: new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' }),
          watermarkApplied: req.includeWatermark,
        };
      },
    );

    const wrapper = mount(PrintExportDialog, {
      props: {
        open: true,
        docTitle: 'A-101 平面图.dwg',
        layoutName: 'Model',
        watermarkEnabled: false,
        watermarkEnforced: true,
        capturePreview,
      },
    });
    await flushPromises();

    // Native <dialog> hygiene: no redundant role="dialog" or aria-modal.
    const dialogEl = wrapper.find('[data-testid="print-export-dialog"]');
    expect(dialogEl.exists()).toBe(true);
    expect(dialogEl.element.tagName).toBe('DIALOG');
    expect(dialogEl.attributes('role')).toBeUndefined();
    expect(dialogEl.attributes('aria-modal')).toBeUndefined();

    // Initial live preview rendered & watermark strictly locked ON when watermarkEnforced=true.
    expect(capturePreview).toHaveBeenCalledTimes(1);
    expect(requests[0]!.scope).toBe('current');
    expect(requests[0]!.plotStyle).toBe('color');
    expect(requests[0]!.plottableOnly).toBe(true);
    expect(requests[0]!.includeWatermark).toBe(true);
    expect(wrapper.find('[data-testid="print-preview-image"]').attributes('src')).toBe(MOCK_DATA_URL);
    expect(wrapper.find('[data-testid="print-watermark-enforced-note"]').exists()).toBe(true);
    const wmSwitch = wrapper.find('[data-testid="toggle-print-watermark"]');
    expect(wmSwitch.attributes('disabled')).toBeDefined();

    // Switch plot style to monochrome CAD plot style -> triggers fresh capture.
    await wrapper.find('[data-testid="print-style-monochrome"]').trigger('click');
    await flushPromises();
    expect(requests[requests.length - 1]!.plotStyle).toBe('monochrome');

    // Switch scope to extents -> triggers fresh capture.
    await wrapper.find('[data-testid="print-scope-extents"]').trigger('click');
    await flushPromises();
    expect(requests[requests.length - 1]!.scope).toBe('extents');

    // Switch scope to window -> displays crop picker button and emits requestWindowCrop on click.
    await wrapper.find('[data-testid="print-scope-window"]').trigger('click');
    await flushPromises();
    const pickBtn = wrapper.find('[data-testid="btn-pick-print-window"]');
    expect(pickBtn.exists()).toBe(true);
    await pickBtn.trigger('click');
    expect(wrapper.emitted('requestWindowCrop')).toHaveLength(1);

    wrapper.unmount();
  });

  it('downloads PNG and prints via hidden same-origin iframe with @page { margin: 8mm; }', async () => {
    const capturePreview = vi.fn(
      async (req: PrintExportRequest): Promise<PrintExportPreviewResult> => ({
        width: 1600,
        height: 1200,
        dataUrl: MOCK_DATA_URL,
        blob: new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' }),
        watermarkApplied: req.includeWatermark,
      }),
    );

    const printedDocs: string[] = [];
    const onPrintTrigger = vi.fn((win: Window) => {
      printedDocs.push(win.document.documentElement.outerHTML);
    });

    const createObjUrlSpy = vi
      .spyOn(URL, 'createObjectURL')
      .mockReturnValue('blob:xcad-test-print-png');
    const revokeObjUrlSpy = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
    const anchorClickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation(() => {});

    const wrapper = mount(PrintExportDialog, {
      props: {
        open: true,
        docTitle: 'Structure-V2.dwg',
        layoutName: 'Layout1',
        watermarkEnabled: false,
        watermarkEnforced: false,
        capturePreview,
        onPrintTrigger,
      },
      attachTo: document.body,
    });
    await flushPromises();

    // 1. Download PNG
    await wrapper.find('[data-testid="btn-download-png"]').trigger('click');
    await flushPromises();
    expect(anchorClickSpy).toHaveBeenCalledTimes(1);
    const exportedEvents = wrapper.emitted('exported');
    expect(exportedEvents).toHaveLength(1);
    expect((exportedEvents![0]![0] as { action: string }).action).toBe('download');

    // 2. Hidden same-origin print iframe (`@page { margin: 8mm; }`)
    await wrapper.find('[data-testid="btn-trigger-print"]').trigger('click');
    await new Promise((resolve) => setTimeout(resolve, 80));
    await flushPromises();
    expect(onPrintTrigger).toHaveBeenCalledTimes(1);
    expect(printedDocs[0]).toContain('@page');
    expect(printedDocs[0]).toContain('margin: 8mm');
    expect(printedDocs[0]).toContain(MOCK_DATA_URL);
    expect(wrapper.emitted('exported')).toHaveLength(2);
    expect((wrapper.emitted('exported')![1]![0] as { action: string }).action).toBe('print');

    wrapper.unmount();
    createObjUrlSpy.mockRestore();
    revokeObjUrlSpy.mockRestore();
    anchorClickSpy.mockRestore();
  });
});

describe('App.vue M4d Workbench Integration (8-item rail, Ctrl+P, enforced watermark, embed bridge)', () => {
  function createStubClient(opts?: { watermarkEnforced?: boolean; embedAllowedOrigins?: string[] }) {
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'open',
              watermarkEnforced: opts?.watermarkEnforced ?? false,
              embedAllowedOrigins: opts?.embedAllowedOrigins ?? [],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          return new Response(
            JSON.stringify({
              authMode: 'open',
              user: { sub: 'u-m4d', displayName: '张审图', role: 'reviewer' },
              watermarkEnforced: opts?.watermarkEnforced ?? false,
              embedAllowedOrigins: opts?.embedAllowedOrigins ?? [],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response('[]', {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });
    return { client };
  }

  it('mounts tool-export-print first in 8-item rail, opens PrintExportDialog on Ctrl+P (guarded in inputs), and locks enforced watermark in DisplaySettingsDialog', async () => {
    const { client } = createStubClient({ watermarkEnforced: true });
    const wrapper = mount(App, { props: { client }, attachTo: document.body });
    await flushPromises();

    // 1. Left rail has 8 tools with tool-export-print first; watermark canvas is mounted.
    const railButtons = wrapper.findAll('[data-testid="left-tool-rail"] button');
    expect(railButtons).toHaveLength(8);
    expect(railButtons[0]!.attributes('data-testid')).toBe('tool-export-print');
    expect(wrapper.find('[data-testid="watermark-overlay-canvas"]').exists()).toBe(true);

    // 2. DisplaySettingsDialog locks the B-17 watermark switch ON when session.watermarkEnforced=true.
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="watermark-enforced-badge"]').exists()).toBe(true);
    const wmSwitch = wrapper.get('[data-testid="toggle-watermark"]');
    expect((wmSwitch.element as HTMLInputElement).disabled).toBe(true);
    expect((wmSwitch.element as HTMLInputElement).checked).toBe(true);

    // Close DisplaySettingsDialog before triggering Ctrl+P.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await flushPromises();

    // 3. Ctrl+P opens PrintExportDialog directly.
    const ctrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
    window.dispatchEvent(ctrlP);
    await flushPromises();
    expect(ctrlP.defaultPrevented).toBe(true);
    expect(wrapper.find('[data-testid="print-export-dialog"]').exists()).toBe(true);

    // 4. Close PrintExportDialog via Escape and verify Ctrl+P does NOT hijack editable input.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await flushPromises();
    const input = document.createElement('input');
    document.body.appendChild(input);
    input.focus();
    const inputCtrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
    input.dispatchEvent(inputCtrlP);
    await flushPromises();
    expect(inputCtrlP.defaultPrevented).toBe(false);
    input.remove();

    wrapper.unmount();
  });
});
