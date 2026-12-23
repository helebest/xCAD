import type { MarkupTextBorderStyle, StampPresetId } from '../markup/types.js';
import { createDomEl } from './hud.js';
import { createRemixIconSvg } from './icons.js';
import type { XCadSdkStrings } from './i18n.js';
import type { XCadAnnotationAttachment, XCadStampCatalogItem, XCadStampData } from './types.js';

const SVG_NS = 'http://www.w3.org/2000/svg';

export const DEFAULT_SDK_STAMP_CATALOG: readonly XCadStampCatalogItem[] = (
  [
    ['approved', '合格', '#22c55e'],
    ['revise', '修改', '#f59e0b'],
    ['countersign', '会签', '#3b82f6'],
    ['void', '作废', '#ef4444'],
    ['custom', '竣工', '#06b6d4'],
    ['urgent', '核定', '#a855f7'],
  ] as const
).map(([id, label, color]) => ({ id, label, color }));

const createEl = <K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  className?: string,
  text?: string,
  attrs?: Record<string, string>,
  children?: readonly (Node | string | null | undefined)[],
): HTMLElementTagNameMap[K] =>
  createDomEl(doc, tag, className, attrs, children ?? (text !== undefined ? [text] : undefined));

function createButton(
  doc: Document,
  className: string,
  text: string | undefined,
  attrs: Record<string, string>,
  onClick: (ev: MouseEvent) => void,
  children?: readonly (Node | string | null | undefined)[],
): HTMLButtonElement {
  const b = createEl(doc, 'button', className, text, attrs, children);
  b.type = 'button';
  b.addEventListener('click', onClick);
  return b;
}

const clamp = (value: number, min: number, max: number): number =>
  Math.min(Math.max(min, value), Math.max(min, max));

export const clampFontPx = (px: number, min = 10): number => clamp(Math.round(px), min, 48);

const MARKUP_FONT = '"Inter","Noto Sans SC","PingFang SC","Microsoft YaHei",system-ui,sans-serif';

export const makeMarkupFont = (sizePx: number, weight = 500, minPx = 10): string =>
  `${weight} ${clampFontPx(sizePx, minPx)}px ${MARKUP_FONT}`;

let lastDoc: Document | null = null;
let lastCtx: CanvasRenderingContext2D | null = null;

export function getMeasureScratchCtx(doc?: Document | null): CanvasRenderingContext2D | null {
  const d = doc ?? (typeof document !== 'undefined' ? document : null);
  if (!d) return null;
  if (d !== lastDoc) {
    lastDoc = d;
    lastCtx = null;
    try {
      const c = d.createElement('canvas')?.getContext?.('2d');
      if (c && typeof c.measureText === 'function') lastCtx = c;
    } catch {
      // Headless DOM fallback.
    }
  }
  return lastCtx;
}

export function measureMultilineTextPx(
  lines: readonly string[],
  fontPx: number,
  ctx?: CanvasRenderingContext2D | null,
  minPx = 10,
): { _w: number; _h: number; _lh: number } {
  const _lh = Math.max(minPx > 9 ? 14 : Math.round(minPx * 1.25), Math.round(fontPx * 1.32));
  let maxW = 0;
  const ok = Boolean(ctx && typeof ctx.measureText === 'function');
  if (ok) {
    ctx!.save?.();
    ctx!.font = makeMarkupFont(fontPx, 500, minPx);
  }
  for (const line of lines) {
    let w = 0;
    if (ok) w = ctx!.measureText(line).width;
    else for (const ch of line) w += ch.charCodeAt(0) > 0x7f ? fontPx * 1.02 : fontPx * 0.62;
    maxW = Math.max(maxW, Math.ceil(w));
  }
  if (ok) ctx!.restore?.();
  return { _w: Math.max(fontPx * 2, maxW), _h: Math.max(_lh, lines.length * _lh), _lh };
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve) => {
    if (typeof FileReader === 'undefined') return resolve('');
    const r = new FileReader();
    r.onload = () => resolve(String(r.result ?? ''));
    r.onerror = () => resolve('');
    r.readAsDataURL(file);
  });
}

export const resolveAttachmentSrc = (att: XCadAnnotationAttachment): string =>
  att.imageUrl || att.image || '';

function createSvgNode(
  doc: Document,
  tag: string,
  attrs: Record<string, string>,
  text?: string,
): SVGElement {
  const n = doc.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  if (text !== undefined) n.textContent = text;
  return n;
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
  for (const [tag, attrs, txt] of [
    [
      'path',
      {
        d: 'M20 3a17 17 0 1 0 0 34a17 17 0 1 0 0-34M20 6a14 14 0 1 0 0 28a14 14 0 1 0 0-28M7 15h26M7 25h26',
        stroke: 'currentColor',
        'stroke-width': '1.2',
      },
    ],
    ['circle', { cx: '20', cy: '10', r: '2', fill: 'currentColor' }],
    ['text', { x: '20', y: '22.5', 'text-anchor': 'middle', 'font-size': '8', fill: 'currentColor' }, item.label.slice(0, 4)],
  ] as const) {
    svg.appendChild(createSvgNode(doc, tag, attrs, txt));
  }
  return svg;
}

export function buildStampGrid(
  doc: Document,
  catalog: readonly XCadStampCatalogItem[] | undefined,
  selectedId: StampPresetId | null | undefined,
  onPick: (data: XCadStampData) => void,
): HTMLDivElement {
  const items = catalog?.length ? catalog : DEFAULT_SDK_STAMP_CATALOG;
  return createEl(
    doc,
    'div',
    'xcad-sdk-stamp-grid',
    undefined,
    undefined,
    items.map((item) => {
      const active = selectedId === item.id;
      return createButton(
        doc,
        `xcad-sdk-stamp-card${active ? ' is-active' : ''}`,
        undefined,
        {
          'aria-pressed': String(active),
          'data-xcad-stamp-id': item.id,
          'data-xcad-stamp-label': item.label,
        },
        () =>
          onPick({
            stampPreset: item.id,
            stampTitle: item.label,
            ...(item.author ? { stampAuthor: item.author } : {}),
            ...(item.color ? { color: item.color } : {}),
            stampDate: new Date().toISOString().slice(0, 10),
          }),
        [createStampPreviewSvg(doc, item), createEl(doc, 'span', undefined, item.label)],
      );
    }),
  );
}

export interface InlineEditorLayout {
  _w: number;
  _h: number;
  _l: number;
  _t: number;
}

export interface InlineTextEditorOptions {
  _kind: 'text' | 'leader' | 'review';
  _anchor: [number, number];
  _align: 'center' | 'left' | 'right' | 'top-left';
  _placeholder: string;
  _defaultText?: string;
  _color: string;
  _textColor?: string;
  _border: MarkupTextBorderStyle;
  _fontPx?: number;
  _onChange?: (text: string, boxPx: InlineEditorLayout) => void;
  _onConfirm: (text: string, boxPx: InlineEditorLayout) => void;
  _onCancel: () => void;
}

function layoutInlineEditor(
  stageEl: HTMLElement,
  wrapEl: HTMLDivElement,
  textareaEl: HTMLTextAreaElement,
  opts: InlineTextEditorOptions,
): InlineEditorLayout {
  const fontPx = clampFontPx(opts._fontPx ?? 18);
  const stageW = stageEl.clientWidth || 800;
  const stageH = stageEl.clientHeight || 600;
  const hasText = textareaEl.value.length > 0;
  const lines = (hasText ? textareaEl.value : opts._placeholder).split(/\r?\n/);
  const availW = Math.max(40, stageW - 24);
  const maxW = Math.min(availW, Math.max(Math.min(220, availW), stageW - 120));
  const _w = clamp(
    measureMultilineTextPx(lines, fontPx, getMeasureScratchCtx(stageEl.ownerDocument))._w +
      (opts._border === 'no-border' ? 14 : 20),
    Math.min(hasText ? 40 : 120, maxW),
    maxW,
  );
  const n = Math.max(1, lines.length);
  const availH = Math.max(24, stageH - 24);
  const _h = Math.min(availH, n * Math.max(18, Math.round(fontPx * 1.35)) + 12);
  const st = textareaEl.style;
  wrapEl.setAttribute('data-border-style', opts._border);
  textareaEl.setAttribute('data-border-style', opts._border);
  textareaEl.setAttribute('rows', String(n));
  st.width = `${_w}px`;
  st.fontSize = `${fontPx}px`;
  st.color = opts._textColor ?? opts._color;
  st.caretColor = opts._color;
  if (opts._border === 'bottom-border') st.borderBottomColor = opts._color;
  else st.borderColor = opts._color;
  if (textareaEl.scrollHeight > 0) {
    st.height = 'auto';
    st.height = `${Math.min(availH, Math.max(_h, textareaEl.scrollHeight))}px`;
  } else {
    st.height = `${_h}px`;
  }
  const [ax, ay] = opts._anchor;
  const px = clamp(Math.floor((stageW - _w) * 0.5), 2, 12);
  const py = clamp(Math.floor((stageH - _h) * 0.5), 2, 12);
  const align = opts._align;
  const _l = Math.round(
    align === 'center'
      ? clamp(ax, px + _w * 0.5, stageW - px - _w * 0.5)
      : align === 'right'
        ? clamp(ax - 4, px + _w, stageW - px)
        : clamp(align === 'left' ? ax + 4 : ax, px, stageW - px - _w),
  );
  const _t = Math.round(
    align === 'top-left'
      ? clamp(ay, py, stageH - py - _h)
      : clamp(ay, py + _h * 0.5, stageH - py - _h * 0.5),
  );
  wrapEl.style.left = `${_l}px`;
  wrapEl.style.top = `${_t}px`;
  wrapEl.style.transform =
    align === 'top-left'
      ? 'none'
      : `translate(${align === 'center' ? '-50%' : align === 'right' ? '-100%' : '0'},-50%)`;
  return { _w, _h, _l, _t };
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

  _hasOpenCard(): boolean {
    return this._cardEl !== null || this._inlineWrapEl !== null;
  }

  _hasOpenInlineEditor(): boolean {
    return this._inlineWrapEl !== null;
  }

  _hasOpenLightbox(): boolean {
    return this._lightboxEl !== null;
  }

  _closeCard(): void {
    this._cardEl?.remove();
    this._inlineWrapEl?.remove();
    this._cardEl = null;
    this._inlineWrapEl = null;
    this._inlineTextareaEl = null;
    this._inlineOpts = null;
    this._activeCancel = null;
  }

  _cancelOpenCard(): boolean {
    const cancelFn = this._activeCancel;
    if (!cancelFn) return false;
    this._closeCard();
    cancelFn();
    return true;
  }

  _hideCapsule(): void {
    this._capsuleEl?.remove();
    this._capsuleEl = null;
  }

  _closeLightbox(): void {
    this._lightboxEl?.remove();
    this._lightboxEl = null;
  }

  private _positionEl(node: HTMLElement, x: number, y: number, w: number, h: number): void {
    const stageW = Math.max(w + 16, this._stageEl.clientWidth || 640);
    const stageH = Math.max(h + 16, this._stageEl.clientHeight || 480);
    node.style.left = `${Math.round(clamp(x, 10, stageW - w - 10))}px`;
    node.style.top = `${Math.round(clamp(y, 10, stageH - h - 10))}px`;
  }

  private _openCard(kind: string, anchor: [number, number], height: number, title: string): HTMLDivElement {
    this._closeCard();
    const card = createEl(
      this._doc,
      'div',
      'xcad-sdk-ann-card',
      undefined,
      { 'data-xcad-ann-popover': kind },
      [createEl(this._doc, 'div', 'xcad-sdk-popover-title', title)],
    );
    this._positionEl(card, anchor[0] + 8, anchor[1] + 8, 264, height);
    this._stageEl.appendChild(card);
    return (this._cardEl = card);
  }

  _showSelectionCapsule(opts: {
    _screenBox: [left: number, top: number, w: number, h: number];
    _kindLabel: string;
    _showViewPhoto: boolean;
    _onInspect: () => void;
    _onDelete: () => void;
  }): void {
    this._hideCapsule();
    const doc = this._doc;
    const makeBtn = (
      cls: string,
      icon: 'image' | 'deleteBin',
      txt: string,
      act: string,
      fn: () => void,
    ) => {
      const b = createButton(
        doc,
        cls,
        undefined,
        { 'data-xcad-ann-action': act },
        (ev) => {
          ev.stopPropagation();
          fn();
        },
        [
          createEl(doc, 'span', 'xcad-sdk-cap-ico', undefined, { 'aria-hidden': 'true' }, [
            createRemixIconSvg(doc, icon),
          ]),
          createEl(doc, 'span', undefined, txt),
        ],
      );
      b.addEventListener('pointerdown', (ev) => ev.stopPropagation());
      return b;
    };
    const capsule = createEl(
      doc,
      'div',
      'xcad-sdk-ann-capsule',
      undefined,
      {
        'data-xcad-ann-capsule': '1',
        role: 'toolbar',
        'aria-label': opts._kindLabel,
      },
      [
        createEl(doc, 'span', 'xcad-sdk-cap-label', opts._kindLabel),
        createEl(doc, 'span', 'xcad-sdk-cap-sep', undefined, { 'aria-hidden': 'true' }),
        opts._showViewPhoto
          ? makeBtn('xcad-sdk-cap-btn', 'image', this._strings.annViewPhoto, 'inspect', opts._onInspect)
          : null,
        makeBtn('xcad-sdk-cap-btn is-danger', 'deleteBin', this._strings.annDelete, 'delete', opts._onDelete),
      ],
    );
    capsule.addEventListener('pointerdown', (ev) => ev.stopPropagation());
    this._stageEl.appendChild(capsule);
    const [bl, bt, bw, bh] = opts._screenBox;
    const stageW = this._stageEl.clientWidth || 640;
    const stageH = this._stageEl.clientHeight || 480;
    const capW = capsule.offsetWidth || (opts._showViewPhoto ? 176 : 102);
    const capH = capsule.offsetHeight || 34;
    const topAbove = bt - capH - 8;
    const top = clamp(topAbove >= 8 ? topAbove : bt + bh + 8, 8, stageH - capH - 8);
    const left = clamp(bl + (bw - capW) * 0.5, 8, stageW - capW - 8);
    capsule.style.left = `${Math.round(left)}px`;
    capsule.style.top = `${Math.round(top)}px`;
    this._capsuleEl = capsule;
  }

  _openInlineTextEditor(opts: InlineTextEditorOptions): InlineEditorLayout {
    this._closeCard();
    const textarea = createEl(this._doc, 'textarea', 'xcad-sdk-inline-textarea', undefined, {
      'data-xcad-ann-text-input': '1',
      'data-border-style': opts._border,
      'aria-label': opts._placeholder,
      wrap: 'off',
    });
    textarea.placeholder = opts._placeholder;
    textarea.value = opts._defaultText ?? '';
    const wrap = createEl(
      this._doc,
      'div',
      'xcad-sdk-inline-editor',
      undefined,
      { 'data-xcad-inline-editor': opts._kind, 'data-border-style': opts._border },
      [textarea],
    );
    const syncLayout = () => layoutInlineEditor(this._stageEl, wrap, textarea, opts);
    textarea.addEventListener('input', () => opts._onChange?.(textarea.value, syncLayout()));
    textarea.addEventListener('keydown', (ev) => {
      if (ev.isComposing || (ev as { keyCode?: number }).keyCode === 229) {
        if (ev.key === 'Escape') ev.stopPropagation();
        return;
      }
      if ((ev.key === 'Enter' && !ev.shiftKey) || ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        const isOk = ev.key === 'Enter';
        const box = isOk ? syncLayout() : null;
        const val = textarea.value;
        this._closeCard();
        if (isOk) opts._onConfirm(val, box!);
        else opts._onCancel();
      }
    });

    this._inlineWrapEl = wrap;
    this._inlineTextareaEl = textarea;
    this._inlineOpts = opts;
    this._activeCancel = opts._onCancel;
    this._stageEl.appendChild(wrap);
    const initialBox = syncLayout();
    textarea.focus?.();
    return initialBox;
  }

  _updateInlineEditorStyle(update: {
    _anchor?: [number, number];
    _color?: string;
    _textColor?: string;
    _border?: MarkupTextBorderStyle;
    _fontPx?: number;
  }): InlineEditorLayout | null {
    if (!this._inlineWrapEl || !this._inlineTextareaEl || !this._inlineOpts) return null;
    Object.assign(this._inlineOpts, update);
    return layoutInlineEditor(this._stageEl, this._inlineWrapEl, this._inlineTextareaEl, this._inlineOpts);
  }

  _openStampPicker(opts: {
    _anchor: [number, number];
    _collinearTop?: number;
    _selectedId?: StampPresetId | null;
    _catalog?: readonly XCadStampCatalogItem[];
    _onPick: (data: XCadStampData) => void;
    _onCancel: () => void;
  }): void {
    const doc = this._doc;
    const s = this._strings;
    this._closeCard();
    const isCol = typeof opts._collinearTop === 'number';
    const card = createEl(
      doc,
      'div',
      isCol ? 'xcad-sdk-stamp-popover' : 'xcad-sdk-ann-card',
      undefined,
      { 'data-xcad-ann-popover': 'stamp', 'data-xcad-stamp-popover': '1' },
      [
        createEl(doc, 'div', 'xcad-sdk-popover-header', undefined, undefined, [
          createEl(doc, 'div', 'xcad-sdk-popover-title-wrap', undefined, undefined, [
            createRemixIconSvg(doc, 'stamp', 'xcad-sdk-popover-title-icon'),
            createEl(doc, 'div', 'xcad-sdk-popover-title', s.annStampTitle),
          ]),
          createButton(
            doc,
            'xcad-sdk-icon-btn',
            undefined,
            { 'aria-label': s.close, 'data-xcad-ann-cancel': '1' },
            () => {
              this._closeCard();
              opts._onCancel();
            },
            [createRemixIconSvg(doc, 'close')],
          ),
        ]),
        buildStampGrid(doc, opts._catalog, opts._selectedId, (data) => {
          this._closeCard();
          opts._onPick(data);
        }),
      ],
    );
    if (isCol) card.style.top = `${opts._collinearTop}px`;
    else this._positionEl(card, opts._anchor[0] + 8, opts._anchor[1] + 8, 260, 200);
    this._stageEl.appendChild(card);
    this._cardEl = card;
    this._activeCancel = opts._onCancel;
  }

  _openPhotoPinPicker(opts: {
    _anchor: [number, number];
    _onConfirm: (attachments: XCadAnnotationAttachment[], caption: string) => void;
    _onCancel: () => void;
  }): void {
    const doc = this._doc;
    const s = this._strings;
    const card = this._openCard('photo-pin', opts._anchor, 220, s.annPhotoTitle);
    this._activeCancel = opts._onCancel;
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
        this._closeCard();
        opts._onConfirm(result, captionInput.value.trim());
      },
    );

    const fileInput = createEl(doc, 'input', undefined, undefined, { 'data-xcad-photo-input': '1' });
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

    const actions = createEl(doc, 'div', 'xcad-sdk-ann-actions', undefined, undefined, [
      createButton(doc, 'xcad-sdk-btn', s.annCancel, { 'data-xcad-ann-cancel': '1' }, () => {
        this._closeCard();
        opts._onCancel();
      }),
      confirmBtn,
    ]);
    for (const child of [fileInput, thumbGrid, captionInput, actions]) card.appendChild(child);
  }

  _openPhotoLightbox(
    attachments: readonly XCadAnnotationAttachment[],
    startIndex = 0,
    fallbackTitle = '',
  ): void {
    if (!attachments.length) return;
    const doc = this._doc;
    this._closeLightbox();
    let idx = clamp(startIndex, 0, attachments.length - 1);
    const titleEl = createEl(doc, 'span');
    const imgEl = createEl(doc, 'img', 'xcad-sdk-lightbox-img', undefined, { 'data-xcad-lightbox-img': '1' });
    const render = () => {
      const cur = attachments[idx]!;
      imgEl.src = resolveAttachmentSrc(cur);
      imgEl.alt = cur.caption ?? fallbackTitle;
      titleEl.textContent = `${cur.caption || fallbackTitle || this._strings.annPhotoTitle} (${idx + 1}/${attachments.length})`;
    };
    const headerRow = createEl(doc, 'div', 'xcad-sdk-row', undefined, undefined, [
      titleEl,
      createButton(doc, 'xcad-sdk-btn', '×', { 'data-xcad-lightbox-close': '1' }, () => this._closeLightbox()),
    ]);
    headerRow.style.justifyContent = 'space-between';
    const navRow =
      attachments.length > 1
        ? createEl(
            doc,
            'div',
            'xcad-sdk-ann-actions',
            undefined,
            undefined,
            (
              [
                ['‹', 'data-xcad-lightbox-prev', -1],
                ['›', 'data-xcad-lightbox-next', 1],
              ] as const
            ).map(([sym, attr, d]) =>
              createButton(doc, 'xcad-sdk-btn', sym, { [attr]: '1' }, () => {
                idx = (idx + d + attachments.length) % attachments.length;
                render();
              }),
            ),
          )
        : null;
    const backdrop = createEl(
      doc,
      'div',
      'xcad-sdk-lightbox',
      undefined,
      { 'data-xcad-ann-lightbox': '1' },
      [createEl(doc, 'div', 'xcad-sdk-lightbox-card', undefined, undefined, [headerRow, imgEl, navRow])],
    );
    backdrop.addEventListener('click', (ev) => {
      if (ev.target === backdrop) this._closeLightbox();
    });
    render();
    this._stageEl.appendChild(backdrop);
    this._lightboxEl = backdrop;
  }

  dispose(): void {
    this._closeCard();
    this._hideCapsule();
    this._closeLightbox();
  }
}
