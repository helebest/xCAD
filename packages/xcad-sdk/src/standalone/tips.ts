import type { XCadTipsApi } from './types.js';

/**
 * Non-blocking `.xcad-sdk-stage`-scoped progress & toast helper (`sdk.Tips`).
 */
export class XCadSdkTips implements XCadTipsApi {
  private readonly progressEl: HTMLDivElement;
  private readonly progressTextEl: HTMLDivElement;
  private readonly toastEl: HTMLDivElement;
  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(stageEl: HTMLElement, defaultLoadingText: string) {
    const doc = stageEl.ownerDocument ?? document;

    this.progressEl = doc.createElement('div');
    this.progressEl.className = 'xcad-sdk-progress';
    this.progressEl.setAttribute('data-xcad-tips', 'progress');

    const card = doc.createElement('div');
    card.className = 'xcad-sdk-progress-card';
    this.progressTextEl = doc.createElement('div');
    this.progressTextEl.textContent = defaultLoadingText;
    card.appendChild(this.progressTextEl);
    this.progressEl.appendChild(card);

    this.toastEl = doc.createElement('div');
    this.toastEl.className = 'xcad-sdk-toast';
    this.toastEl.setAttribute('data-xcad-tips', 'toast');

    stageEl.appendChild(this.progressEl);
    stageEl.appendChild(this.toastEl);
  }

  showProgress(message?: string, percent?: number): void {
    if (this.disposed) return;
    if (message !== undefined) {
      const pct =
        percent !== undefined && Number.isFinite(percent)
          ? ` (${Math.max(0, Math.min(100, Math.round(percent)))}%)`
          : '';
      this.progressTextEl.textContent = `${message}${pct}`;
    }
    this.progressEl.classList.add('is-open');
  }

  hide(): void {
    this.closeProgress();
    if (this.toastTimer !== null) {
      clearTimeout(this.toastTimer);
      this.toastTimer = null;
    }
    this.toastEl.classList.remove('is-open');
  }

  closeProgress(): void {
    this.progressEl.classList.remove('is-open');
  }

  showToast(message: string, durationMs = 2200): void {
    if (this.disposed) return;
    if (this.toastTimer !== null) {
      clearTimeout(this.toastTimer);
      this.toastTimer = null;
    }
    this.toastEl.textContent = message;
    this.toastEl.classList.add('is-open');
    if (durationMs > 0) {
      this.toastTimer = setTimeout(() => {
        this.toastTimer = null;
        this.toastEl.classList.remove('is-open');
      }, durationMs);
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.hide();
    this.progressEl.remove();
    this.toastEl.remove();
  }
}
