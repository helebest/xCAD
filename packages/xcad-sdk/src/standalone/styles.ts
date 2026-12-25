/**
 * Strictly `.xcad-sdk-stage`-scoped CSS injected once per document or ShadowRoot.
 * Zero global selectors (`:root`, `body`, `html`, `button`, `input` are NEVER styled outside `.xcad-sdk-stage`).
 * Semantic tokens mirror `packages/xcad-web/src/styles/foundation.css` across Dark / Light / Eye-Care Gray.
 */
const S = '.xcad-sdk-stage';
const P = `${S} .xcad-sdk-`;

export const XCAD_SDK_SCOPED_CSS = [
  `${S}{--b:#111318;--s:rgba(24,27,34,.92);--se:rgba(30,34,43,.96);--sd:#14171d;--sc:#222732;--sh:#252a35;--fg:#f2f4f8;--ts:#9aa3b2;--tm:#8694a8;--bd:#2d3340;--bs:#222732;--ol:#788296;--ac:#f2f4f8;--oa:#111318;--fc:#f59e0b;--fs:rgba(245,158,11,.14);--fb:#f59e0b;--er:#f87171;--wc:0 6px 20px -6px rgba(0,0,0,.42);--ww:0 12px 32px -10px rgba(0,0,0,.56);--fm:"JetBrains Mono","SFMono-Regular",ui-monospace,Consolas,monospace;position:relative;width:100%;height:100%;min-height:240px;overflow:hidden;background:var(--b);color:var(--fg);font-family:"Inter","Noto Sans SC","PingFang SC","Microsoft YaHei",system-ui,-apple-system,sans-serif;font-size:12px;font-weight:400;line-height:1.4;box-sizing:border-box;user-select:none;-webkit-user-select:none;-webkit-font-smoothing:antialiased;cursor:grab}`,
  `${S}[data-xcad-theme="light"] { --b:#f8f9fa; --s:rgba(255,255,255,.94); --se:rgba(255,255,255,.97); --sd:#f1f3f6; --sc:#eceff3; --sh:#eceff3; --fg:#14171f; --ts:#5c6474; --tm:#596375; --bd:#d8dde6; --bs:#e4e8ef; --ol:#697386; --ac:#14171f; --oa:#fff; --fc:#92400e; --fs:#fef3c7; --fb:#d97706; --er:#b91c1c; --wc:0 6px 20px -6px rgba(0,0,0,.18); --ww:0 12px 32px -10px rgba(0,0,0,.26) }`,
  `${S}[data-xcad-theme="gray"] { --b:#252a32; --s:rgba(45,51,61,.92); --se:rgba(52,59,71,.96); --sd:#292f38; --sc:#3c4452; --sh:#3c4452; --fg:#eef1f5; --ts:#a9b2c1; --tm:#adb7c7; --bd:#464f5e; --bs:#3a4250; --ol:#94a0b4; --ac:#eef1f5; --oa:#1f242c; --fc:#fbbf24; --fs:rgba(245,158,11,.12); --fb:#f59e0b; --er:#f87171; --wc:0 6px 20px -6px rgba(0,0,0,.34); --ww:0 12px 32px -10px rgba(0,0,0,.46) }`,
  `${S} *,${S} *::before,${S} *::after { box-sizing:border-box }`,
  `${S} button,${S} input,${S} textarea { font-family:inherit; font-weight:400 }`,
  `${P}sr-only { position:absolute; width:1px; height:1px; padding:0; margin:-1px; overflow:hidden; clip:rect(0,0,0,0); white-space:nowrap; border:0 }`,
  `${S}[data-xcad-cursor="crosshair"]{cursor:crosshair}`,
  `${S}[data-xcad-panning="1"]{cursor:grabbing}`,
  `${P}canvas{display:block;width:100%;height:100%;touch-action:none;cursor:inherit}`,
  `${P}left-rail,${P}top-right,${P}popover,${P}stamp-popover,${P}ann-capsule,${P}ann-card,${P}progress,${P}error-card,${P}lightbox,${P}ctx-menu{cursor:default}`,
  `${P}overlay { position:absolute; inset:0; width:100%; height:100%; pointer-events:none; z-index:12 }`,
  `${P}left-rail { position:absolute; left:16px; top:50%; transform:translateY(-50%); width:62px; max-height:calc(100% - 32px); overflow-y:auto; scrollbar-width:none; display:flex; flex-direction:column; align-items:center; gap:4px; padding:8px 4px; border-radius:12px; background:var(--s); backdrop-filter:blur(12px); border:1px solid var(--bd); box-shadow:var(--ww); z-index:20 }`,
  `${P}left-rail::-webkit-scrollbar { display:none }`,
  `${P}group { display:flex; flex-direction:column; align-items:center; gap:3px; width:100% }`,
  `${P}rail-divider { width:32px; height:1px; background:var(--bd); margin:2px 0; flex-shrink:0 }`,
  `${P}rail-btn { display:flex; align-items:center; justify-content:center; flex-direction:column; gap:2px; width:54px; min-height:46px; padding:5px 2px; border:1px solid transparent; border-radius:6px; background:transparent; color:var(--ts); font-size:11px; line-height:1.25; white-space:nowrap; cursor:pointer }`,
  `${P}rail-btn:hover { background:var(--sh); color:var(--fg) }`,
  `${P}rail-btn svg { width:18px; height:18px; flex-shrink:0; fill:currentColor }`,
  `${P}top-right { position:absolute; top:16px; right:16px; display:flex; align-items:center; gap:4px; padding:3px; border-radius:10px; background:var(--s); backdrop-filter:blur(12px); border:1px solid var(--bd); box-shadow:var(--wc); z-index:20 }`,
  `${P}capsule,${P}btn,${P}icon-btn,${P}swatch-btn,${P}chip-btn,${P}cap-btn { display:inline-flex; align-items:center; justify-content:center }`,
  `${P}rail-btn,${P}capsule,${P}btn,${P}tool-tile,${P}width-btn,${P}chip-btn,${P}stamp-card,${P}icon-btn,${P}layout-row,${P}layer-row,${P}row,${P}swatch-btn,${P}cap-btn,${P}ctx-item { cursor:pointer }`,
  `${P}capsule-divider,${P}cap-sep { width:1px; background:var(--bd); flex-shrink:0 }`,
  `${P}capsule-divider { height:16px }`,
  `${P}capsule { gap:6px; height:28px; padding:0 10px; border-radius:6px; background:transparent; border:1px solid transparent; color:var(--ts); font-size:12px; line-height:1; white-space: nowrap; flex-shrink:0 }`,
  `${P}capsule:hover { background:var(--sc); color:var(--fg) }`,
  `${P}capsule.is-active { background:var(--sc); border-color:var(--ol); color:var(--fg); font-weight:500 }`,
  `${P}btn svg,${P}capsule svg,${P}tool-tile svg,${P}layer-eye { width:16px; height:16px; flex-shrink:0; fill:currentColor }`,
  `${P}rail-btn,${P}capsule,${P}btn,${P}tool-tile,${P}width-btn,${P}chip-btn,${P}stamp-card,${P}layout-row,${P}layer-row { transition:background-color 140ms ease-out,border-color 140ms ease-out,color 140ms ease-out }`,
  `${P}btn,${P}tool-tile,${P}width-btn,${P}chip-btn,${P}stamp-card { border:1px solid var(--bd); border-radius:6px; background:var(--sd); color:var(--ts) }`,
  `${P}btn:hover,${P}tool-tile:hover,${P}width-btn:hover,${P}chip-btn:hover,${P}stamp-card:hover { background:var(--sh); border-color:var(--ol); color:var(--fg) }`,
  `${P}rail-btn.is-active,${P}btn.is-active,${P}tool-tile.is-active,${P}width-btn.is-active,${P}chip-btn.is-active { background:var(--fs); border-color:var(--fb); color:var(--fc); font-weight:500 }`,
  `${P}rail-btn:focus-visible,${P}capsule:focus-visible,${P}btn:focus-visible,${P}tool-tile:focus-visible { outline:2px solid var(--fb); outline-offset:1px }`,
  `${P}btn { gap:5px; min-width:28px; height:28px; padding:0 8px; font-size:12px; line-height:1; white-space:nowrap }`,
  `${P}icon-btn { width:24px; height:24px; padding:0; border:1px solid transparent; border-radius:6px; background:transparent; color:var(--ts); flex-shrink:0 }`,
  `${P}icon-btn:hover { background:var(--sc); color:var(--fg) }`,
  `${P}icon-btn svg,${P}popover-title-icon,${P}layout-check,${P}ctx-item svg { width:15px; height:15px; flex-shrink:0; fill:currentColor }`,
  `${P}popover,${P}stamp-popover,${P}progress-card,${P}ann-card,${P}lightbox-card,${P}ctx-menu { display:flex; flex-direction:column; border-radius:12px; background:var(--se); border:1px solid var(--bd); box-shadow:var(--ww); color:var(--fg) }`,
  `${P}popover,${P}stamp-popover,${P}ctx-menu { position:absolute; overflow:hidden; backdrop-filter:blur(16px) }`,
  `${P}ctx-menu { z-index:44; min-width:144px; padding:4px; gap:2px; border-radius:8px }`,
  `${P}ctx-item { display:flex; align-items:center; gap:8px; width:100%; min-height:30px; padding:6px 10px; border:0; border-radius:6px; background:transparent; color:var(--fg); font-size:12px; text-align:left }`,
  `${P}ctx-item:hover,${P}ctx-item:focus-visible { background:var(--sh); outline:none }`,
  `${P}ctx-item svg { color:var(--ts) }`,
  `${P}popover { z-index:26 }`,
  `${P}popover-left { left:86px; width:228px }`,
  `${P}popover-measure { width:208px }`,
  `${P}popover-right { top:68px; right:16px }`,
  `${P}popover-layout { width:256px; max-height:min(420px,calc(100% - 88px)) }`,
  `${P}popover-layer { width:288px; max-height:min(460px,calc(100% - 88px)) }`,
  `${P}popover-header { display:flex; align-items:center; justify-content:space-between; gap:8px; padding:8px 12px; border-bottom:1px solid var(--bd); flex-shrink:0 }`,
  `${P}popover-title-wrap,${P}layer-left { display:flex; align-items:center; gap:6px; min-width:0; flex:1 }`,
  `${P}popover-title-icon,${P}layout-check { color:var(--fc) }`,
  `${P}popover-title,${P}layer-name,${P}progress-msg { overflow:hidden; text-overflow:ellipsis; white-space:nowrap }`,
  `${P}popover-title { font-size:13px; font-weight:500; color:var(--fg); margin:0 }`,
  `${P}popover-header-actions { display:flex; align-items:center; gap:4px; flex-shrink:0 }`,
  `${P}popover-body { display:flex; flex-direction:column; gap:8px; padding:10px; overflow-y:auto; min-height:0; flex:1 }`,
  `${P}list { display:flex; flex-direction:column; gap:6px; padding:10px; overflow-y:auto; min-height:0; flex:1 }`,
  `${P}layout-row,${P}layer-row { display:flex; align-items:center; justify-content:space-between; gap:8px; width:100%; padding:7px 10px; border-radius:6px; border:1px solid var(--bs); background:var(--sd); font-size:12px; text-align:left }`,
  `${P}layout-row { color:var(--ts) }`,
  `${P}layout-row:hover,${P}layer-row:hover { border-color:var(--ol); color:var(--fg) }`,
  `${P}layout-row.is-active { background:var(--sc); border-color:var(--ol); color:var(--fg); font-weight:500 }`,
  `${P}layer-toolbar { display:flex; align-items:center; gap:6px; padding:8px 10px 0 }`,
  `${P}layer-filter-wrap { flex:1; min-width:0 }`,
  `${P}layer-row { color:var(--fg) }`,
  `${P}layer-row.is-hidden,${P}layer-row.is-hidden .xcad-sdk-layer-eye { color:var(--tm) }`,
  `${P}swatch { width:10px; height:10px; border-radius:2px; border:1px solid var(--bd); flex-shrink:0 }`,
  `${P}row { display:flex; align-items:center; gap:8px; padding:6px 8px; border-radius:6px; color:var(--fg) }`,
  `${P}row:hover { background:var(--sh) }`,
  `${P}input { width:100%; height:28px; padding:0 8px; border-radius:6px; border:1px solid var(--bd); background:var(--b); color:var(--fg); font-size:12px; outline:none }`,
  `${P}input::placeholder { color:var(--tm) }`,
  `${P}input:focus,${P}scale-box:focus-within { border-color:var(--fb); outline:none }`,
  `${P}grid-2 { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:6px }`,
  `${P}grid-3 { display:grid; grid-template-columns:repeat(3,minmax(0,1fr)); gap:4px }`,
  `${P}grid-4 { display:grid; grid-template-columns:repeat(4,minmax(0,1fr)); gap:6px }`,
  `${P}tool-tile { display:flex; align-items:center; justify-content:center; flex-direction:column; gap:3px; padding:7px 4px; font-size:11px; line-height:1.2; white-space:nowrap }`,
  `${P}icon-rot45 { transform:rotate(-45deg) }`,
  `${P}icon-wide { transform:scaleX(1.25) }`,
  `${P}section-sep { display:flex; flex-direction:column; gap:6px; padding-top:8px; border-top:1px solid var(--bd) }`,
  `${P}section-label { font-size:11px; color:var(--ts) }`,
  `${P}color-row { display:flex; align-items:center; justify-content:space-between; gap:2px }`,
  `${P}swatch-btn { width:24px; height:24px; border-radius:6px; border:1px solid transparent; background:transparent; padding:0 }`,
  `${P}swatch-btn:hover { border-color:var(--ol) }`,
  `${P}swatch-btn.is-active { border-color:var(--fb); background:var(--fs) }`,
  `${P}swatch-dot { width:14px; height:14px; border-radius:6px; display:block }`,
  `${P}swatch-btn[data-xcad-ann-color="contrast"] .xcad-sdk-swatch-dot { border:1px solid var(--bd) }`,
  `${P}width-btn { height:26px; padding:0 4px; font-family:var(--fm); font-size:11px; font-variant-numeric:tabular-nums }`,
  `${P}chip-btn { gap:3px; height:24px; padding:0 4px; font-size:11px; white-space:nowrap }`,
  `${P}chip-btn svg,${P}hint-strip svg { width:13px; height:13px; flex-shrink:0; fill:currentColor }`,
  `${P}hint-strip { display:flex; align-items:flex-start; gap:6px; padding:6px 8px; border-radius:6px; background:var(--sd); color:var(--ts); font-size:11px; line-height:1.4 }`,
  `${P}hint-strip svg { color:var(--fc); margin-top:1px }`,
  `${P}scale-row { display:flex; align-items:center; gap:6px }`,
  `${P}scale-box { display:flex; align-items:center; gap:4px; flex:1; height:28px; padding:0 8px; border-radius:6px; border:1px solid var(--bd); background:var(--sc) }`,
  `${P}scale-prefix,${P}scale-input { font-family:var(--fm); font-variant-numeric:tabular-nums }`,
  `${P}scale-prefix { font-size:12px; color:var(--ts); white-space:nowrap }`,
  `${P}scale-input { width:100%; min-width:0; border:0; background:transparent; color:var(--fg); font-size:12px; outline:none; padding:0 }`,
  `${P}stamp-popover { left:min(322px,max(12px,calc(100% - 272px))); z-index:29; width:260px; max-width:calc(100% - 24px) }`,
  `${P}stamp-grid { display:grid; grid-template-columns:repeat(3,minmax(0,1fr)); gap:6px; padding:10px }`,
  `${P}stamp-card { display:flex; align-items:center; justify-content:center; flex-direction:column; gap:4px; padding:8px 4px; font-size:11px }`,
  `${P}stamp-card.is-active { background:var(--fs); border-color:var(--fb); color:var(--fg); font-weight:500 }`,
  `${P}stamp-svg { width:34px; height:34px; flex-shrink:0 }`,
  `${P}inline-editor { position:absolute; z-index:35; pointer-events:auto }`,
  `${P}inline-textarea { display:block; font-weight:500; line-height:1.35; white-space:pre; resize:none; overflow:hidden; outline:none; padding:4px 8px; border-radius:6px; background:var(--se); border:1.5px solid var(--fb); color:var(--fg) }`,
  `${P}inline-textarea[data-border-style="bottom-border"] { border:0; border-bottom:1.5px solid var(--fb); border-radius:0; background:var(--s); padding:4px 6px }`,
  `${P}inline-textarea[data-border-style="no-border"] { border:1px dashed var(--fb); background:var(--s); padding:2px 6px }`,
  `${P}inline-textarea::placeholder { color:var(--tm); font-weight:400 }`,
  `${P}progress,${P}error,${P}lightbox { position:absolute; inset:0; align-items:center; justify-content:center }`,
  `${P}progress { display:none; background:rgba(10,12,16,.48); backdrop-filter:blur(2px); z-index:40 }`,
  `${P}progress.is-open,${P}error.is-open { display:flex }`,
  `${P}error { display:none; z-index:42; pointer-events:none; padding:16px }`,
  `${P}error-card { pointer-events:auto; width:min(400px,calc(100% - 32px)); padding:14px 16px; border-radius:12px; background:var(--se); backdrop-filter:blur(12px); border:1px solid var(--er); box-shadow:var(--ww); display:flex; flex-direction:column; gap:6px }`,
  `${P}error-head { display:flex; align-items:center; justify-content:space-between; gap:8px }`,
  `${P}error-title { font-size:13px; font-weight:500; color:var(--er) }`,
  `${P}error-detail { font-size:12px; color:var(--ts); line-height:1.45; word-break:break-word; user-select:text; -webkit-user-select:text }`,
  `${P}progress-card { width:min(400px,calc(100% - 32px)); padding:14px 16px; backdrop-filter:blur(12px); gap:10px; text-align:left }`,
  `${P}progress-text { display:flex; align-items:baseline; justify-content:space-between; gap:8px; font-size:12px; font-weight:500; line-height:1.4; color:var(--fg); font-variant-numeric:tabular-nums }`,
  `${P}progress-msg { flex:1; min-width:0 }`,
  `${P}progress-pct { flex-shrink:0; white-space:nowrap; color:var(--fg) }`,
  `${P}progress-track,${P}progress-fill { border-radius:999px }`,
  `${P}progress-track { width:100%; height:6px; background:var(--sc); overflow:hidden }`,
  `${P}progress-fill { height:100%; width:38%; background:var(--fb); transition:width 150ms ease-out }`,
  `${P}toast { position:absolute; left:50%; bottom:18px; transform:translateX(-50%); padding:6px 12px; border-radius:8px; background:var(--se); border:1px solid var(--bd); box-shadow:var(--wc); color:var(--fg); z-index:45; display:none; pointer-events:none; font-size:12px }`,
  `${P}toast.is-open { display:block }`,
  `${P}toast.is-error { border-color:var(--er); color:var(--er) }`,
  `${P}ann-capsule { position:absolute; z-index:34; display:inline-flex; align-items:center; gap:6px; padding:4px 8px; border-radius:8px; background:var(--se); backdrop-filter:blur(12px); border:1px solid var(--bd); box-shadow:var(--wc); white-space: nowrap }`,
  `${P}cap-label { padding:0 4px; font-size:11px; font-weight:500; line-height:1; color:var(--fg) }`,
  `${P}cap-sep { height:14px }`,
  `${P}cap-btn { gap:4px; height:24px; padding:0 6px; border:0; border-radius:6px; background:transparent; color:var(--fg); font-size:11px; line-height:1; transition:background-color 140ms ease-out,color 140ms ease-out }`,
  `${P}cap-btn:hover { background:var(--sh) }`,
  `${P}cap-btn.is-danger { color:var(--er) }`,
  `${P}cap-ico { display:inline-flex; align-items:center }`,
  `${P}cap-btn svg { width:14px; height:14px; flex-shrink:0; fill:currentColor }`,
  `${P}btn-primary { background:var(--ac); border-color:var(--ac); color:var(--oa); font-weight:500 }`,
  `${P}btn-primary:hover { opacity:.9; color:var(--oa) }`,
  `${P}ann-card { position:absolute; z-index:38; width:264px; max-width:calc(100% - 24px); padding:10px; gap:8px }`,
  `${P}ann-actions { display:flex; justify-content:flex-end; gap:6px }`,
  `${P}photo-grid { display:grid; grid-template-columns:repeat(3,1fr); gap:4px }`,
  `${P}photo-thumb { width:100%; height:54px; object-fit:cover; border-radius:6px; border:1px solid var(--bd) }`,
  `${P}lightbox { z-index:55; display:flex; background:rgba(10,12,16,.78); padding:16px }`,
  `${P}lightbox-card { max-width:92%; max-height:90%; gap:8px; padding:10px }`,
  `${P}lightbox-img { max-width:100%; max-height:68vh; object-fit:contain; border-radius:6px }`,
].join('\n');

const STYLE_ATTR = 'data-xcad-sdk-styles';

export function ensureSdkStylesInjected(stageEl: HTMLElement): void {
  const doc = stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (!doc) return;
  const root = typeof stageEl.getRootNode === 'function' ? stageEl.getRootNode() : doc;
  const isDoc =
    (typeof Document !== 'undefined' && root instanceof Document) ||
    (root !== null && typeof root === 'object' && 'head' in root);
  const target = isDoc
    ? ((root as Document).head ?? (root as Document).documentElement)
    : root && typeof root === 'object' && 'appendChild' in root
      ? (root as unknown as ParentNode)
      : doc.head;
  if (!target) return;
  if (typeof target.querySelector === 'function' && target.querySelector(`style[${STYLE_ATTR}="1"]`)) {
    return;
  }
  const styleEl = doc.createElement('style');
  styleEl.setAttribute(STYLE_ATTR, '1');
  styleEl.textContent = XCAD_SDK_SCOPED_CSS;
  target.appendChild(styleEl);
}
