import { mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import DisplaySettingsDialog from './components/DisplaySettingsDialog.vue';
import UcsIconOverlay from './components/UcsIconOverlay.vue';

function createRecordingCanvasContext() {
  const ops: Array<{ op: string; args: unknown[] }> = [];
  const ctx = {
    strokeStyle: '',
    fillStyle: '',
    lineWidth: 1,
    lineCap: '',
    lineJoin: '',
    globalAlpha: 1,
    font: '',
    textAlign: '',
    textBaseline: '',
    save: () => ops.push({ op: 'save', args: [] }),
    restore: () => ops.push({ op: 'restore', args: [] }),
    setTransform: (...args: unknown[]) => ops.push({ op: 'setTransform', args }),
    clearRect: (...args: unknown[]) => ops.push({ op: 'clearRect', args }),
    scale: (...args: unknown[]) => ops.push({ op: 'scale', args }),
    beginPath: () => ops.push({ op: 'beginPath', args: [] }),
    moveTo: (...args: unknown[]) => ops.push({ op: 'moveTo', args }),
    lineTo: (...args: unknown[]) => ops.push({ op: 'lineTo', args }),
    closePath: () => ops.push({ op: 'closePath', args: [] }),
    stroke: () => ops.push({ op: 'stroke', args: [ctx.strokeStyle] }),
    fill: (...args: unknown[]) => ops.push({ op: 'fill', args: [ctx.fillStyle, ...args] }),
    fillText: (...args: unknown[]) => ops.push({ op: 'fillText', args }),
  };
  return { ctx, ops };
}

describe('UcsIconOverlay & DisplaySettingsDialog UCS controls', () => {
  it('renders Model X/Y axes and Paper double set-square via semantic tokens and responds to rotation and visibility', async () => {
    const rec = createRecordingCanvasContext();
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = vi.fn(
      () => rec.ctx as unknown as CanvasRenderingContext2D,
    ) as unknown as typeof HTMLCanvasElement.prototype.getContext;

    try {
      const wrapper = mount(UcsIconOverlay, {
        props: {
          visible: true,
          isPaper: false,
          rotationRad: 0,
          theme: 'dark',
        },
      });

      const root = wrapper.get('[data-testid="ucs-icon-overlay"]');
      expect(root.attributes('data-space')).toBe('model');
      expect(root.classes()).toContain('pointer-events-none');
      // Model Space draws upright 'X' and 'Y' labels
      expect(rec.ops.some((o) => o.op === 'fillText' && o.args[0] === 'X')).toBe(true);
      expect(rec.ops.some((o) => o.op === 'fillText' && o.args[0] === 'Y')).toBe(true);
      const xTipBefore = Number(root.attributes('data-x-tip-x'));
      const yTipBefore = Number(root.attributes('data-y-tip-y'));

      // Rotate 90 deg CCW -> +X axis points upward instead of right
      rec.ops.length = 0;
      await wrapper.setProps({ rotationRad: Math.PI / 2 });
      const xTipAfter = Number(wrapper.get('[data-testid="ucs-icon-overlay"]').attributes('data-x-tip-x'));
      const yTipAfter = Number(wrapper.get('[data-testid="ucs-icon-overlay"]').attributes('data-y-tip-y'));
      expect(xTipAfter).not.toBeCloseTo(xTipBefore, 1);
      expect(yTipAfter).not.toBeCloseTo(yTipBefore, 1);

      // Switch to Paper Space -> draws blue double set-square without X/Y labels
      rec.ops.length = 0;
      await wrapper.setProps({ isPaper: true, rotationRad: 0 });
      const paperRoot = wrapper.get('[data-testid="ucs-icon-overlay"]');
      expect(paperRoot.attributes('data-space')).toBe('paper');
      expect(paperRoot.attributes('data-color-token')).toBe('--color-markup-blue');
      expect(rec.ops.some((o) => o.op === 'fillText')).toBe(false);
      expect(rec.ops.some((o) => o.op === 'fill' && o.args[1] === 'evenodd')).toBe(true);

      // Hide when visible=false (e.g. $UCSICON=0 or user toggle off)
      await wrapper.setProps({ visible: false });
      expect(wrapper.find('[data-testid="ucs-icon-overlay"]').exists()).toBe(false);

      wrapper.unmount();
    } finally {
      HTMLCanvasElement.prototype.getContext = origGetContext;
    }
  });

  it('exposes toggle-show-ucs-icon and view-rotation controls in DisplaySettingsDialog', async () => {
    const wrapper = mount(DisplaySettingsDialog, {
      props: {
        open: true,
        themePreference: 'dark',
        resolvedTheme: 'dark',
        showLineweight: true,
        lineweightScale: 1.0,
        showText: true,
        showMinimap: true,
        showUcsIcon: true,
        viewRotationDeg: 0,
        wasmHandshake: 'XCF1:v1',
        wasmError: null,
        serverHealth: { status: 'ok', engine: 'xcad', xcfVersion: 1 },
        serverError: null,
        webglError: null,
        sdkVersion: '0.1.0',
      },
    });

    const ucsSwitch = wrapper.get('[data-testid="toggle-show-ucs-icon"]');
    await ucsSwitch.setValue(false);
    expect(wrapper.emitted('update:showUcsIcon')?.[0]).toEqual([false]);

    const rot90 = wrapper.get('[data-testid="view-rotation-90"]');
    await rot90.trigger('click');
    expect(wrapper.emitted('update:viewRotationDeg')?.[0]).toEqual([90]);

    wrapper.unmount();
  });
});
