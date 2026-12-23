/**
 * Pure inline Apache-2.0 Remix Icon (24x24) SVG path dictionary for single-file XCadSDK.js.
 * Zero external font/CSS/icon network requests.
 */
const SVG_NS = 'http://www.w3.org/2000/svg';

export const REMIX_ICON_PATHS = {
  fullscreen: "M8 3v2H4v4H2V3h6zM2 21v-6h2v4h4v2H2zm20 0h-6v-2h4v-4h2v6zm0-12h-2V5h-4V3h6v6z",
  fit: "M4 3C3 3 3 3 3 4v4h2V5h3V3H4zm16 0h-4v2h3v3h2V4c0-1 0-1-1-1zM5 16v3h3v2H4c-1 0-1 0-1-1v-4h2zm14 0v3h-3v2h4c1 0 1 0 1-1v-4h-2zm-9-7c-1 0-1 0-1 1v4c0 1 0 1 1 1h4c1 0 1 0 1-1v-4c0-1 0-1-1-1h-4z",
  zoomWindow: "M18 17l4 4-1 1-4-4c-2 1-3 2-6 2-5 0-9-4-9-9 0-5 4-9 9-9 5 0 9 4 9 9 0 2-1 4-2 6zm-2-1c1-1 2-3 2-5 0-4-3-7-7-7-4 0-7 3-7 7 0 4 3 7 7 7 2 0 4-1 5-2zm-6-6V7h2v3h3v2h-3v3h-2v-3H7v-2h3z",
  pan: "M13 2C12 2 12 2 12 3V12H10V5C10 4 10 4 10 4 9 4 9 4 9 5V14H7C7 12 6 11 5 11 5 12 5 13 6 15 7 17 8 19 9 19 10 20 11 21 14 21 17 21 19 19 19 16V7C18 7 18 7 18 7V12H16V4C15 4 15 4 15 4V12H13V3C13 2 13 2 13 2ZM21 16C21 20 18 23 14 23 11 23 9 22 8 21 6 20 5 18 4 16 3 14 3 12 3 12 2 11 3 9 4 9 5 9 6 10 7 10V5C7 3 8 2 10 2 10 1 11 0 13 0 14 0 14 1 15 2 15 2 15 2 16 2 17 2 18 3 18 4V5C18 5 18 5 19 5 20 5 21 6 21 7V16Z",
  measures: "M6 15l-3 3 4 4L20 8l-4-4-2 2 1 1-1 1-1-1-2 2 2 2-1 1-2-2-2 2 1 1-1 1-1-1zM18 2l5 5c0 0 0 1 0 1L8 23c0 0-1 0-1 0l-5-5c0 0 0-1 0-1L16 2c0 0 1 0 1 0z",
  annotations: "M10 3h4c4 0 8 4 8 8 0 4-4 8-8 8v4C9 21 2 18 2 11c0-4 4-8 8-8zm2 14h2c3 0 6-3 6-6 0-3-3-6-6-6h-4c-3 0-6 3-6 6 0 4 2 6 8 8v-2z",
  contrast: "M12 22a10 10 0 1 1 0-20 10 10 0 1 1 0 20zm0-2a8 8 0 1 0 0-16 8 8 0 1 0 0 16zm0-2V6c3 0 6 3 6 6 0 3-3 6-6 6z",
  sun: "M12 18a6 6 0 1 1 0-12 6 6 0 1 1 0 12zm0-2a4 4 0 1 0 0-8 4 4 0 1 0 0 8zM11 1h2v3h-2V1zm0 19h2v3h-2v-3zM4 5l1-1 2 2L6 7 4 5zm13 13l1-1 2 2-1 1-2-2zm2-15l1 1-2 2-1-1 2-2zM6 17l1 1-2 2-1-1 2-2zm17-6v2h-3v-2h3zM4 11v2H1v-2h3z",
  moon: "M10 7c0 4 3 7 7 7 2 0 4-1 5-2 0 6-4 10-10 10C6 22 2 18 2 12 2 6 6 2 12 2c-1 1-2 3-2 5zm-6 5c0 4 4 8 8 8 3 0 6-2 7-4-1 0-1 0-2 0-5 0-9-4-9-9 0-1 0-1 0-2-3 1-4 4-4 7z",
  layout: "M21 3c1 0 1 0 1 1v16c0 1 0 1-1 1H3c-1 0-1 0-1-1V4c0-1 0-1 1-1h18zM11 13H4v6h7v-6zm9 0h-7v6h7v-6zm-9-8H4v6h7V5zm9 0h-7v6h7V5z",
  layer: "M20 15l1 1c0 0 0 0 0 1l-9 5c0 0-1 0-1 0l-9-5c0 0 0 0 0-1l1-1 8 5 8-5zm0-5l1 1c0 0 0 0 0 1l-9 6-9-6c0 0 0 0 0-1l1-1 8 5 8-5zm-8-9l9 5c0 0 0 0 0 1l-9 6L3 7c0 0 0 0 0-1l9-5c0 0 1 0 1 0zm-1 2L6 7l6 4 6-4-6-4z",
  check: "M10 15l9-9 1 1L10 18l-6-6 1-1 5 5z",
  eye: "M12 3c5 0 10 4 11 9-1 5-5 9-11 9-5 0-10-4-11-9 1-5 5-9 11-9zm0 16c4 0 8-3 9-7-1-4-5-7-9-7-4 0-8 3-9 7 1 4 5 7 9 7zm0-2a5 5 0 1 1 0-9 5 5 0 1 1 0 9zm0-2a3 3 0 1 0 0-5 3 3 0 1 0 0 5z",
  eyeOff: "M18 19c-2 1-4 2-6 2-5 0-10-4-11-9 0-2 2-4 3-6L1 3l1-1 20 20-1 1-3-3zM6 7c-1 1-2 3-3 5 1 4 5 7 9 7 2 0 3 0 4-1l-2-2c-1 0-2 1-2 1-2 0-5-2-5-4 0-1 0-2 1-2L6 7zm7 7l-3-3c0 0 0 1 0 1 0 1 1 3 3 3 0 0 1 0 1 0zm8 2l-1-1c1-1 1-2 1-3-1-4-5-7-9-7-1 0-2 0-2 0L8 4c1 0 3-1 4-1 5 0 10 4 11 9 0 2-1 3-2 5zm-9-9c2 0 5 2 5 5l-5-5z",
  close: "M12 11l5-5 1 1-5 5 5 5-1 1-5-5-5 5-1-1 5-5L6 7l1-1 5 5z",
  collapseLeft: "M11 12l5 5-1 1-6-6 6-6 1 1-5 5z",
  search: "M18 17l4 4-1 1-4-4c-2 1-3 2-6 2-5 0-9-4-9-9 0-5 4-9 9-9 5 0 9 4 9 9 0 2-1 4-2 6zm-2-1c1-1 2-3 2-5 0-4-3-7-7-7-4 0-7 3-7 7 0 4 3 7 7 7 2 0 4-1 5-2z",
  bookmark: "M5 2h14c1 0 1 0 1 1v19c0 0 0 1 0 1l-7-5-7 5c0 0-1 0-1 0V3c0-1 0-1 1-1zm13 2H6v15l6-4 6 4V4z",
  save: "M17 2c1 0 1 0 1 1v4h3c1 0 1 0 1 1v10c0 1 0 1-1 1h-3v2c0 1 0 1-1 1H7c-1 0-1 0-1-1v-2H3c-1 0-1 0-1-1V8c0-1 0-1 1-1h3V3c0-1 0-1 1-1h10zm-1 15H8v3h8v-3zm4-8H4v8h2v-1c0-1 0-1 1-1h10c1 0 1 0 1 1v1h2V9zM8 10v2H5v-2h3zm8-6H8v3h8V4z",
  measureLength: "M9 6l-6 6 6 6 1-1-5-5 5-5L9 6zm6 12l6-6-6-6-1 1 5 5-5 5 1 1z",
  measureArea: "M8 20c0 1-2 2-3 2-2 0-3-1-3-3 0-1 1-2 2-3V8C3 7 2 6 2 5c0-2 1-3 3-3 1 0 2 1 3 2h8c0-1 2-2 3-2 2 0 3 1 3 3 0 1-1 2-2 3v8c1 0 2 2 2 3 0 2-1 3-3 3-1 0-2-1-3-2H8zm0-2h8c0-1 1-2 2-2V8c-1 0-2-1-2-2H8c0 1-1 2-2 2v8c1 0 2 1 2 2zM5 6a1 1 0 1 0 0-2 1 1 0 1 0 0 2zm14 0a1 1 0 1 0 0-2 1 1 0 1 0 0 2zm0 14a1 1 0 1 0 0-2 1 1 0 1 0 0 2zM5 20a1 1 0 1 0 0-2 1 1 0 1 0 0 2z",
  measureCoord: "M11 5c-3 0-5 3-6 6h2v2H5c0 3 3 5 6 6v-2h2v2c3 0 5-3 6-6h-2v-2h2c0-3-3-5-6-6v2h-2V5zm-8 6c0-4 4-7 8-8V1h2v2c4 0 7 4 8 8h2v2h-2c0 4-4 7-8 8v2h-2v-2c-4 0-7-4-8-8H1v-2h2zm11 1a2 2 0 1 1-4 0 2 2 0 1 1 4 0z",
  measureArc: "M21 19v2h-2v-2h2zm-4 0v2h-2v-2h2zm-4 0v2h-2v-2h2zm-4 0v2H7v-2h2zm-4 0v2H3v-2h2zm16-4v2h-2v-2h2zM5 15v2H3v-2h2zm0-4v2H3v-2h2zm11-8c3 0 5 2 5 5v5h-2V8c0-2-1-3-3-3h-5V3h5zM5 7v2H3V7h2zm0-4v2H3V3h2zm4 0v2H7V3h2z",
  measureAngle: "M16 13c2-1 3-3 3-6h2c0 3-1 6-4 7l3 4c1 1 0 2-1 3l-4-6c-1 0-2 1-4 1-1 0-3 0-4-1l-4 6c-1-1-1-2-1-3l5-9c-1-1-1-2-1-3 0-2 1-3 3-4V2h2v2c2 0 3 2 3 4 0 1 0 2-1 3l2 3zm-2 1l-2-3c0 0-1 0-1 0 0 0-1 0-1 0l-2 3c1 0 2 0 3 0 1 0 2 0 3 0zm-3-5a2 2 0 1 0 0-4 2 2 0 1 0 0 4z",
  measureScale: "M18 21a4 4 0 1 1 0-7 4 4 0 1 1 0 7zm0-2a2 2 0 1 0 0-3 2 2 0 1 0 0 3zM7 10a3 3 0 1 1 0-7 3 3 0 1 1 0 7zm0-2a2 2 0 1 0 0-3 2 2 0 1 0 0 3zm13-4l1 1L5 20l-1-1L19 4z",
  info: "M12 22a10 10 0 1 1 0-20 10 10 0 1 1 0 20zm0-2a8 8 0 1 0 0-16 8 8 0 1 0 0 16zM11 7h2v2h-2V7zm0 4h2v6h-2v-6z",
  freehand: "M16 10l-1-1-9 9v1h1l9-9zm1-1l1-1-1-1-1 1 1 1zM7 21H3v-4L16 3c0 0 1 0 1 0l3 3c0 0 0 1 0 1L7 21z",
  arrow: "M16 9l-9 9-1-1 9-9H7V6h11v11h-2V9z",
  text: "M13 6v15h-2V6H5V4h14v2h-6z",
  cloud: "M12 2c4 0 7 3 7 7 2 1 4 3 4 6 0 3-3 6-6 6H7c-3 0-6-3-6-6 0-3 2-5 4-6 0-4 3-7 7-7zm0 2C9 4 7 6 7 9l0 1-1 0c-2 1-3 2-3 4 0 2 2 4 4 4h10c2 0 4-2 4-4 0-2-2-4-4-4-2 0-3 1-4 3l-2-1c1-2 3-4 6-4 0-3-2-5-5-5z",
  cloudWindy: "M14 18v-2h4c2 0 4-2 4-3 0-2-2-3-3-3-1 0-2 0-3 1 0-3-3-6-6-6-3 0-6 3-6 6H1c0-4 4-8 8-8 3 0 6 2 7 5 0 0 1 0 1 0 3 0 6 2 6 6 0 3-2 6-5 6h-3zm-8 2h10v2H6v-2zm0-8h8v2H6v-2zm-4 4h10v2H2v-2z",
  image: "M3 21c-1 0-1 0-1-1V4c0-1 0-1 1-1h18c1 0 1 0 1 1v16c0 1 0 1-1 1H3zm17-6V5H4v14L14 9l6 6zm0 3l-6-6-7 7h13v-1zM8 11a2 2 0 1 1 0-4 2 2 0 1 1 0 4z",
  leader: "M19 10v9h-2v-7H7l4 4-1 1-6-6 6-6 1 1-4 4h12z",
  line: "M5 11v2h14v-2H5z",
  rect: "M4 3h16c1 0 1 0 1 1v16c0 1 0 1-1 1H4c-1 0-1 0-1-1V4c0-1 0-1 1-1zm1 2v14h14V5H5z",
  ellipse: "M12 22a10 10 0 1 1 0-20 10 10 0 1 1 0 20zm0-2a8 8 0 1 0 0-16 8 8 0 1 0 0 16z",
  review: "M6 19l-4 4V4c0-1 0-1 1-1h18c1 0 1 0 1 1v14c0 1 0 1-1 1H6zm-1-2h14V5H4v13l2-1zm5-7h2v2h-2v-2zm-4 0h2v2H7v-2zm8 0h2v2h-2v-2z",
  stamp: "M17 15v7c0 0 0 1 0 1l-4-3-4 3c0 0-1 0-1 0v-7c-2-1-3-4-3-6 0-4 4-8 8-8 4 0 8 4 8 8 0 3-1 5-3 6zm-8 1v3l3-2 3 2v-3c-1 0-2 1-3 1-1 0-2 0-3-1zm3-1a6 6 0 1 0 0-12 6 6 0 1 0 0 12z",
  circle: "M12 22a10 10 0 1 1 0-20 10 10 0 1 1 0 20zm0-2a8 8 0 1 0 0-16 8 8 0 1 0 0 16zm0-5a3 3 0 1 1 0-6 3 3 0 1 1 0 6z",
  camera: "M10 5L8 7H4v12h16V7h-4l-2-2h-4zM9 3h6l2 2h4c1 0 1 0 1 1v14c0 1 0 1-1 1H3c-1 0-1 0-1-1V6c0-1 0-1 1-1h4l2-2zm3 15a6 6 0 1 1 0-11 6 6 0 1 1 0 11zm0-2a4 4 0 1 0 0-7 4 4 0 1 0 0 7z",
  deleteBin: "M17 6h5v2h-2v13c0 1 0 1-1 1H5c-1 0-1 0-1-1V8H2V6h5V3c0-1 0-1 1-1h8c1 0 1 0 1 1v3zm1 2H6v12h12V8zm-9 3h2v6H9v-6zm4 0h2v6h-2v-6zM9 4v2h6V4H9z",
} as const;

export type RemixIconName = keyof typeof REMIX_ICON_PATHS;

export function createRemixIconSvg(
  doc: Document,
  name: RemixIconName,
  className?: string,
): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('fill', 'currentColor');
  svg.setAttribute('aria-hidden', 'true');
  if (className) svg.setAttribute('class', className);
  const pathEl = doc.createElementNS(SVG_NS, 'path');
  pathEl.setAttribute('d', REMIX_ICON_PATHS[name]);
  svg.appendChild(pathEl);
  return svg;
}
