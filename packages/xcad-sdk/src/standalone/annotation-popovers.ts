import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadAnnotationAttachment,
  XCadStampCatalogItem,
  XCadStampData,
} from './types.js';

export const DEFAULT_SDK_STAMP_CATALOG: readonly XCadStampCatalogItem[] = [
  { id: 'approved', label: '合格', color: '#22c55e' },
  { id: 'revise', label: '修改', color: '#f59e0b' },
  { id: 'countersign', label: '会签', color: '#3b82f6' },
  { id: 'void', label: '作废', color: '#ef4444' },
  { id: 'custom', label: '竣工', color: '#06b6d4' },
  { id: 'urgent', label: '核定', color: '#a855f7' },
] as const;

function mk<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  cls?: string,
  text?: string,
  attrs?: Record<string, string>,
): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  }
  return node;
}

function mkBtn(
  doc: Document,
  cls: string,
  text: string,
  attrs: Record<string, string>,
  onClick: (ev: MouseEvent) => void,
): HTMLButtonElement {
  const b = mk(doc, 'button', cls, text, attrs);
  b.type = 'button';
  b.addEventListener('click', onClick);
  return b;
}

function clampPos(stageEl: HTMLElement, x: number, y: number, w: number, h: number): [number, number] {
  const sw = Math.max(w + 16, stageEl.clientWidth || 640);
  const sh = Math.max(h + 16, stageEl.clientHeight || 480);
  return [
    Math.max(10, Math.min(sw - w - 10, Math.round(x))),
    Math.max(10, Math.min(sh - h - 10, Math.round(y))),
  ];
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve) => {
    if (typeof FileReader === 'undefined') {
      resolve('');
      return;
    }
    const r = new FileReader();
    r.onload = () => resolve(String(r.result ?? ''));
    r.onerror = () => resolve('');
    r.readAsDataURL(file);
  });
}

export function resolveAttachmentSrc(att: XCadAnnotationAttachment): string {
  return att.imageUrl || att.image || '';
}

/**
 * Native DOM, zero-`window.prompt`, strictly `.xcad-sdk-stage`-scoped popovers for
 * text/review input, 6-stamp picker, multi-image photo-pin uploader, selection capsule, and lightbox.
 */
export class XCadAnnotationPopovers {
  private readonly stageEl: HTMLElement;
  private readonly doc: Document;
  private readonly strings: XCadSdkStrings;
  private activeCardEl: HTMLDivElement | null = null;
  private capsuleEl: HTMLDivElement | null = null;
  private lightboxEl: HTMLDivElement | null = null;

  constructor(stageEl: HTMLElement, strings: XCadSdkStrings) {
    this.stageEl = stageEl;
    this.doc = stageEl.ownerDocument ?? document;
    this.strings = strings;
  }

  hasOpenCard(): boolean {
    return this.activeCardEl !== null;
  }

  hasOpenLightbox(): boolean {
    return this.lightboxEl !== null;
  }

  closeCard(): void {
    this.activeCardEl?.remove();
    this.activeCardEl = null;
  }

  hideCapsule(): void {
    this.capsuleEl?.remove();
    this.capsuleEl = null;
  }

  closeLightbox(): void {
    this.lightboxEl?.remove();
    this.lightboxEl = null;
  }

  private openCard(kind: string, anchorPx: [number, number], h: number, title: string): HTMLDivElement {
    this.closeCard();
    const card = mk(this.doc, 'div', 'xcad-sdk-ann-card', undefined, { 'data-xcad-ann-popover': kind });
    const [left, top] = clampPos(this.stageEl, anchorPx[0] + 8, anchorPx[1] + 8, 264, h);
    card.style.left = `${left}px`;
    card.style.top = `${top}px`;
    card.appendChild(mk(this.doc, 'div', 'xcad-sdk-popover-title', title));
    this.activeCardEl = card;
    this.stageEl.appendChild(card);
    return card;
  }

  showSelectionCapsule(opts: {
    anchorPx: [number, number];
    showInspect: boolean;
    onInspect: () => void;
    onDelete: () => void;
  }): void {
    this.hideCapsule();
    const cap = mk(this.doc, 'div', 'xcad-sdk-ann-capsule', undefined, { 'data-xcad-ann-capsule': '1' });
    const [left, top] = clampPos(this.stageEl, opts.anchorPx[0] - 48, opts.anchorPx[1] - 42, 130, 36);
    cap.style.left = `${left}px`;
    cap.style.top = `${top}px`;
    if (opts.showInspect) {
      cap.appendChild(
        mkBtn(this.doc, 'xcad-sdk-btn', this.strings.annInspect, { 'data-xcad-ann-action': 'inspect' }, (ev) => {
          ev.stopPropagation();
          opts.onInspect();
        }),
      );
    }
    cap.appendChild(
      mkBtn(
        this.doc,
        'xcad-sdk-btn xcad-sdk-btn-danger',
        this.strings.annDelete,
        { 'data-xcad-ann-action': 'delete' },
        (ev) => {
          ev.stopPropagation();
          opts.onDelete();
        },
      ),
    );
    this.capsuleEl = cap;
    this.stageEl.appendChild(cap);
  }

  openTextCard(opts: {
    kind: 'text' | 'review';
    anchorPx: [number, number];
    title: string;
    placeholder: string;
    defaultText?: string;
    screenshotDataUrl?: string;
    onConfirm: (text: string) => void;
    onCancel: () => void;
  }): void {
    const card = this.openCard(opts.kind, opts.anchorPx, 180, opts.title);
    if (opts.screenshotDataUrl) {
      const img = mk(this.doc, 'img', 'xcad-sdk-photo-thumb', undefined, { 'data-xcad-ann-screenshot': '1' });
      img.src = opts.screenshotDataUrl;
      img.alt = opts.title;
      img.style.height = '84px';
      card.appendChild(img);
    }
    const input = mk(this.doc, 'input', 'xcad-sdk-input', undefined, { 'data-xcad-ann-text-input': '1' });
    input.type = 'text';
    input.placeholder = opts.placeholder;
    input.value = opts.defaultText ?? '';
    input.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter' && !ev.isComposing) {
        ev.preventDefault();
        const v = input.value;
        this.closeCard();
        opts.onConfirm(v);
      } else if (ev.key === 'Escape') {
        ev.preventDefault();
        this.closeCard();
        opts.onCancel();
      }
    });
    card.appendChild(input);

    const actions = mk(this.doc, 'div', 'xcad-sdk-ann-actions');
    actions.appendChild(
      mkBtn(this.doc, 'xcad-sdk-btn', this.strings.annCancel, { 'data-xcad-ann-cancel': '1' }, () => {
        this.closeCard();
        opts.onCancel();
      }),
    );
    actions.appendChild(
      mkBtn(
        this.doc,
        'xcad-sdk-btn xcad-sdk-btn-primary',
        this.strings.annConfirm,
        { 'data-xcad-ann-confirm': '1' },
        () => {
          const v = input.value;
          this.closeCard();
          opts.onConfirm(v);
        },
      ),
    );
    card.appendChild(actions);
    input.focus?.();
  }

  openStampPicker(opts: {
    anchorPx: [number, number];
    catalog?: readonly XCadStampCatalogItem[];
    onPick: (data: XCadStampData) => void;
    onCancel: () => void;
  }): void {
    const list = opts.catalog && opts.catalog.length > 0 ? opts.catalog : DEFAULT_SDK_STAMP_CATALOG;
    const card = this.openCard('stamp', opts.anchorPx, 160, this.strings.annStampTitle);
    const grid = mk(this.doc, 'div', 'xcad-sdk-stamp-grid');
    for (const item of list) {
      const btn = mkBtn(
        this.doc,
        'xcad-sdk-btn',
        item.label,
        { 'data-xcad-stamp-id': item.id, 'data-xcad-stamp-label': item.label },
        () => {
          this.closeCard();
          opts.onPick({
            stampPreset: item.id,
            stampTitle: item.label,
            ...(item.author ? { stampAuthor: item.author } : {}),
            ...(item.color ? { color: item.color } : {}),
            stampDate: new Date().toISOString().slice(0, 10),
          });
        },
      );
      if (item.color) {
        btn.style.borderColor = item.color;
        btn.style.color = item.color;
      }
      grid.appendChild(btn);
    }
    card.appendChild(grid);
    const actions = mk(this.doc, 'div', 'xcad-sdk-ann-actions');
    actions.appendChild(
      mkBtn(this.doc, 'xcad-sdk-btn', this.strings.annCancel, { 'data-xcad-ann-cancel': '1' }, () => {
        this.closeCard();
        opts.onCancel();
      }),
    );
    card.appendChild(actions);
  }

  openPhotoPinPicker(opts: {
    anchorPx: [number, number];
    onConfirm: (attachments: XCadAnnotationAttachment[], caption: string) => void;
    onCancel: () => void;
  }): void {
    const card = this.openCard('photo-pin', opts.anchorPx, 220, this.strings.annPhotoTitle);
    const picked: XCadAnnotationAttachment[] = [];
    const grid = mk(this.doc, 'div', 'xcad-sdk-photo-grid');
    let pendingReads = 0;

    const captionInput = mk(this.doc, 'input', 'xcad-sdk-input', undefined, { 'data-xcad-photo-caption': '1' });
    captionInput.type = 'text';
    captionInput.placeholder = this.strings.annPhotoCaption;

    const okBtn = mkBtn(
      this.doc,
      'xcad-sdk-btn xcad-sdk-btn-primary',
      this.strings.annConfirm,
      { 'data-xcad-ann-confirm': '1' },
      () => {
        if (pendingReads > 0) return;
        const cap = captionInput.value.trim();
        const out = picked.map((p) => ({ ...p }));
        this.closeCard();
        opts.onConfirm(out, cap);
      },
    );

    const fileInput = mk(this.doc, 'input', undefined, undefined, { 'data-xcad-photo-input': '1' });
    fileInput.type = 'file';
    fileInput.accept = 'image/*';
    fileInput.multiple = true;
    fileInput.addEventListener('change', () => {
      const files = fileInput.files ? Array.from(fileInput.files) : [];
      if (files.length === 0) return;
      pendingReads += 1;
      okBtn.disabled = true;
      void Promise.all(
        files.map(async (f) => ({
          imageUrl: await readFileAsDataUrl(f),
          caption: f.name,
        })),
      )
        .then((items) => {
          for (const it of items) {
            if (!it.imageUrl) continue;
            picked.push(it);
            const img = mk(this.doc, 'img', 'xcad-sdk-photo-thumb');
            img.src = it.imageUrl;
            img.alt = it.caption ?? '';
            grid.appendChild(img);
          }
        })
        .finally(() => {
          pendingReads = Math.max(0, pendingReads - 1);
          okBtn.disabled = pendingReads > 0;
        });
    });

    card.appendChild(fileInput);
    card.appendChild(grid);
    card.appendChild(captionInput);
    const actions = mk(this.doc, 'div', 'xcad-sdk-ann-actions');
    actions.appendChild(
      mkBtn(this.doc, 'xcad-sdk-btn', this.strings.annCancel, { 'data-xcad-ann-cancel': '1' }, () => {
        this.closeCard();
        opts.onCancel();
      }),
    );
    actions.appendChild(okBtn);
    card.appendChild(actions);
  }

  openPhotoLightbox(
    attachments: readonly XCadAnnotationAttachment[],
    startIndex = 0,
    fallbackTitle = '',
  ): void {
    if (attachments.length === 0) return;
    this.closeLightbox();
    let idx = Math.max(0, Math.min(attachments.length - 1, startIndex));

    const backdrop = mk(this.doc, 'div', 'xcad-sdk-lightbox', undefined, { 'data-xcad-ann-lightbox': '1' });
    backdrop.addEventListener('click', (ev) => {
      if (ev.target === backdrop) this.closeLightbox();
    });
    const card = mk(this.doc, 'div', 'xcad-sdk-lightbox-card');
    const topRow = mk(this.doc, 'div', 'xcad-sdk-row');
    topRow.style.justifyContent = 'space-between';
    const titleEl = mk(this.doc, 'span');
    topRow.appendChild(titleEl);
    topRow.appendChild(
      mkBtn(this.doc, 'xcad-sdk-btn', '×', { 'data-xcad-lightbox-close': '1' }, () => this.closeLightbox()),
    );
    card.appendChild(topRow);

    const img = mk(this.doc, 'img', 'xcad-sdk-lightbox-img', undefined, { 'data-xcad-lightbox-img': '1' });
    card.appendChild(img);

    const syncSlide = () => {
      const cur = attachments[idx]!;
      img.src = resolveAttachmentSrc(cur);
      img.alt = cur.caption ?? fallbackTitle;
      titleEl.textContent = `${cur.caption || fallbackTitle || this.strings.annPhotoTitle} (${idx + 1}/${attachments.length})`;
    };

    if (attachments.length > 1) {
      const nav = mk(this.doc, 'div', 'xcad-sdk-ann-actions');
      nav.appendChild(
        mkBtn(this.doc, 'xcad-sdk-btn', '‹', { 'data-xcad-lightbox-prev': '1' }, () => {
          idx = (idx - 1 + attachments.length) % attachments.length;
          syncSlide();
        }),
      );
      nav.appendChild(
        mkBtn(this.doc, 'xcad-sdk-btn', '›', { 'data-xcad-lightbox-next': '1' }, () => {
          idx = (idx + 1) % attachments.length;
          syncSlide();
        }),
      );
      card.appendChild(nav);
    }

    syncSlide();
    backdrop.appendChild(card);
    this.lightboxEl = backdrop;
    this.stageEl.appendChild(backdrop);
  }

  dispose(): void {
    this.closeCard();
    this.hideCapsule();
    this.closeLightbox();
  }
}
