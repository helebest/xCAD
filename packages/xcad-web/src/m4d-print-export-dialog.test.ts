import { mount, flushPromises } from '@vue/test-utils';
import { CadCamera, XCadClient, type EvaluatedMeasurement } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import PrintExportDialog, {
  type PrintExportPreviewResult,
  type PrintExportRequest,
} from './components/PrintExportDialog.vue';
import { drawMeasurementOverlay } from './measure-overlay';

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
      fetchImpl: async (input, init) => {
        const stub = handleStubDrawingFetch(input, init);
        if (stub) return stub;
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
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    await openStubDrawingInApp(wrapper);

    // 1. Left rail has 8 tools and 导出打印 is in the topbar right; watermark canvas is mounted.
    const railButtons = wrapper.findAll('[data-testid="left-tool-rail"] button');
    expect(railButtons).toHaveLength(8);
    expect(wrapper.find('[data-testid="btn-export-print"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="watermark-overlay-canvas"]').exists()).toBe(true);

    // 2. DisplaySettingsDialog locks the B-17 watermark switch ON when session.watermarkEnforced=true.
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="watermark-enforced-badge"]').exists()).toBe(true);
    const wmSwitch = wrapper.get('[data-testid="toggle-watermark"]');
    expect((wmSwitch.element as HTMLInputElement).disabled).toBe(true);
    expect((wmSwitch.element as HTMLInputElement).checked).toBe(true);

    // Close non-blocking DisplaySettingsPanel, open native modal ClearMeasurementsConfirmDialog to verify Ctrl+P modal guard.
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

    const clearDlgEl = wrapper.get('[data-testid="clear-measurements-dialog"]').element as HTMLDialogElement;
    clearDlgEl.setAttribute('open', '');
    await flushPromises();

    // While another modal dialog (ClearMeasurementsConfirmDialog) is open, Ctrl+P must NOT hijack or preventDefault.
    const modalCtrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
    window.dispatchEvent(modalCtrlP);
    await flushPromises();
    expect(modalCtrlP.defaultPrevented).toBe(false);

    // Close ClearMeasurementsConfirmDialog before triggering Ctrl+P.
    clearDlgEl.removeAttribute('open');
    await flushPromises();

    // 3. Ctrl+P opens PrintExportDialog directly and uses scrollable container (never clips footer).
    const ctrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
    window.dispatchEvent(ctrlP);
    await flushPromises();
    expect(ctrlP.defaultPrevented).toBe(true);
    const printDlg = wrapper.get('[data-testid="print-export-dialog"]');
    expect(printDlg.classes().join(' ')).toContain('overflow-y-auto');

    // 4. Close PrintExportDialog and verify Ctrl+P does NOT hijack editable input.
    await printDlg.trigger('close');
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

  it('drawMeasurementOverlay honors dprOverride=1, paperLight=true, and draws Canvas 2D value+unit callout pills', () => {
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 100], 0.1);

    const drawnTexts: string[] = [];
    const strokeStyles: string[] = [];
    const fakeCtx = {
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      clearRect: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      arc: vi.fn(),
      rect: vi.fn(),
      roundRect: vi.fn(),
      stroke: vi.fn(() => strokeStyles.push(String(fakeCtx.strokeStyle))),
      fill: vi.fn(),
      setLineDash: vi.fn(),
      measureText: vi.fn((txt: string) => ({ width: txt.length * 8 })),
      fillText: vi.fn((txt: string) => drawnTexts.push(txt)),
      lineJoin: 'round',
      lineCap: 'round',
      lineWidth: 1,
      strokeStyle: '',
      fillStyle: '',
      globalAlpha: 1,
      font: '',
      textAlign: 'center',
      textBaseline: 'middle',
    };
    const fakeCanvas = {
      width: 0,
      height: 0,
      getContext: () => fakeCtx,
    } as unknown as HTMLCanvasElement;

    const item: EvaluatedMeasurement = {
      record: {
        id: 'm-1',
        sessionKey: 'doc-1::Model',
        kind: 'length',
        space: {
          kind: 'model',
          spaceCode: -1,
          viewportId: null,
          viewportScale: 1,
          linearScale: 1,
          isTilted3dProjection: false,
        },
        spaceKey: 'model',
        p0Rte: [10, 10],
        p1Rte: [60, 10],
        p0True: [10, 10],
        p1True: [60, 10],
        rawLength: 50,
        rawDx: 50,
        rawDy: 0,
        angleDeg: 0,
        calloutOffsetPx: [0, 0],
        createdAtMs: 1,
      },
      unit: 'mm',
      areaUnit: 'mm²',
      precision: 2,
      calibrationFactor: 1,
      sourceMmPerUnit: 1,
      primaryValue: 50,
      primaryFormatted: '50.00 mm',
      primaryLines: ['50.00 mm'],
      secondaryFormatted: 'ΔX 50.00 mm · ΔY 0.00 mm · 角度 0.00°',
      secondaryLines: ['ΔX 50.00 mm', 'ΔY 0.00 mm', '角度 0.00°'],
      spaceBadge: 'Model',
      spaceScaleBadge: '模型空间 · 1:1',
      isTilted3dProjection: false,
      values: { length: 50 },
    };

    const count = drawMeasurementOverlay(fakeCanvas, cam, [item], null, null, undefined, {
      dprOverride: 1,
      paperLight: true,
      monochrome: false,
      drawCalloutLabels: true,
    });
    expect(count).toBe(1);
    expect(fakeCanvas.width).toBe(800);
    expect(fakeCanvas.height).toBe(600);
    expect(drawnTexts).toContain('M1 50.00 mm');
    // Color light-paper export MUST preserve semantic stroke color rather than forcing black!
    expect(strokeStyles).not.toContain('black');

    // Off-viewport measurement MUST be culled instead of piling along the border!
    const lengthRecord = item.record;
    if (lengthRecord.kind !== 'length') throw new Error('expected length record');
    const offscreenItem: EvaluatedMeasurement = {
      ...item,
      record: {
        ...lengthRecord,
        id: 'm-offscreen',
        p0Rte: [5000, 5000],
        p1Rte: [5050, 5000],
      },
      primaryFormatted: '999.00 mm',
      primaryLines: ['999.00 mm'],
    };
    drawnTexts.length = 0;
    strokeStyles.length = 0;
    drawMeasurementOverlay(fakeCanvas, cam, [item, offscreenItem], null, null, undefined, {
      dprOverride: 1,
      paperLight: true,
      monochrome: true,
      drawCalloutLabels: true,
    });
    expect(drawnTexts).toContain('M1 50.00 mm');
    expect(drawnTexts).not.toContain('M2 999.00 mm');
    expect(strokeStyles).toContain('black');
  });

  it('PrintExportDialog preserves manual watermark toggle across doc/layout changes and renders decode error visibly', async () => {
    const capturePreview = vi.fn(
      async (req: PrintExportRequest): Promise<PrintExportPreviewResult> => ({
        width: 800,
        height: 600,
        dataUrl: MOCK_DATA_URL,
        blob: new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' }),
        watermarkApplied: req.includeWatermark,
      }),
    );

    const wrapper = mount(PrintExportDialog, {
      props: {
        open: true,
        docId: 'doc-1',
        revId: 'rev-1',
        docTitle: 'Plan.dwg',
        layoutName: 'Model',
        watermarkEnabled: false,
        watermarkEnforced: false,
        capturePreview,
      },
      attachTo: document.body,
    });
    await flushPromises();

    // User manually turns watermark ON inside open dialog
    const wmSwitch = wrapper.get('[data-testid="toggle-print-watermark"]');
    await wmSwitch.setValue(true);
    await flushPromises();
    expect((wmSwitch.element as HTMLInputElement).checked).toBe(true);

    // Changing layoutName while dialog stays open refreshes preview WITHOUT overwriting user's watermark toggle!
    await wrapper.setProps({ layoutName: 'Layout1' });
    await flushPromises();
    expect((wmSwitch.element as HTMLInputElement).checked).toBe(true);

    // Simulate image decode failure during print -> error banner renders visibly even though preview is non-null!
    const origDecode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = vi.fn().mockRejectedValue(new Error('corrupt image'));
    await wrapper.get('[data-testid="btn-trigger-print"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="print-preview-error"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="print-preview-error"]').text()).toContain('解码失败');

    HTMLImageElement.prototype.decode = origDecode;
    wrapper.unmount();
  });
});
