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
  annConfirm: string;
  annCancel: string;
  annDelete: string;
  annInspect: string;
  annTextPlaceholder: string;
  annReviewTitle: string;
  annStampTitle: string;
  annPhotoTitle: string;
  annPhotoCaption: string;
  annLineWidth: string;
  annColor: string;
  annKinds: Readonly<Record<string, string>>;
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
  annConfirm: '确定',
  annCancel: '取消',
  annDelete: '删除',
  annInspect: '详情',
  annTextPlaceholder: '输入批注文字...',
  annReviewTitle: '审图意见',
  annStampTitle: '选择审图印章',
  annPhotoTitle: '现场照片图钉',
  annPhotoCaption: '照片说明（可选）',
  annLineWidth: '线宽',
  annColor: '颜色',
  annKinds: {
    text: '文字',
    'leader-arrow': '引线',
    'leader-ortho': '正交引线',
    'rev-cloud-rect': '矩形云线',
    'rev-cloud-poly': '多边云线',
    'rev-cloud-leader': '云线引出',
    line: '直线',
    arrow: '箭头',
    polyline: '多段线',
    rect: '矩形',
    circle: '正圆',
    ellipse: '椭圆',
    polygon: '多边形',
    highlighter: '荧光笔',
    freehand: '手绘',
    stamp: '审图章',
    'photo-pin': '现场照片',
  },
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
  annConfirm: '確定',
  annCancel: '取消',
  annDelete: '刪除',
  annInspect: '詳情',
  annTextPlaceholder: '輸入批註文字...',
  annReviewTitle: '審圖意見',
  annStampTitle: '選擇審圖印章',
  annPhotoTitle: '現場照片圖釘',
  annPhotoCaption: '照片說明（可選）',
  annLineWidth: '線寬',
  annColor: '顏色',
  annKinds: {
    text: '文字',
    'leader-arrow': '引線',
    'leader-ortho': '正交引線',
    'rev-cloud-rect': '矩形雲線',
    'rev-cloud-poly': '多邊雲線',
    'rev-cloud-leader': '雲線引出',
    line: '直線',
    arrow: '箭頭',
    polyline: '多段線',
    rect: '矩形',
    circle: '正圓',
    ellipse: '橢圓',
    polygon: '多邊形',
    highlighter: '螢光筆',
    freehand: '手繪',
    stamp: '審圖章',
    'photo-pin': '現場照片',
  },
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
  annotationsToggle: 'Show Markups',
  annConfirm: 'Save',
  annCancel: 'Cancel',
  annDelete: 'Delete',
  annInspect: 'View',
  annTextPlaceholder: 'Enter annotation text...',
  annReviewTitle: 'Review Comment',
  annStampTitle: 'Select Stamp',
  annPhotoTitle: 'Site Photo Pin',
  annPhotoCaption: 'Caption (optional)',
  annLineWidth: 'Width',
  annColor: 'Color',
  annKinds: {
    text: 'Text',
    'leader-arrow': 'Leader',
    'leader-ortho': 'Ortho',
    'rev-cloud-rect': 'Cloud Rect',
    'rev-cloud-poly': 'Cloud Poly',
    'rev-cloud-leader': 'Cloud Callout',
    line: 'Line',
    arrow: 'Arrow',
    polyline: 'Polyline',
    rect: 'Rect',
    circle: 'Circle',
    ellipse: 'Ellipse',
    polygon: 'Polygon',
    highlighter: 'Highlight',
    freehand: 'Freehand',
    stamp: 'Stamp',
    'photo-pin': 'Photo Pin',
  },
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
