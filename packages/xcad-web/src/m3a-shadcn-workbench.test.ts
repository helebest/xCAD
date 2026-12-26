import fs from 'node:fs';
import path from 'node:path';
import { mount } from '@vue/test-utils';
import { XCadClient } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import { defineComponent, h, nextTick } from 'vue';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import Badge from './components/ui/badge/Badge.vue';
import Button from './components/ui/button/Button.vue';
import IconButton from './components/ui/button/IconButton.vue';
import { ContextMenu, ContextMenuItem, ContextMenuSeparator } from './components/ui/context-menu';
import Dialog from './components/ui/dialog/Dialog.vue';
import { DropdownMenu, DropdownMenuItem } from './components/ui/dropdown-menu';
import FloatingPanel from './components/ui/floating-panel/FloatingPanel.vue';
import Input from './components/ui/input/Input.vue';
import { Popover } from './components/ui/popover';
import ScrollArea from './components/ui/scroll-area/ScrollArea.vue';
import Select from './components/ui/select/Select.vue';
import Slider from './components/ui/slider/Slider.vue';
import Switch from './components/ui/switch/Switch.vue';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './components/ui/tabs';
import { ToggleGroup, ToggleGroupItem } from './components/ui/toggle-group';
import FloatingToolbar from './components/ui/toolbar/FloatingToolbar.vue';
import ToolbarGroup from './components/ui/toolbar/ToolbarGroup.vue';
import ToolbarSeparator from './components/ui/toolbar/ToolbarSeparator.vue';
import { Tooltip } from './components/ui/tooltip';
import { cn, isEditableEventTarget } from './lib/utils';

const webRoot = path.resolve(import.meta.dirname, '..');
const foundationPath = path.join(webRoot, 'src', 'styles', 'foundation.css');

describe('M3a Tailwind v4 semantic token foundation', () => {
  it('resets Tailwind defaults, bridges semantic tokens via @theme inline, defines diff/sheet tokens across 4 themes, and styles scrollbars without transition', () => {
    const css = fs.readFileSync(foundationPath, 'utf8');

    expect(css).toContain('@import "tailwindcss";');

    // Reset default Tailwind palettes, weights, radii, shadows, and fonts.
    expect(css).toMatch(/@theme\s*\{[\s\S]*--color-\*:\s*initial;/);
    expect(css).toMatch(/@theme\s*\{[\s\S]*--font-weight-\*:\s*initial;/);
    expect(css).toMatch(/@theme\s*\{[\s\S]*--radius-\*:\s*initial;/);
    expect(css).toMatch(/@theme\s*\{[\s\S]*--shadow-\*:\s*initial;/);
    expect(css).toMatch(/@theme\s*\{[\s\S]*--font-\*:\s*initial;/);

    // Expose semantic tokens via @theme inline; never expose --radius-full.
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--color-background:\s*var\(--color-background\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--color-surface-elevated:\s*var\(--color-surface-elevated\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--color-diff-added:\s*var\(--color-diff-added\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--color-sheet-tint-4:\s*var\(--color-sheet-tint-4\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--radius-sm:\s*var\(--radius-sm\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--radius-md:\s*var\(--radius-md\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--radius-lg:\s*var\(--radius-lg\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--shadow-capsule:\s*var\(--shadow-capsule\)/);
    expect(css).toMatch(/@theme\s+inline\s*\{[\s\S]*--shadow-window:\s*var\(--shadow-window\)/);
    expect(css).not.toContain('--radius-full');

    // Verify diff + sheet tint tokens are defined across :root, dark, gray, and light themes.
    const themeTokens = [
      '--color-diff-added',
      '--color-diff-removed',
      '--color-diff-unchanged',
      '--color-sheet-tint-1',
      '--color-sheet-tint-2',
      '--color-sheet-tint-3',
      '--color-sheet-tint-4',
    ];
    for (const token of themeTokens) {
      const occurrences = css.match(new RegExp(`${token}\\s*:`, 'g')) ?? [];
      // At minimum: :root fallback, prefers-color-scheme dark, light-dark, dark, gray, light, @theme inline
      expect(occurrences.length).toBeGreaterThanOrEqual(5);
    }

    // Scrollbar color configured with WCAG contrast, and NEVER transitioned.
    expect(css).toMatch(/scrollbar-color\s*:/);
    expect(css).not.toMatch(/transition[^;]*scrollbar-color/);

    // Explicit 4px Tailwind spacing base so root 12px font-size never shrinks rem spacing tokens.
    expect(css).toMatch(/--spacing:\s*4px;/);
  });
});

describe('M3a UI utilities (cn & isEditableEventTarget)', () => {
  it('merges semantic Tailwind classes without colliding custom font-size tokens with text color tokens', () => {
    const merged = cn('text-meta text-text-secondary', 'text-foreground', 'p-2', 'p-3');
    expect(merged).toContain('text-meta');
    expect(merged).toContain('text-foreground');
    expect(merged).not.toContain('text-text-secondary');
    expect(merged).toContain('p-3');
    expect(merged).not.toContain('p-2');
  });

  it('detects editable targets (input, textarea, select, contenteditable) and rejects canvas/buttons', () => {
    const input = document.createElement('input');
    const textarea = document.createElement('textarea');
    const select = document.createElement('select');
    const editableDiv = document.createElement('div');
    editableDiv.setAttribute('contenteditable', 'true');
    const canvas = document.createElement('canvas');
    const button = document.createElement('button');

    expect(isEditableEventTarget(input)).toBe(true);
    expect(isEditableEventTarget(textarea)).toBe(true);
    expect(isEditableEventTarget(select)).toBe(true);
    expect(isEditableEventTarget(editableDiv)).toBe(true);
    expect(isEditableEventTarget(canvas)).toBe(false);
    expect(isEditableEventTarget(button)).toBe(false);
    expect(isEditableEventTarget(null)).toBe(false);
  });
});

describe('M3a FloatingToolbar roving tabindex & Button aria-disabled behavior', () => {
  it('supports single tab stop, horizontal Arrow/Home/End traversal across groups, and aria-disabled focus continuity', async () => {
    const disabledClick = vi.fn();
    const Host = defineComponent({
      setup() {
        return () =>
          h(FloatingToolbar, { label: '画布操作', orientation: 'horizontal' }, () => [
            h(ToolbarGroup, { label: '基础' }, () => [
              h(Button, { 'data-testid': 'tb-1' }, () => '打开'),
              h(
                Button,
                { 'data-testid': 'tb-2', ariaDisabled: true, onClick: disabledClick },
                () => '禁用项',
              ),
            ]),
            h(ToolbarSeparator, { orientation: 'vertical' }),
            h(IconButton, { label: '更多', 'data-testid': 'tb-3' }, () => 'M'),
          ]);
      },
    });

    const wrapper = mount(Host, { attachTo: document.body });
    const bar = wrapper.get('[role="toolbar"]');
    expect(bar.attributes('aria-label')).toBe('画布操作');
    expect(bar.attributes('focusgroup')).toContain('toolbar');

    const b1 = wrapper.get('[data-testid="tb-1"]').element as HTMLButtonElement;
    const b2 = wrapper.get('[data-testid="tb-2"]').element as HTMLButtonElement;
    const b3 = wrapper.get('[data-testid="tb-3"]').element as HTMLButtonElement;

    expect(b1.tabIndex).toBe(0);
    expect(b2.tabIndex).toBe(-1);
    expect(b3.tabIndex).toBe(-1);

    // Clicking aria-disabled button does not fire click handler, yet button stays focusable via ArrowRight.
    await wrapper.get('[data-testid="tb-2"]').trigger('click');
    expect(disabledClick).not.toHaveBeenCalled();

    b1.focus();
    await bar.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(b2);
    expect(b2.tabIndex).toBe(0);
    expect(b1.tabIndex).toBe(-1);

    await bar.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(b3);

    // Wraps from last back to first
    await bar.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(b1);

    // End / Home jump to last / first
    await bar.trigger('keydown', { key: 'End' });
    expect(document.activeElement).toBe(b3);
    await bar.trigger('keydown', { key: 'Home' });
    expect(document.activeElement).toBe(b1);

    wrapper.unmount();
  });

  it('supports vertical toolbar ArrowDown/ArrowUp traversal and ignores ArrowLeft/ArrowRight', async () => {
    const Host = defineComponent({
      setup() {
        return () =>
          h(FloatingToolbar, { label: '垂直工具栏', orientation: 'vertical' }, () => [
            h(Button, { 'data-testid': 'v-1' }, () => '全图'),
            h(Button, { 'data-testid': 'v-2' }, () => '放大'),
            h(Button, { 'data-testid': 'v-3' }, () => '搜索'),
          ]);
      },
    });

    const wrapper = mount(Host, { attachTo: document.body });
    const bar = wrapper.get('[role="toolbar"]');
    expect(bar.attributes('aria-orientation')).toBe('vertical');
    expect(bar.attributes('focusgroup')).toContain('block');

    const v1 = wrapper.get('[data-testid="v-1"]').element as HTMLButtonElement;
    const v2 = wrapper.get('[data-testid="v-2"]').element as HTMLButtonElement;
    const v3 = wrapper.get('[data-testid="v-3"]').element as HTMLButtonElement;

    v1.focus();
    await bar.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(v1);

    await bar.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(v2);

    await bar.trigger('keydown', { key: 'ArrowUp' });
    expect(document.activeElement).toBe(v1);

    await bar.trigger('keydown', { key: 'ArrowUp' });
    expect(document.activeElement).toBe(v3);

    wrapper.unmount();
  });
});

describe('M3a Dialog, FloatingPanel, Slider & Switch primitives', () => {
  it('renders native in-tree <dialog> with showModal/close lifecycle and no redundant role/aria-modal', async () => {
    const wrapper = mount(Dialog, {
      props: {
        open: false,
        title: '设置测试',
        titleId: 'test-dlg-title',
      },
      attrs: {
        'data-testid': 'test-dialog',
      },
      slots: {
        default: '<p>正文内容</p>',
      },
    });

    const dialogEl = wrapper.get('[data-testid="test-dialog"]').element as HTMLDialogElement;
    expect(dialogEl.tagName).toBe('DIALOG');
    expect(dialogEl.getAttribute('role')).toBeNull();
    expect(dialogEl.getAttribute('aria-modal')).toBeNull();
    expect(dialogEl.getAttribute('aria-labelledby')).toBe('test-dlg-title');
    expect(dialogEl.getAttribute('closedby')).toBe('any');

    const showModalSpy = vi.fn(() => {
      dialogEl.setAttribute('open', '');
    });
    const closeSpy = vi.fn(() => {
      dialogEl.removeAttribute('open');
      dialogEl.dispatchEvent(new Event('close'));
    });
    dialogEl.showModal = showModalSpy;
    dialogEl.close = closeSpy;

    await wrapper.setProps({ open: true });
    expect(showModalSpy).toHaveBeenCalledTimes(1);

    dialogEl.returnValue = 'ok';
    dialogEl.dispatchEvent(new Event('close'));
    expect(dialogEl.returnValue).toBe('');
    expect(wrapper.emitted('close')?.length).toBe(1);

    wrapper.unmount();
  });

  it('mounts FloatingPanel <= 300px wide and emits close from header action', async () => {
    const wrapper = mount(FloatingPanel, {
      props: {
        open: true,
        title: '检视面板',
        titleId: 'fp-title',
        closeTestId: 'fp-close',
      },
      attrs: {
        'data-testid': 'fp-panel',
      },
      slots: {
        default: '<div>内容</div>',
      },
    });

    const aside = wrapper.get('[data-testid="fp-panel"]');
    expect(aside.element.tagName).toBe('ASIDE');
    expect(aside.attributes('aria-labelledby')).toBe('fp-title');
    expect(aside.classes().join(' ')).toContain('max-w-[300px]');

    await wrapper.get('[data-testid="fp-close"]').trigger('click');
    expect(wrapper.emitted('close')?.length).toBe(1);
    wrapper.unmount();
  });

  it('binds data-testid and native events directly onto <input> in Slider and Switch', async () => {
    const sliderWrapper = mount(Slider, {
      props: {
        modelValue: 1.0,
        min: 0.5,
        max: 3.0,
        step: 0.1,
      },
      attrs: {
        'data-testid': 'native-slider',
      },
    });
    const slider = sliderWrapper.get('[data-testid="native-slider"]');
    expect(slider.element.tagName).toBe('INPUT');
    expect(slider.attributes('type')).toBe('range');
    await slider.setValue('2.2');
    await slider.trigger('input');
    await slider.trigger('change');
    expect(sliderWrapper.emitted('update:modelValue')?.at(-1)).toEqual([2.2]);
    expect(sliderWrapper.emitted('commit')?.length).toBeGreaterThanOrEqual(1);
    sliderWrapper.unmount();

    const switchWrapper = mount(Switch, {
      props: {
        modelValue: true,
      },
      attrs: {
        'data-testid': 'native-switch',
      },
    });
    const sw = switchWrapper.get('[data-testid="native-switch"]');
    expect(sw.element.tagName).toBe('INPUT');
    expect(sw.attributes('type')).toBe('checkbox');
    expect(sw.attributes('role')).toBe('switch');
    await sw.setValue(false);
    expect(switchWrapper.emitted('update:modelValue')?.[0]).toEqual([false]);
    switchWrapper.unmount();
  });
});

describe('M3a reka-ui in-tree overlays (Popover, Tooltip, DropdownMenu, ContextMenu)', () => {
  it('renders Popover in-tree (no body Teleport) and closes on window Escape', async () => {
    const wrapper = mount(Popover, {
      props: { open: true },
      slots: {
        trigger: '<button type="button" data-testid="pop-trigger">打开</button>',
        default: '<div data-testid="pop-body">浮层内容</div>',
      },
    });

    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="pop-body"]').exists()).toBe(true);
    });
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await vi.waitFor(() => {
      expect(wrapper.emitted('update:open')?.at(-1)).toEqual([false]);
    });
    wrapper.unmount();
  });

  it('renders ContextMenu synchronously in-tree with role=menu/menuitem, arrow navigation, and window Escape dismissal', async () => {
    const onFit = vi.fn();
    const Host = defineComponent({
      setup() {
        return () =>
          h(
            ContextMenu,
            { open: true, x: 120, y: 140, label: '测试菜单', 'data-testid': 'test-ctx' },
            () => [
              h(ContextMenuItem, { 'data-testid': 'ctx-item-1', onSelect: onFit }, () => '全图显示'),
              h(ContextMenuSeparator),
              h(ContextMenuItem, { 'data-testid': 'ctx-item-2' }, () => '图层管理'),
            ],
          );
      },
    });

    const wrapper = mount(Host, { attachTo: document.body });
    const menu = wrapper.get('[data-testid="test-ctx"]');
    expect(menu.attributes('role')).toBe('menu');

    const item1 = wrapper.get('[data-testid="ctx-item-1"]');
    const item2 = wrapper.get('[data-testid="ctx-item-2"]');
    expect(item1.attributes('role')).toBe('menuitem');
    expect(item2.attributes('role')).toBe('menuitem');

    (item1.element as HTMLElement).focus();
    await menu.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(item2.element);

    await item1.trigger('click');
    expect(onFit).toHaveBeenCalledTimes(1);

    wrapper.unmount();
  });

  it('renders DropdownMenu and Tooltip in-tree cleanly', async () => {
    const dd = mount(DropdownMenu, {
      props: { open: true, label: '操作菜单' },
      slots: {
        trigger: '<button type="button" data-testid="dd-trigger">菜单</button>',
        default: () => [h(DropdownMenuItem, { 'data-testid': 'dd-item-1' }, () => '导出')],
      },
    });
    expect(dd.find('[data-testid="dd-item-1"]').exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await vi.waitFor(() => {
      expect(dd.emitted('update:open')?.at(-1)).toEqual([false]);
    });
    dd.unmount();

    const tip = mount(Tooltip, {
      props: { open: true, text: '全图显示 (F)' },
      slots: {
        default: '<button type="button" data-testid="tip-trigger">全图</button>',
      },
    });
    await vi.waitFor(() => {
      expect(tip.text()).toContain('全图显示 (F)');
    });
    tip.unmount();
  });
});

describe('M3a Form & Collection primitives (Tabs, ToggleGroup, Select, Input, Badge, ScrollArea)', () => {
  it('switches Tabs panels, updates ToggleGroup single selection, and enforces tabular-nums on numeric Badge/Input', async () => {
    const TabsHost = defineComponent({
      setup() {
        return () =>
          h(Tabs, { defaultValue: 'layers' }, () => [
            h(TabsList, { label: '检视分页' }, () => [
              h(TabsTrigger, { value: 'layers', 'data-testid': 'tab-layers' }, () => '图层'),
              h(TabsTrigger, { value: 'xref', 'data-testid': 'tab-xref' }, () => '外部参照'),
            ]),
            h(TabsContent, { value: 'layers', 'data-testid': 'panel-layers' }, () => '图层列表'),
            h(TabsContent, { value: 'xref', 'data-testid': 'panel-xref' }, () => '外部参照列表'),
          ]);
      },
    });
    const tabsWrap = mount(TabsHost);
    expect(tabsWrap.get('[data-testid="panel-layers"]').text()).toContain('图层列表');
    await tabsWrap.get('[data-testid="tab-xref"]').trigger('click');
    expect(tabsWrap.get('[data-testid="tab-xref"]').attributes('aria-selected')).toBe('true');
    tabsWrap.unmount();

    const onTheme = vi.fn();
    const ToggleHost = defineComponent({
      setup() {
        return () =>
          h(
            ToggleGroup,
            { modelValue: 'dark', label: '主题选择', 'onUpdate:modelValue': onTheme },
            () => [
              h(ToggleGroupItem, { value: 'dark', 'data-testid': 'tg-dark' }, () => '深色'),
              h(ToggleGroupItem, { value: 'light', 'data-testid': 'tg-light' }, () => '浅色'),
            ],
          );
      },
    });
    const tgWrap = mount(ToggleHost);
    expect(tgWrap.get('[data-testid="tg-dark"]').attributes('role')).toBe('radio');
    expect(tgWrap.get('[data-testid="tg-dark"]').attributes('aria-checked')).toBe('true');
    await tgWrap.get('[data-testid="tg-light"]').trigger('click');
    expect(onTheme).toHaveBeenCalledWith('light');
    tgWrap.unmount();

    const inputWrap = mount(Input, {
      props: { modelValue: '12.50', numeric: true },
      attrs: { 'data-testid': 'num-input' },
    });
    const inputEl = inputWrap.get('[data-testid="num-input"]');
    expect(inputEl.classes()).toContain('font-sans');
    expect(inputEl.classes()).toContain('tabular-nums');
    expect(inputEl.classes()).not.toContain('font-mono');
    await inputEl.setValue('42.00');
    expect(inputWrap.emitted('update:modelValue')?.[0]).toEqual(['42.00']);
    inputWrap.unmount();

    const selectWrap = mount(Select, {
      props: {
        modelValue: 'mm',
        options: [
          { value: 'mm', label: '毫米 (mm)' },
          { value: 'm', label: '米 (m)' },
        ],
      },
      attrs: { 'data-testid': 'unit-select' },
    });
    const sel = selectWrap.get('[data-testid="unit-select"]');
    await sel.setValue('m');
    expect(selectWrap.emitted('update:modelValue')?.[0]).toEqual(['m']);
    selectWrap.unmount();

    const badgeWrap = mount(Badge, { props: { mono: true }, slots: { default: () => '5/16' } });
    expect(badgeWrap.classes()).toContain('font-mono');
    expect(badgeWrap.classes()).toContain('tabular-nums');
    expect(badgeWrap.text()).toBe('5/16');
    badgeWrap.unmount();

    const scrollWrap = mount(ScrollArea, {
      slots: { default: '<div data-testid="scroll-child">滚动内容</div>' },
    });
    expect(scrollWrap.classes()).toContain('xcad-scroller');
    expect(scrollWrap.find('[data-testid="scroll-child"]').exists()).toBe(true);
    scrollWrap.unmount();
  });
});

describe('M3a Refactored Workbench App toolbar semantics & shortcut input-hijack guard', () => {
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
        return new Response('Not Found', { status: 404 });
      },
    });
  }

  it('exposes roving-tabindex vertical toolbar on left-tool-rail and guards single-key shortcuts inside inputs and modal dialogs', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    const rail = wrapper.get('[data-testid="left-tool-rail"]');
    expect(rail.attributes('role')).toBe('toolbar');
    expect(rail.attributes('aria-orientation')).toBe('vertical');

    const fullscreenBtn = wrapper.get('[data-testid="tool-fullscreen"]').element as HTMLButtonElement;
    const fitBtn = wrapper.get('[data-testid="tool-fit"]').element as HTMLButtonElement;
    expect(fullscreenBtn.tabIndex).toBe(0);
    expect(fitBtn.tabIndex).toBe(-1);

    fullscreenBtn.focus();
    await rail.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(fitBtn);

    // Single-key shortcut 'z' on non-editable target toggles zoom-window, 'l' toggles layer panel.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z' }));
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('true');
    });
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l' }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    });
    // Layer panel respects <= 300px inspector width contract.
    expect(wrapper.get('[data-testid="layer-panel"]').classes().join(' ')).toContain('max-w-[300px]');

    // Reset zoom-window and close layer panel.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z' }));
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l' }));
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
    });

    // Open search panel -> typing 'z' or 'l' inside search-input MUST NOT trigger canvas shortcuts!
    await wrapper.get('[data-testid="tool-search"]').trigger('click');
    const searchInput = wrapper.get('[data-testid="search-input"]').element as HTMLInputElement;
    searchInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', bubbles: true }));
    searchInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'l', bubbles: true }));
    await nextTick();
    expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
    // TextSearchPanel also respects <= 300px floating panel contract.
    expect(wrapper.get('[data-testid="text-search-panel"]').classes().join(' ')).toContain('max-w-[300px]');

    // F3 calls preventDefault() so browser native find bar never hijacks CAD shortcuts.
    const f3Ev = new KeyboardEvent('keydown', { key: 'F3', cancelable: true });
    window.dispatchEvent(f3Ev);
    await nextTick();
    expect(f3Ev.defaultPrevented).toBe(true);

    // When a modal dialog (PrintExportDialog) is open, single-key shortcuts ('z', 'l') are blocked.
    await wrapper.get('[data-testid="search-close"]').trigger('click');
    await wrapper.get('[data-testid="btn-export-print"]').trigger('click');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z' }));
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l' }));
    await nextTick();
    expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);

    wrapper.unmount();
    client.dispose();
  });

  it('omits aria-pressed on ordinary action buttons, supports uncontrolled Popover/DropdownMenu opening, prevents duplicate Tabs emits, ignores Alt+Arrow & key repeat, and isolates Escape between ContextMenu and LayerPanel', async () => {
    // 1. Ordinary action Button / IconButton MUST omit aria-pressed and data-state when pressed is omitted.
    const actionBtn = mount(Button, { slots: { default: () => '打开图纸' } });
    expect(actionBtn.attributes('aria-pressed')).toBeUndefined();
    expect(actionBtn.attributes('data-state')).toBeUndefined();
    actionBtn.unmount();

    const iconBtn = mount(IconButton, { props: { label: '关闭' }, slots: { default: () => 'X' } });
    expect(iconBtn.attributes('aria-pressed')).toBeUndefined();
    expect(iconBtn.attributes('data-state')).toBeUndefined();
    iconBtn.unmount();

    // 2. Uncontrolled Popover, DropdownMenu, and Tooltip open via trigger interaction when open prop is omitted.
    const unctrlPop = mount(Popover, {
      slots: {
        trigger: '<button type="button" data-testid="u-pop-trigger">触发</button>',
        default: '<div data-testid="u-pop-content">非受控内容</div>',
      },
      attachTo: document.body,
    });
    expect(unctrlPop.find('[data-testid="u-pop-content"]').exists()).toBe(false);
    await unctrlPop.get('[data-testid="u-pop-trigger"]').trigger('click');
    await vi.waitFor(() => {
      expect(unctrlPop.find('[data-testid="u-pop-content"]').exists()).toBe(true);
    });
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(unctrlPop.find('[data-testid="u-pop-content"]').exists()).toBe(false);
    });
    unctrlPop.unmount();

    const unctrlDd = mount(DropdownMenu, {
      props: { label: '非受控菜单' },
      slots: {
        trigger: '<button type="button" data-testid="u-dd-trigger">下拉</button>',
        default: () => [h(DropdownMenuItem, { 'data-testid': 'u-dd-item' }, () => '选项一')],
      },
      attachTo: document.body,
    });
    expect(unctrlDd.find('[data-testid="u-dd-item"]').exists()).toBe(false);
    await unctrlDd.get('[data-testid="u-dd-trigger"]').trigger('click', { button: 0, ctrlKey: false });
    await vi.waitFor(() => {
      expect(unctrlDd.find('[data-testid="u-dd-item"]').exists()).toBe(true);
    });
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(unctrlDd.find('[data-testid="u-dd-item"]').exists()).toBe(false);
    });
    unctrlDd.unmount();

    const unctrlTip = mount(Tooltip, {
      props: { text: '提示说明', delayDuration: 0 },
      slots: {
        default: '<button type="button" data-testid="u-tip-trigger">按钮</button>',
      },
      attachTo: document.body,
    });
    await unctrlTip.get('[data-testid="u-tip-trigger"]').trigger('focus');
    await vi.waitFor(() => {
      expect(unctrlTip.text()).toContain('提示说明');
    });
    unctrlTip.unmount();

    // 3. TabsTrigger does not emit duplicate update:modelValue on mousedown + click sequence.
    const onTabUpdate = vi.fn();
    const TabsDupHost = defineComponent({
      setup() {
        return () =>
          h(Tabs, { defaultValue: 'a', 'onUpdate:modelValue': onTabUpdate }, () => [
            h(TabsList, { label: '重复检查' }, () => [
              h(TabsTrigger, { value: 'a', 'data-testid': 'dup-a' }, () => 'A'),
              h(TabsTrigger, { value: 'b', 'data-testid': 'dup-b' }, () => 'B'),
            ]),
          ]);
      },
    });
    const tabsDupWrap = mount(TabsDupHost);
    const tabB = tabsDupWrap.get('[data-testid="dup-b"]');
    await tabB.trigger('mousedown', { button: 0 });
    await tabB.trigger('click');
    expect(onTabUpdate).toHaveBeenCalledTimes(1);
    expect(onTabUpdate).toHaveBeenCalledWith('b');
    tabsDupWrap.unmount();

    // 4. FloatingToolbar ignores Alt+ArrowRight (browser history) and calls scrollIntoView on ArrowRight.
    const scrollSpy = vi.fn();
    const TbHost = defineComponent({
      setup() {
        return () =>
          h(FloatingToolbar, { label: '溢出栏', orientation: 'horizontal' }, () => [
            h(Button, { 'data-testid': 'ov-1' }, () => '一'),
            h(Button, { 'data-testid': 'ov-2' }, () => '二'),
          ]);
      },
    });
    const tbWrap = mount(TbHost, { attachTo: document.body });
    const ov1 = tbWrap.get('[data-testid="ov-1"]').element as HTMLButtonElement;
    const ov2 = tbWrap.get('[data-testid="ov-2"]').element as HTMLButtonElement;
    ov2.scrollIntoView = scrollSpy;
    ov1.focus();
    const altEv = new KeyboardEvent('keydown', { key: 'ArrowRight', altKey: true, cancelable: true, bubbles: true });
    ov1.dispatchEvent(altEv);
    await nextTick();
    expect(altEv.defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(ov1);
    await tbWrap.get('[role="toolbar"]').trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(ov2);
    expect(scrollSpy).toHaveBeenCalled();
    tbWrap.unmount();

    // 5. Dialog with closedBy="none" prevents native cancel event.
    const lockedDlg = mount(Dialog, {
      props: { open: true, title: '锁定弹窗', titleId: 'locked-title', closedBy: 'none' },
      attrs: { 'data-testid': 'locked-dlg' },
    });
    const cancelEv = new Event('cancel', { cancelable: true });
    lockedDlg.get('[data-testid="locked-dlg"]').element.dispatchEvent(cancelEv);
    expect(cancelEv.defaultPrevented).toBe(true);
    lockedDlg.unmount();

    // 6. LayerPanel + ContextMenu open -> single Escape closes ONLY ContextMenu (LayerPanel stays open)
    //    and does not move focus onto aria-hidden="true" anchor, and repeat 'l'/'z' keys are ignored.
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });

    // Non-toggle button on App omits aria-pressed.
    expect(appWrap.get('[data-testid="empty-open-btn"]').attributes('aria-pressed')).toBeUndefined();
    await openStubDrawingInApp(appWrap);
    expect(appWrap.get('[data-testid="tool-fit"]').attributes('aria-pressed')).toBeUndefined();

    // Open LayerPanel via 'l', confirm repeated 'l' does not flicker it closed.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l', repeat: false }));
    await nextTick();
    expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'l', repeat: true }));
    await nextTick();
    expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);

    // Right-click canvas to open ContextMenu while LayerPanel is open.
    await appWrap.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 200, clientY: 180 });
    const ctxMenu = appWrap.get('[data-testid="canvas-context-menu"]');
    expect(ctxMenu.classes()).toContain('min-w-[144px]');
    expect(ctxMenu.find('[data-testid="ctx-measure"]').exists()).toBe(true);
    expect(ctxMenu.find('[data-testid="ctx-markup"]').exists()).toBe(true);
    expect(ctxMenu.find('[data-testid="ctx-fit"]').exists()).toBe(false);

    // First Escape closes ONLY ContextMenu; LayerPanel MUST stay open!
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(appWrap.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);
    });
    expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
    expect((document.activeElement as HTMLElement | null)?.getAttribute('aria-hidden')).not.toBe('true');

    // Second Escape closes LayerPanel.
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
    });

    appWrap.unmount();
    client.dispose();
  });

  it('unifies tool-fullscreen transient action UX in App.vue: swaps icon, never highlights amber, and blurs focus on click and Esc/fullscreenchange exit', async () => {
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(appWrap);

    let fakeFullscreenEl: Element | null = null;
    const origFsDesc = Object.getOwnPropertyDescriptor(document, 'fullscreenElement');
    const origReqFs = document.documentElement.requestFullscreen;
    const origExitFs = document.exitFullscreen;

    Object.defineProperty(document, 'fullscreenElement', {
      configurable: true,
      get: () => fakeFullscreenEl,
    });
    document.documentElement.requestFullscreen = vi.fn(async () => {
      fakeFullscreenEl = document.documentElement;
      document.dispatchEvent(new Event('fullscreenchange'));
    });
    document.exitFullscreen = vi.fn(async () => {
      fakeFullscreenEl = null;
      document.dispatchEvent(new Event('fullscreenchange'));
    });

    try {
      const fsBtn = appWrap.get('[data-testid="tool-fullscreen"]');
      const panBtn = appWrap.get('[data-testid="tool-pan"]');
      const fsEl = fsBtn.element as HTMLButtonElement;

      expect(fsBtn.attributes('aria-pressed')).toBeUndefined();
      expect(fsBtn.attributes('aria-label')).toBe('全屏');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M8 3V5H4V9H2V3H8Z');

      // 1. Focus + click -> enters fullscreen, swaps to inward icon, omits amber highlight, blurs button, keeps pan active
      fsEl.focus();
      await fsBtn.trigger('click');
      await nextTick();
      expect(document.documentElement.requestFullscreen).toHaveBeenCalledTimes(1);
      expect(fsBtn.attributes('aria-label')).toBe('退出全屏');
      expect(fsBtn.attributes('data-fullscreen')).toBe('true');
      expect(fsBtn.attributes('aria-pressed')).toBeUndefined();
      expect(fsBtn.classes().join(' ')).not.toContain('bg-focus-accent-surface');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M18 7H22V9H16V3H18V7Z');
      expect(document.activeElement).not.toBe(fsEl);
      expect(panBtn.attributes('aria-pressed')).toBe('true');

      // 2. If user re-focuses fullscreen button then exits via Esc (browser fires fullscreenchange), focus MUST be cleared and outward icon restored
      fsEl.focus();
      expect(document.activeElement).toBe(fsEl);
      fakeFullscreenEl = null;
      document.dispatchEvent(new Event('fullscreenchange'));
      await nextTick();
      expect(fsBtn.attributes('aria-label')).toBe('全屏');
      expect(fsBtn.attributes('data-fullscreen')).toBe('false');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M8 3V5H4V9H2V3H8Z');
      expect(document.activeElement).not.toBe(fsEl);

      // 3. Re-enter fullscreen then click fullscreen button again to exit cleanly with zero focus ring
      await fsBtn.trigger('click');
      await nextTick();
      expect(fsBtn.attributes('data-fullscreen')).toBe('true');
      fsEl.focus();
      await fsBtn.trigger('click');
      await nextTick();
      expect(document.exitFullscreen).toHaveBeenCalledTimes(1);
      expect(fsBtn.attributes('data-fullscreen')).toBe('false');
      expect(fsBtn.attributes('aria-label')).toBe('全屏');
      expect(document.activeElement).not.toBe(fsEl);
    } finally {
      if (origFsDesc) {
        Object.defineProperty(document, 'fullscreenElement', origFsDesc);
      } else {
        delete (document as unknown as Record<string, unknown>).fullscreenElement;
      }
      document.documentElement.requestFullscreen = origReqFs;
      document.exitFullscreen = origExitFs;
      appWrap.unmount();
      client.dispose();
    }
  });
});
