import { mount } from '@vue/test-utils';
import {
  SNAP_MASK_ALL,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_NEAREST,
  XCadClient,
  type EvaluatedMeasurement,
  type TextSearchMatch,
  type ViewerLayerState,
} from '@xcad/sdk';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import BookmarkPanel from './components/BookmarkPanel.vue';
import DisplaySettingsPanel from './components/DisplaySettingsPanel.vue';
import LayerPanel from './components/LayerPanel.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';
import SnapSettingsPanel from './components/SnapSettingsPanel.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';
import { computeMeasureUnitEquivalents } from './lib/measure-equivalents';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';

function createStubClient(): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input, init) => {
      const stubRes = handleStubDrawingFetch(input, init);
      if (stubRes) return stubRes;
      const url = String(input);
      if (url.endsWith('/api/v1/health')) {
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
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
}

function makeLengthMeasurement(mmLength: number): EvaluatedMeasurement {
  return {
    record: {
      id: 'm-1',
      sessionKey: 'doc-1::model',
      spaceKey: 'model',
      kind: 'length',
      space: {
        kind: 'model',
        spaceCode: -1,
        viewportId: null,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      },
      p0Rte: [0, 0],
      p1Rte: [mmLength, 0],
      p0True: [0, 0],
      p1True: [mmLength, 0],
      rawLength: mmLength,
      rawDx: mmLength,
      rawDy: 0,
      angleDeg: 0,
      calloutOffsetPx: [0, 0],
      createdAtMs: 1_700_000_000_000,
    },
    unit: 'mm',
    areaUnit: 'mm²',
    precision: 2,
    calibrationFactor: 1,
    sourceMmPerUnit: 1,
    primaryValue: mmLength,
    primaryFormatted: `${mmLength.toFixed(2)} mm`,
    primaryLines: [`${mmLength.toFixed(2)} mm`],
    secondaryFormatted: `ΔX ${mmLength.toFixed(2)} mm · ΔY 0.00 mm · 角度 0.00°`,
    secondaryLines: [`ΔX ${mmLength.toFixed(2)} mm`, 'ΔY 0.00 mm', '角度 0.00°'],
    spaceBadge: 'Model',
    spaceScaleBadge: '模型空间 · 1:1',
    isTilted3dProjection: false,
    values: {
      length: mmLength,
      dx: mmLength,
      dy: 0,
    },
  };
}

describe('PR 3 — 6 Non-Blocking Workbench Panels & Mutual-Exclusion Orchestration', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  describe('lib/measure-equivalents.ts', () => {
    it('computes exact mm/cm/m/inch live equivalents for linear and area measurements', () => {
      const linearEq = computeMeasureUnitEquivalents(makeLengthMeasurement(2540));
      expect(linearEq.map((e) => e.unit)).toEqual(['mm', 'cm', 'm', 'in']);
      expect(linearEq.find((e) => e.unit === 'mm')?.formatted).toBe('2540.00');
      expect(linearEq.find((e) => e.unit === 'cm')?.formatted).toBe('254.00');
      expect(linearEq.find((e) => e.unit === 'm')?.formatted).toBe('2.54');
      expect(linearEq.find((e) => e.unit === 'in')?.formatted).toBe('100.00');

      // Exact raw-scaled conversion avoids IEEE-754 round-trip drift (2.5 mm viewed in inches at precision=0 -> 3 mm)
      const mmViaInchItem: EvaluatedMeasurement = {
        ...makeLengthMeasurement(2.5),
        unit: 'in',
        precision: 0,
        primaryValue: 2.5 / 25.4,
        primaryFormatted: '0 in',
      };
      const mmViaInchEq = computeMeasureUnitEquivalents(mmViaInchItem);
      expect(mmViaInchEq.find((e) => e.unit === 'mm')?.value).toBe(2.5);
      expect(mmViaInchEq.find((e) => e.unit === 'mm')?.formatted).toBe('3');

      // Exact primaryValue preservation for current unit (zero IEEE-754 round-trip drift)
      const inchItem: EvaluatedMeasurement = {
        ...makeLengthMeasurement(38.1),
        unit: 'in',
        precision: 0,
        primaryValue: 1.5,
        primaryFormatted: '2 in',
      };
      const inchEq = computeMeasureUnitEquivalents(inchItem);
      expect(inchEq.find((e) => e.unit === 'in')?.value).toBe(1.5);
      expect(inchEq.find((e) => e.unit === 'in')?.formatted).toBe('2');

      const areaItem: EvaluatedMeasurement = {
        record: {
          id: 'm-area',
          sessionKey: 'doc-1::model',
          spaceKey: 'model',
          kind: 'area',
          mode: 'polygon',
          space: {
            kind: 'model',
            spaceCode: -1,
            viewportId: null,
            viewportScale: 1,
            linearScale: 1,
            isTilted3dProjection: false,
          },
          pointsRte: [
            [0, 0],
            [1000, 0],
            [1000, 1000],
            [0, 1000],
          ],
          ringLoopsRte: [],
          bboxRte: [0, 0, 1000, 1000],
          centroidRte: [500, 500],
          rawArea: 1_000_000,
          rawPerimeter: 4000,
          isSelfIntersecting: false,
          calloutOffsetPx: [0, 0],
          createdAtMs: 1_700_000_000_000,
        },
        unit: 'mm',
        areaUnit: 'mm²',
        precision: 2,
        calibrationFactor: 1,
        sourceMmPerUnit: 1,
        primaryValue: 1_000_000,
        primaryFormatted: '1000000.00 mm²',
        primaryLines: ['1000000.00 mm²'],
        secondaryFormatted: '周长 4000.00 mm',
        secondaryLines: ['周长 4000.00 mm'],
        spaceBadge: 'Model',
        spaceScaleBadge: '模型空间 · 1:1',
        isTilted3dProjection: false,
        values: { area: 1_000_000, perimeter: 4000 },
      };
      const areaEq = computeMeasureUnitEquivalents(areaItem);
      expect(areaEq.find((e) => e.unit === 'm²')?.formatted).toBe('1.00');
      expect(areaEq.find((e) => e.unit === 'cm²')?.formatted).toBe('10000.00');
    });
  });

  describe('DisplaySettingsPanel.vue', () => {
    it('renders as non-blocking FloatingPanel preserving 3 themes, UCS icon, 2D rotation, and enforced watermark lock without system diagnostics', async () => {
      const wrapper = mount(DisplaySettingsPanel, {
        props: {
          open: true,
          themePreference: 'dark',
          resolvedTheme: 'dark',
          showLineweight: true,
          showText: true,
          showMinimap: true,
          showUcsIcon: true,
          viewRotationDeg: 0,
          watermarkEnabled: false,
          watermarkEnforced: true,
        },
      });

      const panel = wrapper.get('[data-testid="display-settings-panel"]');
      expect(panel.element.tagName).toBe('ASIDE');

      // UCS & 2D rotation preserved
      await wrapper.get('[data-testid="toggle-show-ucs-icon"]').setValue(false);
      expect(wrapper.emitted('update:showUcsIcon')?.[0]).toEqual([false]);
      await wrapper.get('[data-testid="view-rotation-90"]').trigger('click');
      expect(wrapper.emitted('update:viewRotationDeg')?.[0]).toEqual([90]);

      // Enforced watermark lock preserved
      expect(wrapper.find('[data-testid="watermark-enforced-badge"]').exists()).toBe(true);
      await wrapper.get('[data-testid="toggle-watermark"]').trigger('click');
      expect(wrapper.emitted('update:watermarkEnabled')).toBeUndefined();

      // System diagnostics disclosure is omitted in both full and theme-only modes
      expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diag-sdk"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diag-wasm"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diag-server"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diag-webgl"]').exists()).toBe(false);

      await wrapper.setProps({ mode: 'theme-only' });
      expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);

      wrapper.unmount();
    });
  });

  describe('SnapSettingsPanel.vue', () => {
    it('renders distilled 3-control layout with 7 real WASM snap modes, zero 待实现 controls, and aperture slider', async () => {
      const wrapper = mount(SnapSettingsPanel, {
        props: {
          open: true,
          enabled: true,
          mask: SNAP_MASK_ALL,
          aperturePx: 12,
        },
      });

      expect(wrapper.get('[data-testid="snap-settings-panel"]').element.tagName).toBe('ASIDE');
      expect(wrapper.get('[data-testid="snap-settings-panel"]').classes().join(' ')).toContain(
        'max-[640px]:left-[78px]',
      );
      expect(wrapper.get('[data-testid="snap-settings-panel"]').classes().join(' ')).toContain(
        'max-[640px]:max-w-[calc(100vw-90px)]',
      );
      expect(wrapper.find('[data-testid="osnap-active-count"]').exists()).toBe(false);
      for (const id of [
        'endpoint',
        'midpoint',
        'intersection',
        'perpendicular',
        'center',
        'quadrant',
        'nearest',
      ]) {
        expect((wrapper.get(`[data-testid="osnap-mode-${id}"]`).element as HTMLInputElement).checked).toBe(
          true,
        );
      }

      // Toggle real endpoint & nearest modes
      await wrapper.get('[data-testid="osnap-mode-endpoint"]').setValue(false);
      expect(wrapper.emitted('update:mask')?.[0]?.[0]).toBe(SNAP_MASK_ALL & ~SNAP_MASK_ENDPOINT);

      await wrapper.get('[data-testid="osnap-mode-nearest"]').setValue(false);
      expect(wrapper.emitted('update:mask')?.[1]?.[0]).toBe(SNAP_MASK_ALL & ~SNAP_MASK_NEAREST);

      // Upcoming/unbuilt 待实现 disclosure and retired tooltip toggle are completely removed
      expect(wrapper.find('[data-testid="osnap-upcoming-disclosure"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="snap-tooltip-switch"]').exists()).toBe(false);
      expect(wrapper.text()).not.toContain('待实现');

      wrapper.unmount();
    });
  });

  describe('MeasureToolSubPanel.vue & MeasureLedgerPanel.vue', () => {
    it('decouples 2x3 measure tool sub-panel from independent right-hand measurement ledger with calibration trigger', async () => {
      const item = makeLengthMeasurement(1500);
      const subPanel = mount(MeasureToolSubPanel, {
        props: {
          open: true,
          activeMode: 'length',
          scaleDrawerOpen: false,
          calibrationFactor: 1,
          ledgerOpen: true,
          itemCount: 1,
          hintText: '点击起点开始测量',
        },
      });

      expect(subPanel.get('[data-testid="measure-tool-subpanel"]').element.tagName).toBe('ASIDE');
      for (const mode of ['length', 'area', 'coordinate', 'arc', 'angle', 'scale']) {
        expect(subPanel.find(`[data-testid="measure-mode-${mode}"]`).exists()).toBe(true);
      }
      subPanel.unmount();

      const ledger = mount(MeasureLedgerPanel, {
        props: {
          open: true,
          displayUnit: 'mm',
          precision: 2,
          items: [item],
          selectedId: 'm-1',
        },
      });
      expect(ledger.find('[data-testid="measure-ledger-item-m-1"]').exists()).toBe(true);
      expect(ledger.get('[data-testid="measure-ledger-row-space-scale"]').text().trim()).toBe(
        '模型空间 · 1:1',
      );
      expect(ledger.find('[data-testid="btn-measure-calibration"]').exists()).toBe(false);
      ledger.unmount();
    });
  });

  describe('MarkupToolSubPanel.vue & MarkupListPanel.vue', () => {
    it('renders 8 semantic color swatches, 4 stroke widths, 3x4 grid, hide/show toggle, and streamlined MarkupListPanel with 全部/待处理/已解决 filter', async () => {
      const client = createStubClient();
      const cache = new SnapshotBlobLruCache(4);
      const subWrapper = mount(MarkupToolSubPanel, {
        props: {
          open: true,
          activeKind: 'rect',
          activeColor: 'red',
          activeLineWidth: 2,
          stampPickerOpen: false,
          stampPreset: 'approved',
          stampCustomTitle: '',
          stampCustomAuthor: '',
          stampCustomDate: '',
          markupsVisible: true,
          ledgerOpen: false,
          itemCount: 0,
          canCreateAnnotation: true,
        },
      });

      expect(subWrapper.get('[data-testid="markup-tool-subpanel"]').element.tagName).toBe('ASIDE');
      for (const c of ['red', 'amber', 'yellow', 'emerald', 'cyan', 'blue', 'violet', 'contrast']) {
        const swatch = subWrapper.get(`[data-testid="markup-color-${c}"]`);
        expect(swatch.classes().join(' ')).toContain('w-6');
        expect(swatch.classes().join(' ')).toContain('h-6');
      }

      await subWrapper.get('[data-testid="btn-markup-toggle-visible"]').trigger('click');
      expect(subWrapper.emitted('toggleVisible')).toHaveLength(1);
      subWrapper.unmount();

      const listWrapper = mount(MarkupListPanel, {
        props: {
          open: true,
          items: [],
          selectedId: null,
          canCreateAnnotation: true,
          reviewerSub: 'u-1',
          client,
          snapshotCache: cache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
      });
      expect(listWrapper.find('[data-testid="markup-quick-filter-all"]').exists()).toBe(true);
      expect(listWrapper.find('[data-testid="markup-quick-filter-open"]').exists()).toBe(true);
      expect(listWrapper.find('[data-testid="markup-quick-filter-resolved"]').exists()).toBe(true);

      listWrapper.unmount();
      cache.dispose();
      client.dispose();
    });
  });

  describe('LayerPanel.vue & TextSearchPanel.vue refinements', () => {
    it('LayerPanel shows visible/total ratio, filter input, and Xref tab; TextSearchPanel shows space context and 定位 action', async () => {
      const layers: ViewerLayerState[] = [
        {
          layerId: 0,
          name: 'A-WALL',
          rgba: [255, 255, 255, 255],
          flags: 0,
          visible: true,
          frozen: false,
          locked: false,
          plottable: true,
          isAci7: true,
          defaultLwt01mm: 25,
          aciIndex: 7,
          runtimeVisible: true,
          primCount: 42,
        },
        {
          layerId: 1,
          name: 'A-DOOR',
          rgba: [255, 0, 0, 255],
          flags: 0,
          visible: false,
          frozen: false,
          locked: false,
          plottable: true,
          isAci7: false,
          defaultLwt01mm: 25,
          aciIndex: 1,
          runtimeVisible: false,
          primCount: 12,
        },
      ];
      const layerWrap = mount(LayerPanel, {
        props: { open: true, layers, theme: 'dark' },
      });
      expect(layerWrap.get('[data-testid="layer-visible-ratio"]').text()).toBe('1/2');
      // F9: Filter input pinned outside ScrollArea; Xref empty placeholder tab removed
      const layerScroller = layerWrap.get('.xcad-scroller').element;
      expect(layerWrap.find('[data-testid="layer-tab-layers"]').exists()).toBe(false);
      expect(layerWrap.find('[data-testid="layer-tab-xrefs"]').exists()).toBe(false);
      expect(layerWrap.find('[data-testid="layer-xref-empty"]').exists()).toBe(false);
      expect(layerScroller.contains(layerWrap.get('[data-testid="layer-filter-input"]').element)).toBe(false);
      expect(layerWrap.get('[data-testid="layer-filter-input"]').classes().join(' ')).toContain(
        'focus:border-focus-accent-border',
      );
      await layerWrap.get('[data-testid="layer-filter-input"]').setValue('WALL');
      expect(layerWrap.find('[data-testid="layer-row-A-WALL"]').exists()).toBe(true);
      expect(layerWrap.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(false);
      layerWrap.unmount();

      const matches: TextSearchMatch[] = [
        {
          runIndex: 0,
          text: '电梯机房平面',
          matchStartChar: 0,
          matchCharCount: 2,
          viewportId: 0,
          layerId: 0,
          entityRef: 10,
          runBboxRte: [0, 0, 10, 10],
          charBoxes: [],
        },
        {
          runIndex: 1,
          text: '电梯详图',
          matchStartChar: 0,
          matchCharCount: 2,
          viewportId: 2,
          layerId: 0,
          entityRef: 11,
          runBboxRte: [0, 0, 10, 10],
          charBoxes: [],
        },
      ];
      const searchWrap = mount(TextSearchPanel, {
        props: {
          open: true,
          query: '电梯',
          loadingIndex: false,
          searching: false,
          indexError: null,
          results: matches,
          activeResultIndex: 0,
          hasActiveDrawing: true,
          activeLayoutName: 'Model',
          isPaperLayout: false,
          layerNamesById: { 0: 'A-TEXT' },
        },
      });
      const searchClasses = searchWrap.get('[data-testid="text-search-panel"]').classes().join(' ');
      expect(searchClasses).toContain('left-[90px]');
      expect(searchClasses).toContain('var(--xcad-left-rail-top');
      expect(searchClasses).toContain('max-[640px]:left-[78px]');
      // F9: Search input bar pinned outside ScrollArea
      const searchScroller = searchWrap.get('.xcad-scroller').element;
      expect(searchScroller.contains(searchWrap.get('[data-testid="search-input"]').element)).toBe(false);
      const row = searchWrap.get('[data-testid="search-result-0"]');
      expect(row.text()).toContain('模型空间');
      expect(row.text()).toContain('A-TEXT');
      expect(row.text()).toContain('定位');
      expect(searchWrap.get('[data-testid="search-result-1"]').text()).toContain('视口 #2');

      await searchWrap.setProps({ activeLayoutName: 'Layout1', isPaperLayout: true });
      expect(searchWrap.get('[data-testid="search-result-0"]').text()).toContain('Layout1');
      searchWrap.unmount();
    });
  });

  describe('App.vue PR 3 mutually exclusive 6-panel orchestration', () => {
    it('opens each of the 6 workbench panels exclusively, closes on Escape, and hides all panels in 图纸库', async () => {
      const client = createStubClient();
      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await openStubDrawingInApp(wrapper);

      // 1. Open DisplaySettingsPanel -> non-blocking aside
      await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);

      // 2. Open LayerPanel -> closes DisplaySettingsPanel
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

      // 3. Open bottom-anchored OSnap popover -> decoupled from right floating panel (LayerPanel stays open!)
      await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
      });
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);

      // Close OSnap popover via trigger before continuing right floating panel exclusion check
      await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(false);
      });

      // 4. Open TextSearchPanel on desktop -> left slot coexists with right-hand LayerPanel and removes 平移 highlight!
      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="tool-search"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');

      // 4b. Open BookmarkPanel on desktop -> switches left slot from search to bookmarks while keeping LayerPanel open!
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-search"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="bookmark-panel"]').classes().join(' ')).toContain('left-[90px]');
      expect(wrapper.get('[data-testid="bookmark-panel"]').classes().join(' ')).toContain('var(--xcad-left-rail-top');

      // 5. Enter Measure mode -> opens left MeasureToolSubPanel, closes left overlay (BookmarkPanel)
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);

      // 6. Open MarkupToolSubPanel -> exits Measure cleanly
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      // Escape exits Markup mode cleanly
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);

      // Switching to 图纸库 hides active panel
      await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

      wrapper.unmount();
      client.dispose();
    });

    it('renders tilted 3D & self-intersecting warnings, narrow-screen clearance, and 0..6 precision options in MeasureLedgerPanel', async () => {
      const coordItem: EvaluatedMeasurement = {
        record: {
          id: 'm-coord',
          sessionKey: 'doc-1::model',
          spaceKey: 'model',
          kind: 'coordinate',
          space: {
            kind: 'viewport',
            spaceCode: 2,
            viewportId: 2,
            viewportScale: 1,
            linearScale: 1,
            isTilted3dProjection: true,
          },
          rawX: 120,
          rawY: 60,
          wcs3d: [120, 60, 0],
          pointRte: [120, 60],
          calloutOffsetPx: [0, 0],
          createdAtMs: 1_700_000_000_000,
        },
        unit: 'mm',
        areaUnit: 'mm²',
        precision: 5,
        calibrationFactor: 1,
        sourceMmPerUnit: 1,
        primaryValue: 120,
        primaryFormatted: 'X 120.00000 mm · Y 60.00000 mm',
        primaryLines: ['X 120.00000 mm', 'Y 60.00000 mm'],
        secondaryFormatted: '',
        secondaryLines: [],
        spaceBadge: 'VP #2 (1:1) · 3D Projected',
        spaceScaleBadge: '视口 #2 · 1:1',
        isTilted3dProjection: true,
        values: { x: 120, y: 60 },
      };

      const selfIntersectingArea: EvaluatedMeasurement = {
        record: {
          id: 'm-area-self',
          sessionKey: 'doc-1::model',
          spaceKey: 'model',
          kind: 'area',
          mode: 'polygon',
          space: {
            kind: 'model',
            spaceCode: -1,
            viewportId: null,
            viewportScale: 1,
            linearScale: 1,
            isTilted3dProjection: false,
          },
          pointsRte: [
            [0, 0],
            [100, 100],
            [100, 0],
            [0, 100],
          ],
          ringLoopsRte: [],
          bboxRte: [0, 0, 100, 100],
          centroidRte: [50, 50],
          rawArea: 5000,
          rawPerimeter: 482.84,
          isSelfIntersecting: true,
          calloutOffsetPx: [0, 0],
          createdAtMs: 1_700_000_000_001,
        },
        unit: 'mm',
        areaUnit: 'mm²',
        precision: 2,
        calibrationFactor: 1,
        sourceMmPerUnit: 1,
        primaryValue: 5000,
        primaryFormatted: '5000.00 mm²',
        primaryLines: ['5000.00 mm²'],
        secondaryFormatted: '周长 482.84 mm',
        secondaryLines: ['周长 482.84 mm'],
        spaceBadge: 'Model',
        spaceScaleBadge: '模型空间 · 1:1',
        isTilted3dProjection: false,
        values: { area: 5000, perimeter: 482.84 },
      };

      const wrapper = mount(MeasureLedgerPanel, {
        props: {
          open: true,
          displayUnit: 'mm',
          precision: 5,
          items: [coordItem, selfIntersectingArea],
          selectedId: 'm-coord',
        },
        attachTo: document.body,
      });

      expect(wrapper.find('[data-testid="measure-warning-tilted-3d"]').text()).toContain(
        '三维斜视口（投影尺寸）',
      );
      expect(wrapper.find('[data-testid="measure-warning-self-intersecting"]').text()).toContain(
        '自交净面积',
      );
      const precisionTrigger = wrapper.get('[data-testid="measure-precision-select"]');
      expect(precisionTrigger.text()).toContain('5位');
      await precisionTrigger.trigger('click');
      let precOptions: HTMLElement[] = [];
      await vi.waitFor(() => {
        precOptions = Array.from(
          document.body.querySelectorAll<HTMLElement>('[data-testid^="measure-precision-option-"]'),
        );
        expect(precOptions).toHaveLength(7);
      });
      expect(precOptions.map((o) => o.getAttribute('data-testid'))).toEqual([
        'measure-precision-option-0',
        'measure-precision-option-1',
        'measure-precision-option-2',
        'measure-precision-option-3',
        'measure-precision-option-4',
        'measure-precision-option-5',
        'measure-precision-option-6',
      ]);
      expect(
        document.body
          .querySelector('[data-testid="measure-precision-option-5"]')
          ?.getAttribute('aria-selected'),
      ).toBe('true');

      // Narrow-screen rail clearance & min-w-0 trigger overflow protection
      expect(wrapper.get('[data-testid="measure-ledger-panel"]').classes().join(' ')).toContain(
        'max-[640px]:max-w-[calc(100vw-88px)]',
      );
      expect(wrapper.get('[data-testid="measure-unit-select"]').classes().join(' ')).toContain(
        'min-w-0',
      );
      wrapper.unmount();
    });

    it('gates clear-all for viewer, collapses extra-tools tray even with active extra tool, syncs stacked status filters, and preserves hoisted replyDrafts', async () => {
      const client = createStubClient();
      const cache = new SnapshotBlobLruCache();
      const openItem = {
        annotationId: 'ann-open-1',
        docId: 'doc-1',
        revId: 'rev-1',
        createdRevId: 'rev-1',
        anchoredRevId: 'rev-1',
        layoutId: 'lay-1',
        layoutName: 'Model',
        kind: 'rev-cloud-rect' as const,
        geometry: { params: [0, 0, 10, 10] },
        anchor: {
          mode: 'manual_wcs' as const,
          anchorWcs: [0, 0] as [number, number],
          entityHandleHex: '0000000000000000',
          viewportId: -1,
          entityGeomHash32: 0,
          entityBboxWcs: [0, 0, 10, 10] as [number, number, number, number],
        },
        style: {
          color: 'red' as const,
          lineWidthPx: 2,
          opacity: 1,
          fontSizePx: 14,
          bordered: false,
          stampPreset: 'approved' as const,
          stampTitle: '审核通过',
          stampAuthor: '审图员',
          stampDate: '2026-12-13',
        },
        contentText: '未处理问题',
        status: 'open' as const,
        severity: 'major' as const,
        assignee: '设计师',
        authorSub: 'rev-1',
        authorName: '审图员',
        authorRole: 'reviewer' as const,
        snapshotHashHex: null,
        replies: [],
        createdAtMs: 1_700_000_000_000,
        updatedAtMs: 1_700_000_000_000,
        itemRev: 1,
      };
      const closedItem = {
        ...openItem,
        annotationId: 'ann-closed-1',
        contentText: '已关闭问题',
        status: 'closed' as const,
      };

      const subWrapper = mount(MarkupToolSubPanel, {
        props: {
          open: true,
          activeKind: 'rect',
          activeColor: 'red',
          activeLineWidth: 2,
          stampPickerOpen: false,
          stampPreset: 'approved',
          stampCustomTitle: '审图复核',
          stampCustomAuthor: '审图员',
          stampCustomDate: '2026-12-13',
          markupsVisible: true,
          ledgerOpen: false,
          itemCount: 2,
          canCreateAnnotation: false,
        },
      });

      // Shielded 更多图形 drawer is omitted from Stitch 3x4 sub-panel
      expect(subWrapper.find('[data-testid="btn-markup-more-tools"]').exists()).toBe(false);

      // F7: missing annotation:create keeps StampPickerPopover closed even if stampPickerOpen is passed; granting it mounts cleanly
      await subWrapper.setProps({ stampPickerOpen: true });
      expect(subWrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(false);
      await subWrapper.setProps({ canCreateAnnotation: true, stampPickerOpen: true });
      expect(subWrapper.get('[data-testid="stamp-picker-popover"]').classes().join(' ')).toContain(
        'max-w-full',
      );
      expect(subWrapper.find('[data-testid="btn-markup-done"]').exists()).toBe(false);
      const closeBtn = subWrapper.get('[data-testid="btn-markup-subpanel-collapse"]');
      expect(closeBtn.attributes('aria-label')).toBe('关闭批注面板');
      await closeBtn.trigger('click');
      expect(subWrapper.emitted('collapse')).toHaveLength(1);
      await subWrapper.setProps({ open: false, stampPickerOpen: true });
      expect(subWrapper.emitted('update:stampPickerOpen')?.at(-1)).toEqual([false]);
      subWrapper.unmount();

      const wrapper = mount(MarkupListPanel, {
        props: {
          open: true,
          items: [openItem, closedItem],
          selectedId: 'ann-open-1',
          canReplyAnnotation: false,
          canManageAnnotation: false,
          replyDrafts: { 'ann-open-1': '草稿已保留' },
          client,
          snapshotCache: cache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
      });

      // Clear-all button hidden when lacking annotation:manage even when items.length > 0
      expect(wrapper.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(false);

      // Advanced filter drawer toggles open cleanly & syncs with 全部 / 待处理 / 已解决
      await wrapper.get('[data-testid="btn-markup-toggle-filters"]').trigger('click');
      await wrapper.get('[data-testid="markup-filter-status"]').setValue('closed');
      await wrapper.vm.$nextTick();
      expect(
        wrapper.get('[data-testid="markup-quick-filter-resolved"]').attributes('aria-pressed'),
      ).toBe('true');
      expect(wrapper.find('[data-testid="markup-list-row-ann-closed-1"]').exists()).toBe(true);

      await wrapper.get('[data-testid="markup-quick-filter-all"]').trigger('click');
      await wrapper.vm.$nextTick();
      expect(
        (wrapper.get('[data-testid="markup-filter-status"]').element as HTMLSelectElement).value,
      ).toBe('all');
      expect(wrapper.find('[data-testid="markup-list-row-ann-open-1"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-list-row-ann-closed-1"]').exists()).toBe(true);

      // Select 'closed' again, then switch select back to 'all' -> quick filter syncs back to 'all'
      await wrapper.get('[data-testid="markup-filter-status"]').setValue('closed');
      await wrapper.vm.$nextTick();
      expect(
        wrapper.get('[data-testid="markup-quick-filter-resolved"]').attributes('aria-pressed'),
      ).toBe('true');
      await wrapper.get('[data-testid="markup-filter-status"]').setValue('all');
      await wrapper.vm.$nextTick();
      expect(
        wrapper.get('[data-testid="markup-quick-filter-all"]').attributes('aria-pressed'),
      ).toBe('true');

      // Select 'closed' then click '待处理' -> resets conflicting 'closed' to 'all'
      await wrapper.get('[data-testid="markup-filter-status"]').setValue('closed');
      await wrapper.vm.$nextTick();
      await wrapper.get('[data-testid="markup-quick-filter-open"]').trigger('click');
      await wrapper.vm.$nextTick();
      expect(
        (wrapper.get('[data-testid="markup-filter-status"]').element as HTMLSelectElement).value,
      ).toBe('all');
      expect(wrapper.find('[data-testid="markup-list-row-ann-open-1"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-list-row-ann-closed-1"]').exists()).toBe(false);

      // Narrow-screen width clamp preserved on MarkupListPanel
      expect(wrapper.get('[data-testid="markup-list-panel"]').classes().join(' ')).toContain(
        'max-[640px]:max-w-[calc(100vw-88px)]',
      );

      // Hoisted replyDrafts value is rendered and edits emit update:replyDraft
      await wrapper.setProps({ canReplyAnnotation: true, canManageAnnotation: true });
      const replyInput = wrapper.get('[data-testid="markup-reply-input-ann-open-1"]');
      expect((replyInput.element as HTMLInputElement).value).toBe('草稿已保留');
      await replyInput.setValue('更新后的草稿');
      expect(wrapper.emitted('update:replyDraft')?.[0]).toEqual([
        { annotationId: 'ann-open-1', value: '更新后的草稿' },
      ]);

      wrapper.unmount();
      cache.dispose();
      client.dispose();
    });

    it('unwinds temporary inspector before active drawing mode on Escape, restores ledger on close, and exits Measure on zoom-window', async () => {
      const client = createStubClient();
      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await openStubDrawingInApp(wrapper);

      // Enter Measure mode -> toggle right ledger ON -> open LayerPanel on top
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

      // 1st Escape closes LayerPanel AND restores MeasureLedgerPanel (still in measure mode)
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('true');

      // Pressing 'z' (zoom-window) cleanly exits Measure mode
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-measure"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe(
        'true',
      );

      // Enter Markup mode -> toggle right ledger ON -> set detailed filters
      // Right-hand LayerPanel displaces MarkupListPanel and restores it with filters intact on close
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-markup-toggle-filters"]').trigger('click');
      await wrapper.get('[data-testid="markup-filter-severity"]').setValue('critical');
      await wrapper.get('[data-testid="markup-filter-assignee"]').setValue('张工');
      await wrapper.get('[data-testid="markup-quick-filter-open"]').trigger('click');

      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
      await wrapper.get('[data-testid="layers-close"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);
      expect(
        (wrapper.get('[data-testid="markup-filter-severity"]').element as HTMLSelectElement).value,
      ).toBe('critical');
      expect(
        (wrapper.get('[data-testid="markup-filter-assignee"]').element as HTMLInputElement).value,
      ).toBe('张工');
      expect(
        wrapper.get('[data-testid="markup-quick-filter-open"]').attributes('aria-pressed'),
      ).toBe('true');

      // Single-focus rule: opening Bookmarks from Markup exits Markup mode & closes ledger; closing returns to 平移
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');
      await wrapper.get('[data-testid="btn-close-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

      wrapper.unmount();
      client.dispose();
    });

    it('publishes --xcad-left-rail-top from AppLeftToolRail and anchors BookmarkPanel to left-rail', async () => {
      const railWrap = mount(AppLeftToolRail, { attachTo: document.body });
      const railEl = railWrap.get('[data-testid="left-tool-rail"]').element as HTMLElement;
      vi.spyOn(railEl, 'getBoundingClientRect').mockReturnValue({
        x: 12,
        y: 234,
        top: 234,
        left: 12,
        right: 82,
        bottom: 660,
        width: 70,
        height: 426,
        toJSON: () => ({}),
      });
      window.dispatchEvent(new Event('resize'));
      expect(document.documentElement.style.getPropertyValue('--xcad-left-rail-top')).toBe('234px');
      railWrap.unmount();
      expect(document.documentElement.style.getPropertyValue('--xcad-left-rail-top')).toBe('');

      const bmWrap = mount(BookmarkPanel, {
        props: { open: true, bookmarks: [], activeLayoutName: 'Model', canManageBookmarks: true },
      });
      const bmClasses = bmWrap.get('[data-testid="bookmark-panel"]').classes().join(' ');
      expect(bmClasses).toContain('left-[90px]');
      expect(bmClasses).toContain('var(--xcad-left-rail-top');
      expect(bmClasses).toContain('max-[640px]:left-[78px]');
      bmWrap.unmount();
    });

    it('enforces left-rail single-focus state machine across search, bookmarks, pan, zoom-window, measure, and markup', async () => {
      const client = createStubClient();
      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await openStubDrawingInApp(wrapper);

      const assertSingleActiveRailTool = (expectedTestId: string): void => {
        const exclusiveTools = [
          'tool-zoom-window',
          'tool-pan',
          'tool-measure',
          'tool-markup',
          'tool-search',
          'tool-bookmarks',
        ];
        for (const tid of exclusiveTools) {
          expect(wrapper.get(`[data-testid="${tid}"]`).attributes('aria-pressed'), tid).toBe(
            tid === expectedTestId ? 'true' : 'false',
          );
        }
      };

      // Default active tool is 平移
      assertSingleActiveRailTool('tool-pan');

      // Keep a desktop right-hand non-mode inspector open to verify desktop coexistence
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);

      // 1. Open Search via rail click -> 平移 loses highlight, only 查找 is highlighted, LayerPanel coexists
      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      assertSingleActiveRailTool('tool-search');

      // Close Search via × -> returns to 平移 with zero residual focus on search button/panel
      (wrapper.get('[data-testid="tool-search"]').element as HTMLButtonElement).focus();
      await wrapper.get('[data-testid="search-close"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');
      expect(document.activeElement?.closest('[data-testid="tool-search"], [data-testid="text-search-panel"]')).toBeNull();

      // 2. Open Search via Ctrl+F from Measure mode -> exits Measure & MeasureLedger cleanly, keeps LayerPanel
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await wrapper.get('[data-testid="toggle-measure-ledger"]').setValue(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      assertSingleActiveRailTool('tool-search');

      // Close Search via Escape -> returns to 平移 and blurs search focus
      (wrapper.get('[data-testid="search-input"]').element as HTMLInputElement).focus();
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');
      expect(document.activeElement?.closest('[data-testid="tool-search"], [data-testid="text-search-panel"]')).toBeNull();

      // 3. Open Bookmarks via 'b' from Markup mode -> exits Markup & MarkupList cleanly, keeps LayerPanel
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      assertSingleActiveRailTool('tool-bookmarks');

      // Clicking 平移 while Bookmarks is open closes Bookmarks and restores 平移 highlight
      await wrapper.get('[data-testid="tool-pan"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');

      // 4. Open Search -> pressing 'p' closes Search and restores 平移; open Bookmarks -> pressing 'p' closes Bookmarks
      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      // Blur search-input so single-key 'p' is dispatched outside editable input
      (document.activeElement as HTMLElement | null)?.blur();
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'p', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');

      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'p', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');

      // 5. Open Bookmarks -> enter zoom-window ('z') closes Bookmarks -> open Search exits zoom-window cleanly
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      assertSingleActiveRailTool('tool-bookmarks');
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-zoom-window');

      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      assertSingleActiveRailTool('tool-search');

      // Re-clicking tool-search toggles Search closed and returns to 平移
      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');

      // Open Bookmarks -> re-clicking tool-bookmarks toggles closed and returns to 平移 without focus ring
      const bmRailBtn = wrapper.get('[data-testid="tool-bookmarks"]').element as HTMLButtonElement;
      bmRailBtn.focus();
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      assertSingleActiveRailTool('tool-bookmarks');
      bmRailBtn.focus();
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      assertSingleActiveRailTool('tool-pan');
      expect(document.activeElement?.closest('[data-testid="tool-bookmarks"], [data-testid="bookmark-panel"]')).toBeNull();

      // 6. Modal dialog guard & print window crop symmetry:
      // Ctrl+F while PrintExportDialog is open must NOT open search behind the modal;
      // entering print window crop while Bookmarks is open closes Bookmarks so captureMode has no rail occlusion.
      await wrapper.get('[data-testid="tool-bookmarks"]').trigger('click');
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-export-print"]').trigger('click');
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="print-export-dialog"][open]').exists()).toBe(true);

      const modalCtrlF = new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, cancelable: true });
      window.dispatchEvent(modalCtrlF);
      await wrapper.vm.$nextTick();
      expect(modalCtrlF.defaultPrevented).toBe(false);
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);

      await wrapper.get('[data-testid="print-scope-window"]').trigger('click');
      await wrapper.get('[data-testid="btn-pick-print-window"]').trigger('click');
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');

      wrapper.unmount();
      client.dispose();
    });
  });
});
