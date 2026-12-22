import { createDomEl } from './hud.js';
import type { XCadTipsApi } from './types.js';

let tipSeq = 0;

/** Non-blocking `.xcad-sdk-stage`-scoped progress overlay and transient toast controller (`sdk.Tips`). */
export class XCadSdkTips implements XCadTipsApi {
  private readonly _progressEl: HTMLDivElement;
  private readonly _progressMsgEl: HTMLSpanElement;
  private readonly _progressPctEl: HTMLSpanElement;
  private readonly _progressTrackEl: HTMLDivElement;
  private readonly _progressFillEl: HTMLDivElement;
  private readonly _toastEl: HTMLDivElement;
  private _toastTimer: ReturnType<typeof setTimeout> | null = null;
  private _disposed = false;

  constructor(stageEl: HTMLElement, defaultLoadingText: string) {
    const doc = stageEl.ownerDocument ?? document;
    const labelId = `xcad-sdk-pt-${++tipSeq}`;
    const msgEl = createDomEl(doc, 'span', 'xcad-sdk-progress-msg', undefined, [defaultLoadingText]);
    const pctEl = createDomEl(doc, 'span', 'xcad-sdk-progress-pct');
    const textEl = createDomEl(doc, 'div', 'xcad-sdk-progress-text', { id: labelId }, [msgEl, pctEl]);
    const fillEl = createDomEl(doc, 'div', 'xcad-sdk-progress-fill');
    fillEl.style.width = '38%';
    const trackEl = createDomEl(
      doc,
      'div',
      'xcad-sdk-progress-track',
      { role: 'progressbar', 'aria-labelledby': labelId, 'aria-valuemin': '0', 'aria-valuemax': '100' },
      [fillEl],
    );
    const progressEl = createDomEl(
      doc,
      'div',
      'xcad-sdk-progress',
      { 'data-xcad-tips': 'progress', 'data-xcad-progress': '1' },
      [createDomEl(doc, 'div', 'xcad-sdk-progress-card', undefined, [textEl, trackEl])],
    );
    const toastEl = createDomEl(doc, 'div', 'xcad-sdk-toast', {
      'data-xcad-tips': 'toast',
      'data-xcad-toast': '1',
    });
    stageEl.appendChild(progressEl);
    stageEl.appendChild(toastEl);

    this._progressEl = progressEl;
    this._progressMsgEl = msgEl;
    this._progressPctEl = pctEl;
    this._progressTrackEl = trackEl;
    this._progressFillEl = fillEl;
    this._toastEl = toastEl;
  }

  showProgress(message?: string, percent?: number): void {
    if (this._disposed) return;
    const clampedPct =
      percent !== undefined && Number.isFinite(percent)
        ? Math.max(0, Math.min(100, Math.round(percent)))
        : null;
    if (message !== undefined) {
      this._progressMsgEl.textContent = message;
    }
    this._progressPctEl.textContent = clampedPct !== null ? ` (${clampedPct}%)` : '';
    if (clampedPct !== null) {
      this._progressTrackEl.setAttribute('aria-valuenow', String(clampedPct));
      this._progressFillEl.style.width = `${clampedPct}%`;
    } else {
      this._progressTrackEl.removeAttribute('aria-valuenow');
      this._progressFillEl.style.width = '38%';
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
