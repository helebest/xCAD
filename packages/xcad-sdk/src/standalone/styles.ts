/**
 * Strictly `.xcad-sdk-stage`-scoped CSS injected once per document/shadow root.
 * Zero global selectors (`:root`, `body`, `html`, `button`, `input` are NEVER styled outside `.xcad-sdk-stage`).
 */
export const XCAD_SDK_SCOPED_CSS = `
.xcad-sdk-stage {
  position: relative;
  width: 100%;
  height: 100%;
  min-height: 240px;
  overflow: hidden;
  background: #14171d;
  color: #e6ecf5;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif;
  font-size: 12px;
  line-height: 1.4;
  box-sizing: border-box;
  user-select: none;
  -webkit-user-select: none;
}
.xcad-sdk-stage *, .xcad-sdk-stage *::before, .xcad-sdk-stage *::after {
  box-sizing: border-box;
}
.xcad-sdk-stage .xcad-sdk-canvas {
  display: block;
  width: 100%;
  height: 100%;
  touch-action: none;
}
.xcad-sdk-stage.xcad-sdk-monochrome .xcad-sdk-canvas {
  filter: grayscale(100%) contrast(1.18);
}
.xcad-sdk-stage .xcad-sdk-overlay {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
}
.xcad-sdk-stage .xcad-sdk-left-rail {
  position: absolute;
  left: 12px;
  top: 50%;
  transform: translateY(-50%);
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px;
  border-radius: 10px;
  background: rgba(20, 24, 32, 0.88);
  border: 1px solid rgba(255, 255, 255, 0.12);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
  z-index: 20;
}
.xcad-sdk-stage .xcad-sdk-group {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.xcad-sdk-stage .xcad-sdk-group + .xcad-sdk-group {
  padding-top: 6px;
  border-top: 1px solid rgba(255, 255, 255, 0.1);
}
.xcad-sdk-stage .xcad-sdk-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  min-width: 34px;
  height: 34px;
  padding: 0 8px;
  border: 1px solid transparent;
  border-radius: 7px;
  background: transparent;
  color: #dbe3f0;
  font: inherit;
  cursor: pointer;
  transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}
.xcad-sdk-stage .xcad-sdk-btn:hover {
  background: rgba(255, 255, 255, 0.1);
  color: #ffffff;
}
.xcad-sdk-stage .xcad-sdk-btn.is-active {
  background: rgba(59, 130, 246, 0.28);
  border-color: rgba(96, 165, 250, 0.65);
  color: #ffffff;
}
.xcad-sdk-stage .xcad-sdk-btn svg,
.xcad-sdk-stage .xcad-sdk-capsule svg {
  width: 16px;
  height: 16px;
  flex-shrink: 0;
  stroke: currentColor;
  fill: none;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.xcad-sdk-stage .xcad-sdk-top-right {
  position: absolute;
  top: 12px;
  right: 12px;
  display: flex;
  align-items: center;
  gap: 8px;
  z-index: 20;
}
.xcad-sdk-stage .xcad-sdk-capsule {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 34px;
  padding: 0 12px;
  border-radius: 999px;
  background: rgba(20, 24, 32, 0.88);
  border: 1px solid rgba(255, 255, 255, 0.14);
  color: #e6ecf5;
  font: inherit;
  white-space: nowrap;
  flex-shrink: 0;
  cursor: pointer;
  box-shadow: 0 6px 18px rgba(0, 0, 0, 0.28);
  transition: background-color 120ms ease, border-color 120ms ease;
}
.xcad-sdk-stage .xcad-sdk-capsule:hover,
.xcad-sdk-stage .xcad-sdk-capsule.is-active {
  background: rgba(34, 42, 56, 0.96);
  border-color: rgba(96, 165, 250, 0.65);
}
.xcad-sdk-stage .xcad-sdk-popover {
  position: absolute;
  z-index: 30;
  min-width: 220px;
  max-width: 300px;
  max-height: 340px;
  overflow: auto;
  padding: 10px;
  border-radius: 10px;
  background: rgba(20, 24, 32, 0.96);
  border: 1px solid rgba(255, 255, 255, 0.14);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
  color: #e6ecf5;
}
.xcad-sdk-stage .xcad-sdk-popover-left {
  left: 62px;
  top: 50%;
  transform: translateY(-50%);
}
.xcad-sdk-stage .xcad-sdk-popover-right {
  top: 54px;
  right: 12px;
}
.xcad-sdk-stage .xcad-sdk-popover-title {
  font-weight: 600;
  margin-bottom: 8px;
  color: #f8fafc;
}
.xcad-sdk-stage .xcad-sdk-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 6px;
  border-radius: 6px;
  cursor: pointer;
}
.xcad-sdk-stage .xcad-sdk-row:hover {
  background: rgba(255, 255, 255, 0.08);
}
.xcad-sdk-stage .xcad-sdk-row.is-active {
  background: rgba(59, 130, 246, 0.24);
  color: #ffffff;
}
.xcad-sdk-stage .xcad-sdk-swatch {
  width: 10px;
  height: 10px;
  border-radius: 2px;
  border: 1px solid rgba(255, 255, 255, 0.25);
  flex-shrink: 0;
}
.xcad-sdk-stage .xcad-sdk-input {
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.18);
  background: rgba(10, 12, 17, 0.85);
  color: #f8fafc;
  font: inherit;
  outline: none;
}
.xcad-sdk-stage .xcad-sdk-input:focus {
  border-color: #60a5fa;
}
.xcad-sdk-stage .xcad-sdk-subbar {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}
.xcad-sdk-stage .xcad-sdk-progress {
  position: absolute;
  inset: 0;
  display: none;
  align-items: center;
  justify-content: center;
  background: rgba(14, 17, 23, 0.62);
  z-index: 40;
}
.xcad-sdk-stage .xcad-sdk-progress.is-open {
  display: flex;
}
.xcad-sdk-stage .xcad-sdk-progress-card {
  min-width: 200px;
  padding: 14px 18px;
  border-radius: 10px;
  background: rgba(22, 27, 36, 0.96);
  border: 1px solid rgba(255, 255, 255, 0.14);
  text-align: center;
}
.xcad-sdk-stage .xcad-sdk-toast {
  position: absolute;
  left: 50%;
  bottom: 18px;
  transform: translateX(-50%);
  padding: 7px 14px;
  border-radius: 8px;
  background: rgba(20, 24, 32, 0.94);
  border: 1px solid rgba(255, 255, 255, 0.14);
  color: #f8fafc;
  z-index: 45;
  display: none;
  pointer-events: none;
}
.xcad-sdk-stage .xcad-sdk-toast.is-open {
  display: block;
}
`;

const STYLE_ATTR = 'data-xcad-sdk-styles';

/**
 * Injects `.xcad-sdk-stage`-scoped CSS once per document or ShadowRoot (idempotent across rebuilds).
 */
export function ensureSdkStylesInjected(stageEl: HTMLElement): void {
  const doc = stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (!doc) return;
  const root = typeof stageEl.getRootNode === 'function' ? stageEl.getRootNode() : doc;
  const isDocLike =
    (typeof Document !== 'undefined' && root instanceof Document) ||
    (root !== null && typeof root === 'object' && 'head' in root);
  const targetParent = isDocLike
    ? ((root as Document).head ?? (root as Document).documentElement)
    : root && typeof root === 'object' && 'appendChild' in root
      ? (root as unknown as ParentNode)
      : doc.head;
  if (!targetParent) return;
  const existing =
    typeof targetParent.querySelector === 'function'
      ? targetParent.querySelector(`style[${STYLE_ATTR}="1"]`)
      : null;
  if (existing) return;
  const styleEl = doc.createElement('style');
  styleEl.setAttribute(STYLE_ATTR, '1');
  styleEl.textContent = XCAD_SDK_SCOPED_CSS;
  targetParent.appendChild(styleEl);
}
