import { createDomEl } from './hud.js';
import type { XCadTipsApi } from './types.js';

/** Non-blocking `.xcad-sdk-stage`-scoped progress overlay and transient toast controller (`sdk.Tips`). */
export class XCadSdkTips implements XCadTipsApi {
  private readonly _progressEl: HTMLDivElement;
  private readonly _progressTextEl: HTMLDivElement;
  private readonly _toastEl: HTMLDivElement;
  private _toastTimer: ReturnType<typeof setTimeout> | null = null;
  private _disposed = false;

  constructor(stageEl: HTMLElement, defaultLoadingText: string) {
    const doc = stageEl.ownerDocument ?? document;
    const textEl = createDomEl(doc, 'div', undefined, undefined, [defaultLoadingText]);
    const progressEl = createDomEl(
      doc,
      'div',
      'xcad-sdk-progress',
      { 'data-xcad-tips': 'progress', 'data-xcad-progress': '1' },
      [createDomEl(doc, 'div', 'xcad-sdk-progress-card', undefined, [textEl])],
    );
    const toastEl = createDomEl(doc, 'div', 'xcad-sdk-toast', {
      'data-xcad-tips': 'toast',
      'data-xcad-toast': '1',
    });
    stageEl.appendChild(progressEl);
    stageEl.appendChild(toastEl);

    this._progressEl = progressEl;
    this._progressTextEl = textEl;
    this._toastEl = toastEl;
  }

  showProgress(message?: string, percent?: number): void {
    if (this._disposed) return;
    if (message !== undefined) {
      const pct =
        percent !== undefined && Number.isFinite(percent)
          ? ` (${Math.max(0, Math.min(100, Math.round(percent)))}%)`
          : '';
      this._progressTextEl.textContent = `${message}${pct}`;
    }
    this._progressEl.classList.add('is-open');
  }

  hide(): void {
    this.closeProgress();
    if (this._toastTimer !== null) {
      clearTimeout(this._toastTimer);
      this._toastTimer = null;
    }
    this._toastEl.classList.remove('is-open');
  }

  closeProgress(): void {
    this._progressEl.classList.remove('is-open');
  }

  showToast(message: string, durationMs = 2200): void {
    if (this._disposed || !message) return;
    if (this._toastTimer !== null) {
      clearTimeout(this._toastTimer);
      this._toastTimer = null;
    }
    this._toastEl.textContent = message;
    this._toastEl.classList.add('is-open');
    if (durationMs > 0) {
      this._toastTimer = setTimeout(() => {
        this._toastTimer = null;
        this._toastEl.classList.remove('is-open');
      }, durationMs);
    }
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this.hide();
    this._progressEl.remove();
    this._toastEl.remove();
  }
}
