import type { XCadSdkLanguage } from './types.js';

export interface XCadSdkStrings {
  fit: string;
  zoomWindow: string;
  fullscreen: string;
  bgColor: string;
  bgDark: string;
  bgLight: string;
  bgMonochrome: string;
  measures: string;
  measureLength: string;
  measureArea: string;
  measureCoord: string;
  measureArc: string;
  measureAngle: string;
  measureProportion: string;
  measureProportionApply: string;
  measureClear: string;
  annotations: string;
  annotationsToggle: string;
  save: string;
  screenshot: string;
  print: string;
  tools: string;
  search: string;
  searchPlaceholder: string;
  searchEmpty: string;
  bookmarks: string;
  bookmarkAdd: string;
  bookmarkEmpty: string;
  layer: string;
  layerAll: string;
  layout: string;
  layoutEmpty: string;
  loading: string;
  savedScreenshot: string;
}

const ZH: XCadSdkStrings = {
  fit: '全图',
  zoomWindow: '框选缩放',
  fullscreen: '全屏',
  bgColor: '背景切换',
  bgDark: '深色',
  bgLight: '浅色',
  bgMonochrome: '黑白',
  measures: '测量',
  measureLength: '长度',
  measureArea: '面积',
  measureCoord: '坐标',
  measureArc: '弧长',
  measureAngle: '角度',
  measureProportion: '比例校准',
  measureProportionApply: '应用',
  measureClear: '清空',
  annotations: '批注',
  annotationsToggle: '显隐批注',
  save: '导出',
  screenshot: '保存截图',
  print: '打印',
  tools: '工具',
  search: '文字搜索',
  searchPlaceholder: '搜索图纸文字...',
  searchEmpty: '无匹配结果',
  bookmarks: '视角书签',
  bookmarkAdd: '保存当前视角',
  bookmarkEmpty: '暂无书签',
  layer: '图层',
  layerAll: '全选 / 取消全选',
  layout: '布局',
  layoutEmpty: '暂无布局',
  loading: '正在加载图纸...',
  savedScreenshot: '已导出当前视图 PNG',
};

const ZH_TW: XCadSdkStrings = {
  fit: '全圖',
  zoomWindow: '框選縮放',
  fullscreen: '全螢幕',
  bgColor: '背景切換',
  bgDark: '深色',
  bgLight: '淺色',
  bgMonochrome: '黑白',
  measures: '測量',
  measureLength: '長度',
  measureArea: '面積',
  measureCoord: '座標',
  measureArc: '弧長',
  measureAngle: '角度',
  measureProportion: '比例校準',
  measureProportionApply: '套用',
  measureClear: '清空',
  annotations: '批註',
  annotationsToggle: '顯隱批註',
  save: '匯出',
  screenshot: '儲存截圖',
  print: '列印',
  tools: '工具',
  search: '文字搜尋',
  searchPlaceholder: '搜尋圖紙文字...',
  searchEmpty: '無符合結果',
  bookmarks: '視角書籤',
  bookmarkAdd: '儲存目前視角',
  bookmarkEmpty: '尚無書籤',
  layer: '圖層',
  layerAll: '全選 / 取消全選',
  layout: '配置',
  layoutEmpty: '尚無配置',
  loading: '正在載入圖紙...',
  savedScreenshot: '已匯出目前檢視 PNG',
};

const EN: XCadSdkStrings = {
  fit: 'Fit',
  zoomWindow: 'Window Zoom',
  fullscreen: 'Fullscreen',
  bgColor: 'Background',
  bgDark: 'Dark',
  bgLight: 'Light',
  bgMonochrome: 'Mono',
  measures: 'Measure',
  measureLength: 'Length',
  measureArea: 'Area',
  measureCoord: 'Coord',
  measureArc: 'Arc',
  measureAngle: 'Angle',
  measureProportion: 'Scale',
  measureProportionApply: 'Apply',
  measureClear: 'Clear',
  annotations: 'Annotations',
  annotationsToggle: 'Toggle Annotations',
  save: 'Export',
  screenshot: 'Screenshot',
  print: 'Print',
  tools: 'Tools',
  search: 'Search Text',
  searchPlaceholder: 'Search drawing text...',
  searchEmpty: 'No matches found',
  bookmarks: 'Bookmarks',
  bookmarkAdd: 'Save View',
  bookmarkEmpty: 'No bookmarks yet',
  layer: 'Layers',
  layerAll: 'Select All / None',
  layout: 'Layouts',
  layoutEmpty: 'No layouts',
  loading: 'Loading drawing...',
  savedScreenshot: 'Exported viewport PNG',
};

export function getSdkStrings(language: XCadSdkLanguage | undefined): XCadSdkStrings {
  if (language === 'en') return EN;
  if (language === 'zh-tw') return ZH_TW;
  return ZH;
}
