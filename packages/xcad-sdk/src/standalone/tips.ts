import { createDomEl } from './hud.js';
import type { XCadTipsApi } from './types.js';

let tipSeq = 0;

/** Non-blocking `.xcad-sdk-stage`-scoped progress overlay and transient toast controller (`sdk.Tips`). */
export class XCadSdkTips implements XCadTipsApi {
  private readonly _stageEl: HTMLElement;
  private readonly _progressEl: HTMLDivElement;
  private readonly _progressMsgEl: HTMLSpanElement;
  private readonly _progressPctEl: HTMLSpanElement;
  private readonly _progressTrackEl: HTMLDivElement;
  private readonly _progressFillEl: HTMLDivElement;
  private readonly _toastEl: HTMLDivElement;
  private _errorEl: HTMLDivElement | null = null;
  private _errorTitleEl: HTMLSpanElement | null = null;
  private _errorDetailEl: HTMLDivElement | null = null;
  private _errorCloseEl: HTMLButtonElement | null = null;
  private _toastTimer: ReturnType<typeof setTimeout> | null = null;
  private _progressEpoch = 0;
  private _disposed = false;

  constructor(stageEl: HTMLElement, defaultLoadingText: string) {
    this._stageEl = stageEl;
    const doc = stageEl.ownerDocument ?? document;
    const labelId = `xcad-sdk-pt-${++tipSeq}`;
    const msgEl = createDomEl(
      doc,
      'span',
      'xcad-sdk-progress-msg',
      { id: labelId, title: defaultLoadingText },
      [defaultLoadingText],
    );
    const pctEl = createDomEl(doc, 'span', 'xcad-sdk-progress-pct');
    const textEl = createDomEl(doc, 'div', 'xcad-sdk-progress-text', undefined, [msgEl, pctEl]);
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

  isProgressOpen(): boolean {
    return !this._disposed && this._progressEl.classList.contains('is-open');
  }

  _showManagedProgress(message?: string, percent?: number): number {
    this.showProgress(message, percent);
    return this._progressEpoch;
  }

  _isManagedProgress(epoch: number | null): boolean {
    return epoch !== null && this.isProgressOpen() && this._progressEpoch === epoch;
  }

  showProgress(message?: string, percent?: number): void {
    if (this._disposed) return;
    this._progressEpoch += 1;
    const clampedPct =
      percent !== undefined && Number.isFinite(percent)
        ? Math.max(0, Math.min(100, Math.round(percent)))
        : null;
    if (message !== undefined) {
      this._progressMsgEl.textContent = message;
      this._progressMsgEl.setAttribute('title', message);
    }
    this._progressPctEl.textContent = clampedPct !== null ? `${clampedPct}%` : '';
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
    this._hideErrorCard();
    if (this._toastTimer !== null) {
      clearTimeout(this._toastTimer);
      this._toastTimer = null;
    }
    this._toastEl.classList.remove('is-open', 'is-error');
  }

  closeProgress(): void {
    this._progressEpoch += 1;
    this._progressEl.classList.remove('is-open');
  }

  showToast(message: string, durationMs = 2200): void {
    if (this._disposed || !message) return;
    if (this._toastTimer !== null) {
      clearTimeout(this._toastTimer);
      this._toastTimer = null;
    }
    this._toastEl.textContent = message;
    this._toastEl.classList.remove('is-error');
    this._toastEl.classList.add('is-open');
    if (durationMs > 0) {
      this._toastTimer = setTimeout(() => {
        this._toastTimer = null;
        this._toastEl.classList.remove('is-open', 'is-error');
      }, durationMs);
    }
  }

  _showErrorToast(message: string, durationMs = 5000): void {
    this.showToast(message, durationMs);
    if (!this._disposed && message) {
      this._toastEl.classList.add('is-error');
    }
  }

  _showErrorCard(title: string, detail: string, closeLabel: string): void {
    if (this._disposed) return;
    if (!this._errorEl) {
      const doc = this._stageEl.ownerDocument ?? document;
      const titleEl = createDomEl(doc, 'span', 'xcad-sdk-error-title');
      const closeBtn = createDomEl(
        doc,
        'button',
        'xcad-sdk-icon-btn xcad-sdk-error-close',
        { 'data-xcad-error-close': '1' },
        ['×'],
      );
      closeBtn.type = 'button';
      closeBtn.addEventListener('click', () => this._hideErrorCard());
      const headEl = createDomEl(doc, 'div', 'xcad-sdk-error-head', undefined, [titleEl, closeBtn]);
      const detailEl = createDomEl(doc, 'div', 'xcad-sdk-error-detail');
      const cardEl = createDomEl(doc, 'div', 'xcad-sdk-error-card', undefined, [headEl, detailEl]);
      const wrapEl = createDomEl(
        doc,
        'div',
        'xcad-sdk-error',
        { 'data-xcad-tips': 'error', role: 'alert' },
        [cardEl],
      );
      this._stageEl.appendChild(wrapEl);
      this._errorEl = wrapEl;
      this._errorTitleEl = titleEl;
      this._errorDetailEl = detailEl;
      this._errorCloseEl = closeBtn;
    }
    this._errorTitleEl!.textContent = title;
    this._errorDetailEl!.textContent = detail;
    this._errorDetailEl!.style.display = detail ? '' : 'none';
    this._errorCloseEl!.setAttribute('aria-label', closeLabel);
    this._errorEl.classList.add('is-open');
  }

  _hideErrorCard(): void {
    this._errorEl?.classList.remove('is-open');
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this.hide();
    this._progressEl.remove();
    this._toastEl.remove();
    this._errorEl?.remove();
    this._errorEl = null;
  }
}
