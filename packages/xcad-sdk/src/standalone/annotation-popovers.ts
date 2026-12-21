import type { MarkupTextBorderStyle, StampPresetId } from '../markup/types.js';
import { createRemixIconSvg } from './icons.js';
import type { XCadSdkStrings } from './i18n.js';
import type { XCadAnnotationAttachment, XCadStampCatalogItem, XCadStampData } from './types.js';

const SVG_NS = 'http://www.w3.org/2000/svg';

export const DEFAULT_SDK_STAMP_CATALOG: readonly XCadStampCatalogItem[] = [
  { id: 'approved', label: '合格', color: '#22c55e' },
  { id: 'revise', label: '修改', color: '#f59e0b' },
  { id: 'countersign', label: '会签', color: '#3b82f6' },
  { id: 'void', label: '作废', color: '#ef4444' },
  { id: 'custom', label: '竣工', color: '#06b6d4' },
  { id: 'urgent', label: '核定', color: '#a855f7' },
] as const;

function createEl<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  className?: string,
  text?: string,
  attrs?: Record<string, string>,
): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  if (attrs) {
    for (const [key, val] of Object.entries(attrs)) {
      node.setAttribute(key, val);
    }
  }
  return node;
}

function createButton(
  doc: Document,
  className: string,
  text: string,
  attrs: Record<string, string>,
  onClick: (ev: MouseEvent) => void,
): HTMLButtonElement {
  const button = createEl(doc, 'button', className, text, attrs);
  button.type = 'button';
  button.addEventListener('click', onClick);
  return button;
}

const clamp = (value: number, min: number, max: number): number =>
  Math.min(Math.max(min, value), Math.max(min, max));

function clampPosition(
  stageEl: HTMLElement,
  x: number,
  y: number,
  width: number,
  height: number,
): [number, number] {
  const stageW = Math.max(width + 16, stageEl.clientWidth || 640);
  const stageH = Math.max(height + 16, stageEl.clientHeight || 480);
  return [
    Math.round(clamp(x, 10, stageW - width - 10)),
    Math.round(clamp(y, 10, stageH - height - 10)),
  ];
}

function measureInlineTextMetrics(
  text: string,
  placeholder: string,
  fontPx: number,
  borderStyle: MarkupTextBorderStyle,
  stageWidth: number,
): { widthPx: number; heightPx: number; lineCount: number } {
  const lines = (text || placeholder).split(/\r?\n/);
  let maxWidth = 0;
  for (const line of lines) {
    let lineWidth = 0;
    for (const ch of line) {
      lineWidth += ch.charCodeAt(0) > 0x7f ? fontPx * 1.05 : fontPx * 0.64;
    }
    if (lineWidth > maxWidth) maxWidth = Math.ceil(lineWidth);
  }
  const padX = borderStyle === 'no-border' ? 28 : 34;
  const availW = Math.max(40, stageWidth - 24);
  const maxEditorW = Math.min(availW, Math.max(Math.min(220, availW), stageWidth - 120));
  const minEditorW = Math.min(120, maxEditorW);
  const widthPx = Math.min(maxEditorW, Math.max(minEditorW, maxWidth + padX));
  const lineCount = Math.max(1, lines.length);
  const heightPx = lineCount * Math.max(18, Math.round(fontPx * 1.35)) + 12;
  return { widthPx, heightPx, lineCount };
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve) => {
    if (typeof FileReader === 'undefined') {
      resolve('');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => resolve('');
    reader.readAsDataURL(file);
  });
}

export const resolveAttachmentSrc = (att: XCadAnnotationAttachment): string =>
  att.imageUrl || att.image || '';

function createSvgNode(doc: Document, tag: string, attrs: Record<string, string>): SVGElement {
  const node = doc.createElementNS(SVG_NS, tag);
  for (const [key, val] of Object.entries(attrs)) {
    node.setAttribute(key, val);
  }
  return node;
}

/** Builds a pure geometric vector preview SVG for a stamp preset card. */
export function createStampPreviewSvg(doc: Document, item: XCadStampCatalogItem): SVGSVGElement {
  const svg = createSvgNode(doc, 'svg', {
    viewBox: '0 0 40 40',
    fill: 'none',
    'aria-hidden': 'true',
    class: 'xcad-sdk-stamp-svg',
  }) as SVGSVGElement;
  svg.style.color = item.color || 'currentColor';
  svg.appendChild(
    createSvgNode(doc, 'path', {
      d: 'M20 3a17 17 0 1 0 0 34a17 17 0 1 0 0-34M20 6a14 14 0 1 0 0 28a14 14 0 1 0 0-28M7 15h26M7 25h26',
      stroke: 'currentColor',
      'stroke-width': '1.2',
    }),
  );
  svg.appendChild(createSvgNode(doc, 'circle', { cx: '20', cy: '10', r: '2', fill: 'currentColor' }));
  const label = createSvgNode(doc, 'text', {
    x: '20',
    y: '22.5',
    'text-anchor': 'middle',
    'font-size': '8',
    fill: 'currentColor',
  });
  label.textContent = item.label.slice(0, 4);
  svg.appendChild(label);
  return svg;
}

export function buildStampGrid(
  doc: Document,
  catalog: readonly XCadStampCatalogItem[] | undefined,
  selectedId: StampPresetId | null | undefined,
  onPick: (data: XCadStampData) => void,
): HTMLDivElement {
  const items = catalog?.length ? catalog : DEFAULT_SDK_STAMP_CATALOG;
  const grid = createEl(doc, 'div', 'xcad-sdk-stamp-grid');
  for (const item of items) {
    const isActive = selectedId === item.id;
    const card = createEl(
      doc,
      'button',
      `xcad-sdk-stamp-card${isActive ? ' is-active' : ''}`,
      undefined,
      {
        'aria-pressed': String(isActive),
        'data-xcad-stamp-id': item.id,
        'data-xcad-stamp-label': item.label,
      },
    );
    card.type = 'button';
    card.appendChild(createStampPreviewSvg(doc, item));
    card.appendChild(createEl(doc, 'span', undefined, item.label));
    card.addEventListener('click', () =>
      onPick({
        stampPreset: item.id,
        stampTitle: item.label,
        ...(item.author ? { stampAuthor: item.author } : {}),
        ...(item.color ? { color: item.color } : {}),
        stampDate: new Date().toISOString().slice(0, 10),
      }),
    );
    grid.appendChild(card);
  }
  return grid;
}

export interface InlineEditorLayout {
  widthPx: number;
  heightPx: number;
  leftPx: number;
  topPx: number;
}

export interface InlineTextEditorOptions {
  kind: 'text' | 'leader' | 'review';
  anchorPx: [number, number];
  align: 'center' | 'left' | 'right' | 'top-left';
  placeholder: string;
  defaultText?: string;
  colorHex: string;
  borderStyle: MarkupTextBorderStyle;
  fontPx?: number;
  onChange?: (text: string, boxPx: InlineEditorLayout) => void;
  onConfirm: (text: string, boxPx: InlineEditorLayout) => void;
  onCancel: () => void;
}

function layoutInlineEditor(
  stageEl: HTMLElement,
  wrapEl: HTMLDivElement,
  textareaEl: HTMLTextAreaElement,
  opts: InlineTextEditorOptions,
): InlineEditorLayout {
  const fontPx = Math.max(12, Math.min(28, Math.round(opts.fontPx ?? 14)));
  const stageW = stageEl.clientWidth > 0 ? stageEl.clientWidth : 800;
  const stageH = stageEl.clientHeight > 0 ? stageEl.clientHeight : 600;
  const metrics = measureInlineTextMetrics(
    textareaEl.value,
    opts.placeholder,
    fontPx,
    opts.borderStyle,
    stageW,
  );
  const availH = Math.max(24, stageH - 24);
  const effHeightPx = Math.min(availH, metrics.heightPx);
  wrapEl.setAttribute('data-border-style', opts.borderStyle);
  textareaEl.setAttribute('data-border-style', opts.borderStyle);
  textareaEl.setAttribute('rows', String(metrics.lineCount));
  textareaEl.style.width = `${metrics.widthPx}px`;
  textareaEl.style.fontSize = `${fontPx}px`;
  textareaEl.style.color = opts.colorHex;
  textareaEl.style.caretColor = opts.colorHex;
  if (opts.borderStyle === 'bottom-border') {
    textareaEl.style.borderBottomColor = opts.colorHex;
  } else {
    textareaEl.style.borderColor = opts.colorHex;
  }
  if (typeof textareaEl.scrollHeight === 'number' && textareaEl.scrollHeight > 0) {
    textareaEl.style.height = 'auto';
    textareaEl.style.height = `${Math.min(availH, Math.max(effHeightPx, textareaEl.scrollHeight))}px`;
  } else {
    textareaEl.style.height = `${effHeightPx}px`;
  }
  const [anchorX, anchorY] = opts.anchorPx;
  const padX = Math.min(12, Math.max(2, Math.floor((stageW - metrics.widthPx) * 0.5)));
  const padY = Math.min(12, Math.max(2, Math.floor((stageH - effHeightPx) * 0.5)));
  const halfW = metrics.widthPx * 0.5;
  const halfH = effHeightPx * 0.5;
  const align = opts.align;
  const leftPx =
    align === 'center'
      ? clamp(anchorX, padX + halfW, stageW - padX - halfW)
      : align === 'right'
        ? clamp(anchorX - 4, padX + metrics.widthPx, stageW - padX)
        : clamp(align === 'left' ? anchorX + 4 : anchorX, padX, stageW - padX - metrics.widthPx);
  const topPx =
    align === 'top-left'
      ? clamp(anchorY, padY, stageH - padY - effHeightPx)
      : clamp(anchorY, padY + halfH, stageH - padY - halfH);
  const roundedLeft = Math.round(leftPx);
  const roundedTop = Math.round(topPx);
  wrapEl.style.left = `${roundedLeft}px`;
  wrapEl.style.top = `${roundedTop}px`;
  wrapEl.style.transform =
    align === 'center'
      ? 'translate(-50%,-50%)'
      : align === 'left'
        ? 'translate(0,-50%)'
        : align === 'right'
          ? 'translate(-100%,-50%)'
          : 'none';
  return {
    widthPx: metrics.widthPx,
    heightPx: effHeightPx,
    leftPx: roundedLeft,
    topPx: roundedTop,
  };
}

/** Manages in-place frameless text editors, stamp/photo pickers, selection capsules, and photo lightbox. */
export class XCadAnnotationPopovers {
  private readonly _stageEl: HTMLElement;
  private readonly _doc: Document;
  private readonly _strings: XCadSdkStrings;
  private _cardEl: HTMLDivElement | null = null;
  private _inlineWrapEl: HTMLDivElement | null = null;
  private _inlineTextareaEl: HTMLTextAreaElement | null = null;
  private _inlineOpts: InlineTextEditorOptions | null = null;
  private _activeCancel: (() => void) | null = null;
  private _capsuleEl: HTMLDivElement | null = null;
  private _lightboxEl: HTMLDivElement | null = null;

  constructor(stageEl: HTMLElement, strings: XCadSdkStrings) {
    this._stageEl = stageEl;
    this._doc = stageEl.ownerDocument ?? document;
    this._strings = strings;
  }

  hasOpenCard(): boolean {
    return this._cardEl !== null || this._inlineWrapEl !== null;
  }

  hasOpenInlineEditor(): boolean {
    return this._inlineWrapEl !== null;
  }

  hasOpenLightbox(): boolean {
    return this._lightboxEl !== null;
  }

  closeCard(): void {
    this._cardEl?.remove();
    this._inlineWrapEl?.remove();
    this._cardEl = null;
    this._inlineWrapEl = null;
    this._inlineTextareaEl = null;
    this._inlineOpts = null;
    this._activeCancel = null;
  }

  cancelOpenCard(): boolean {
    const cancelFn = this._activeCancel;
    if (!cancelFn) return false;
    this.closeCard();
    cancelFn();
    return true;
  }

  hideCapsule(): void {
    this._capsuleEl?.remove();
    this._capsuleEl = null;
  }

  closeLightbox(): void {
    this._lightboxEl?.remove();
    this._lightboxEl = null;
  }

  private _positionEl(node: HTMLElement, x: number, y: number, w: number, h: number): void {
    const [left, top] = clampPosition(this._stageEl, x, y, w, h);
    node.style.left = `${left}px`;
    node.style.top = `${top}px`;
  }

  private _openCard(kind: string, anchor: [number, number], height: number, title: string): HTMLDivElement {
    this.closeCard();
    const card = createEl(this._doc, 'div', 'xcad-sdk-ann-card', undefined, {
      'data-xcad-ann-popover': kind,
    });
    this._positionEl(card, anchor[0] + 8, anchor[1] + 8, 264, height);
    card.appendChild(createEl(this._doc, 'div', 'xcad-sdk-popover-title', title));
    this._stageEl.appendChild(card);
    this._cardEl = card;
    return card;
  }

  showSelectionCapsule(opts: {
    anchorPx: [number, number];
    showInspect: boolean;
    onInspect: () => void;
    onDelete: () => void;
  }): void {
    this.hideCapsule();
    const capsule = createEl(this._doc, 'div', 'xcad-sdk-ann-capsule', undefined, {
      'data-xcad-ann-capsule': '1',
    });
    this._positionEl(capsule, opts.anchorPx[0] - 48, opts.anchorPx[1] - 42, 130, 36);
    if (opts.showInspect) {
      capsule.appendChild(
        createButton(
          this._doc,
          'xcad-sdk-btn',
          this._strings.annInspect,
          { 'data-xcad-ann-action': 'inspect' },
          (ev) => {
            ev.stopPropagation();
            opts.onInspect();
          },
        ),
      );
    }
    capsule.appendChild(
      createButton(
        this._doc,
        'xcad-sdk-btn xcad-sdk-btn-danger',
        this._strings.annDelete,
        { 'data-xcad-ann-action': 'delete' },
        (ev) => {
          ev.stopPropagation();
          opts.onDelete();
        },
      ),
    );
    this._stageEl.appendChild(capsule);
    this._capsuleEl = capsule;
  }

  openInlineTextEditor(opts: InlineTextEditorOptions): InlineEditorLayout {
    this.closeCard();
    const wrap = createEl(this._doc, 'div', 'xcad-sdk-inline-editor', undefined, {
      'data-xcad-inline-editor': opts.kind,
      'data-border-style': opts.borderStyle,
    });
    const textarea = createEl(this._doc, 'textarea', 'xcad-sdk-inline-textarea', undefined, {
      'data-xcad-ann-text-input': '1',
      'data-border-style': opts.borderStyle,
      'aria-label': opts.placeholder,
    });
    textarea.placeholder = opts.placeholder;
    textarea.value = opts.defaultText ?? '';
    textarea.setAttribute('wrap', 'off');

    const syncLayout = () => layoutInlineEditor(this._stageEl, wrap, textarea, opts);
    textarea.addEventListener('input', () => opts.onChange?.(textarea.value, syncLayout()));
    textarea.addEventListener('keydown', (ev) => {
      if (ev.isComposing || (ev as { keyCode?: number }).keyCode === 229) {
        if (ev.key === 'Escape') ev.stopPropagation();
        return;
      }
      if (ev.key === 'Enter' && !ev.shiftKey) {
        ev.preventDefault();
        ev.stopPropagation();
        const box = syncLayout();
        const textValue = textarea.value;
        this.closeCard();
        opts.onConfirm(textValue, box);
      } else if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        this.closeCard();
        opts.onCancel();
      }
    });

    wrap.appendChild(textarea);
    this._inlineWrapEl = wrap;
    this._inlineTextareaEl = textarea;
    this._inlineOpts = opts;
    this._activeCancel = opts.onCancel;
    this._stageEl.appendChild(wrap);
    const initialBox = syncLayout();
    textarea.focus?.();
    return initialBox;
  }

  updateInlineEditorStyle(update: {
    anchorPx?: [number, number];
    colorHex?: string;
    borderStyle?: MarkupTextBorderStyle;
  }): InlineEditorLayout | null {
    if (!this._inlineWrapEl || !this._inlineTextareaEl || !this._inlineOpts) return null;
    if (update.anchorPx) this._inlineOpts.anchorPx = update.anchorPx;
    if (update.colorHex) this._inlineOpts.colorHex = update.colorHex;
    if (update.borderStyle) this._inlineOpts.borderStyle = update.borderStyle;
    return layoutInlineEditor(this._stageEl, this._inlineWrapEl, this._inlineTextareaEl, this._inlineOpts);
  }

  openStampPicker(opts: {
    anchorPx: [number, number];
    collinearTopPx?: number;
    selectedId?: StampPresetId | null;
    catalog?: readonly XCadStampCatalogItem[];
    onPick: (data: XCadStampData) => void;
    onCancel: () => void;
  }): void {
    const doc = this._doc;
    const s = this._strings;
    this.closeCard();
    const isCollinear = typeof opts.collinearTopPx === 'number';
    const card = createEl(
      doc,
      'div',
      isCollinear ? 'xcad-sdk-stamp-popover' : 'xcad-sdk-ann-card',
      undefined,
      {
        'data-xcad-ann-popover': 'stamp',
        'data-xcad-stamp-popover': '1',
      },
    );
    if (isCollinear) {
      card.style.top = `${opts.collinearTopPx}px`;
    } else {
      this._positionEl(card, opts.anchorPx[0] + 8, opts.anchorPx[1] + 8, 260, 200);
    }
    const header = createEl(doc, 'div', 'xcad-sdk-popover-header');
    const titleWrap = createEl(doc, 'div', 'xcad-sdk-popover-title-wrap');
    titleWrap.appendChild(createRemixIconSvg(doc, 'stamp', 'xcad-sdk-popover-title-icon'));
    titleWrap.appendChild(createEl(doc, 'div', 'xcad-sdk-popover-title', s.annStampTitle));
    const closeBtn = createButton(
      doc,
      'xcad-sdk-icon-btn',
      '',
      { 'aria-label': s.close, 'data-xcad-ann-cancel': '1' },
      () => {
        this.closeCard();
        opts.onCancel();
      },
    );
    closeBtn.appendChild(createRemixIconSvg(doc, 'close'));
    header.appendChild(titleWrap);
    header.appendChild(closeBtn);
    card.appendChild(header);
    card.appendChild(
      buildStampGrid(doc, opts.catalog, opts.selectedId, (data) => {
        this.closeCard();
        opts.onPick(data);
      }),
    );
    this._stageEl.appendChild(card);
    this._cardEl = card;
    this._activeCancel = opts.onCancel;
  }

  openPhotoPinPicker(opts: {
    anchorPx: [number, number];
    onConfirm: (attachments: XCadAnnotationAttachment[], caption: string) => void;
    onCancel: () => void;
  }): void {
    const doc = this._doc;
    const s = this._strings;
    const card = this._openCard('photo-pin', opts.anchorPx, 220, s.annPhotoTitle);
    this._activeCancel = opts.onCancel;
    const picked: XCadAnnotationAttachment[] = [];
    const thumbGrid = createEl(doc, 'div', 'xcad-sdk-photo-grid');
    let pendingReads = 0;

    const captionInput = createEl(doc, 'input', 'xcad-sdk-input', undefined, {
      'data-xcad-photo-caption': '1',
    });
    captionInput.type = 'text';
    captionInput.placeholder = s.annPhotoCaption;

    const confirmBtn = createButton(
      doc,
      'xcad-sdk-btn xcad-sdk-btn-primary',
      s.annConfirm,
      { 'data-xcad-ann-confirm': '1' },
      () => {
        if (pendingReads > 0) return;
        const result = picked.map((item) => ({ ...item }));
        this.closeCard();
        opts.onConfirm(result, captionInput.value.trim());
      },
    );

    const fileInput = createEl(doc, 'input', undefined, undefined, {
      'data-xcad-photo-input': '1',
    });
    fileInput.type = 'file';
    fileInput.accept = 'image/*';
    fileInput.multiple = true;
    fileInput.addEventListener('change', () => {
      const files = fileInput.files ? Array.from(fileInput.files) : [];
      if (!files.length) return;
      pendingReads += 1;
      confirmBtn.disabled = true;
      void Promise.all(files.map(async (f) => ({ imageUrl: await readFileAsDataUrl(f), caption: f.name })))
        .then((items) => {
          for (const item of items) {
            if (!item.imageUrl) continue;
            picked.push(item);
            const img = createEl(doc, 'img', 'xcad-sdk-photo-thumb');
            img.src = item.imageUrl;
            img.alt = item.caption ?? '';
            thumbGrid.appendChild(img);
          }
        })
        .finally(() => {
          pendingReads = Math.max(0, pendingReads - 1);
          confirmBtn.disabled = pendingReads > 0;
        });
    });

    const actions = createEl(doc, 'div', 'xcad-sdk-ann-actions');
    actions.appendChild(
      createButton(doc, 'xcad-sdk-btn', s.annCancel, { 'data-xcad-ann-cancel': '1' }, () => {
        this.closeCard();
        opts.onCancel();
      }),
    );
    actions.appendChild(confirmBtn);
    for (const child of [fileInput, thumbGrid, captionInput, actions]) {
      card.appendChild(child);
    }
  }

  openPhotoLightbox(
    attachments: readonly XCadAnnotationAttachment[],
    startIndex = 0,
    fallbackTitle = '',
  ): void {
    if (!attachments.length) return;
    const doc = this._doc;
    const s = this._strings;
    this.closeLightbox();
    let currentIdx = clamp(startIndex, 0, attachments.length - 1);

    const backdrop = createEl(doc, 'div', 'xcad-sdk-lightbox', undefined, {
      'data-xcad-ann-lightbox': '1',
    });
    backdrop.addEventListener('click', (ev) => {
      if (ev.target === backdrop) this.closeLightbox();
    });
    const card = createEl(doc, 'div', 'xcad-sdk-lightbox-card');
    const headerRow = createEl(doc, 'div', 'xcad-sdk-row');
    headerRow.style.justifyContent = 'space-between';
    const titleEl = createEl(doc, 'span');
    headerRow.appendChild(titleEl);
    headerRow.appendChild(
      createButton(doc, 'xcad-sdk-btn', '×', { 'data-xcad-lightbox-close': '1' }, () =>
        this.closeLightbox(),
      ),
    );
    card.appendChild(headerRow);

    const imgEl = createEl(doc, 'img', 'xcad-sdk-lightbox-img', undefined, {
      'data-xcad-lightbox-img': '1',
    });
    card.appendChild(imgEl);

    const renderCurrent = () => {
      const current = attachments[currentIdx]!;
      imgEl.src = resolveAttachmentSrc(current);
      imgEl.alt = current.caption ?? fallbackTitle;
      titleEl.textContent = `${current.caption || fallbackTitle || s.annPhotoTitle} (${currentIdx + 1}/${attachments.length})`;
    };

    if (attachments.length > 1) {
      const navRow = createEl(doc, 'div', 'xcad-sdk-ann-actions');
      navRow.appendChild(
        createButton(doc, 'xcad-sdk-btn', '‹', { 'data-xcad-lightbox-prev': '1' }, () => {
          currentIdx = (currentIdx - 1 + attachments.length) % attachments.length;
          renderCurrent();
        }),
      );
      navRow.appendChild(
        createButton(doc, 'xcad-sdk-btn', '›', { 'data-xcad-lightbox-next': '1' }, () => {
          currentIdx = (currentIdx + 1) % attachments.length;
          renderCurrent();
        }),
      );
      card.appendChild(navRow);
    }

    renderCurrent();
    backdrop.appendChild(card);
    this._stageEl.appendChild(backdrop);
    this._lightboxEl = backdrop;
  }

  dispose(): void {
    this.closeCard();
    this.hideCapsule();
    this.closeLightbox();
  }
}
