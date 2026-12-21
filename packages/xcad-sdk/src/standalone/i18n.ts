import type { XCadSdkLanguage } from './types.js';

export interface XCadSdkStrings {
  fullscreen: string;
  fit: string;
  zoomWindow: string;
  pan: string;
  measures: string;
  annotations: string;
  bgColor: string;
  bgDark: string;
  bgLight: string;
  bgGray: string;
  bgCycleTooltip: string;
  close: string;
  collapse: string;
  measureLength: string;
  measureArea: string;
  measureCoord: string;
  measureArc: string;
  measureAngle: string;
  measureProportion: string;
  measureProportionApply: string;
  measureHints: Readonly<{
    length: string;
    area: string;
    coordinate: string;
    arc: string;
    angle: string;
    setProportion: string;
  }>;
  measureArcStep1: string;
  measureArcStep2: string;
  measureArcLength: string;
  measureArcChord: string;
  annotationsToggle: string;
  annHide: string;
  annShow: string;
  annDone: string;
  annConfirm: string;
  annCancel: string;
  annDelete: string;
  annInspect: string;
  annTextPlaceholder: string;
  annReviewPlaceholder: string;
  annLeaderPlaceholder: string;
  annReviewTitle: string;
  annReviewShapeLabel: string;
  annReviewBorderLabel: string;
  annReviewShapes: Readonly<Record<string, string>>;
  annReviewBorders: Readonly<Record<string, string>>;
  annStampTitle: string;
  annPhotoTitle: string;
  annPhotoCaption: string;
  annLineWidth: string;
  annColor: string;
  annColorLabels: Readonly<Record<string, string>>;
  annHints: Readonly<Record<string, string>>;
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
  layerListTitle: string;
  layerAll: string;
  layerShowAll: string;
  layerHideAll: string;
  layerFilterPlaceholder: string;
  layerEmpty: string;
  layout: string;
  layoutListTitle: string;
  layoutEmpty: string;
  loading: string;
  savedScreenshot: string;
  snapOn: string;
  snapOff: string;
  mTitleLen: string;
  mTitleArea: string;
  mTitlePerim: string;
  mTitleCoord: string;
  mTitleAngle: string;
  mTitleSupp: string;
  snapKinds: Readonly<Record<string, string>>;
}

type BilingualPair = readonly [en: string, zh: string];

/** Side-by-side `[en, zh]` string table; `zh-tw` is derived cleanly from `zh`. */
const FLAT_STRINGS: Readonly<Record<string, BilingualPair>> = {
  fullscreen: ['Fullscreen', '全屏'],
  fit: ['Fit', '全图'],
  zoomWindow: ['Zoom', '放大'],
  pan: ['Pan', '平移'],
  measures: ['Measure', '测量'],
  annotations: ['Markup', '批注'],
  bgColor: ['Theme', '外观'],
  bgDark: ['Dark', '深色'],
  bgLight: ['Light', '浅色'],
  bgGray: ['Gray', '护眼灰'],
  bgCycleTooltip: ['Cycle theme (Dark/Light/Gray)', '切换深色/浅色/护眼灰'],
  close: ['Close', '关闭'],
  collapse: ['Collapse', '收起'],
  measureLength: ['Length', '测量长度'],
  measureArea: ['Area', '测量面积'],
  measureCoord: ['Coord', '测量坐标'],
  measureArc: ['Arc', '测量弧长'],
  measureAngle: ['Angle', '测量角度'],
  measureProportion: ['Scale', '设置比例'],
  measureProportionApply: ['Apply', '应用'],
  measureArcStep1: ['Pick arc end', '指定圆弧端点'],
  measureArcStep2: ['Pick point on arc', '指定圆弧上一点'],
  measureArcLength: ['Arc', '弧长'],
  measureArcChord: ['Chord', '弦长'],
  annotationsToggle: ['Show markups', '显隐批注'],
  annHide: ['Hide', '隐藏'],
  annShow: ['Show', '显示'],
  annDone: ['Done', '完成批注'],
  annConfirm: ['Save', '确定'],
  annCancel: ['Cancel', '取消'],
  annDelete: ['Delete', '删除'],
  annInspect: ['View', '详情'],
  annTextPlaceholder: ['Enter text…', '输入文字…'],
  annReviewPlaceholder: ['Review comment…', '输入审图意见…'],
  annLeaderPlaceholder: ['Leader note…', '输入引线说明…'],
  annReviewTitle: ['Review comment', '审图意见'],
  annReviewShapeLabel: ['Region shape', '区域框型'],
  annReviewBorderLabel: ['Text border', '文字边框'],
  annStampTitle: ['Stamp presets', '审图章样式'],
  annPhotoTitle: ['Site photo', '现场照片'],
  annPhotoCaption: ['Caption (optional)', '照片说明（可选）'],
  annLineWidth: ['Width', '线宽'],
  annColor: ['Color', '颜色'],
  save: ['Export', '导出'],
  screenshot: ['Screenshot', '截图'],
  print: ['Print', '打印'],
  tools: ['Tools', '工具'],
  search: ['Search', '查找'],
  searchPlaceholder: ['Search text…', '搜索图纸文字…'],
  searchEmpty: ['No matches', '无匹配结果'],
  bookmarks: ['Bookmarks', '书签'],
  bookmarkAdd: ['Save view', '保存视角'],
  bookmarkEmpty: ['No bookmarks', '暂无书签'],
  layer: ['Layers', '图层'],
  layerListTitle: ['Layers', '图层列表'],
  layerAll: ['Show / Hide all', '全显 / 全隐'],
  layerShowAll: ['Show all', '全显'],
  layerHideAll: ['Hide all', '全隐'],
  layerFilterPlaceholder: ['Filter layers…', '筛选图层名称…'],
  layerEmpty: ['No matching layers', '无匹配图层'],
  layout: ['Layouts', '布局'],
  layoutListTitle: ['Layouts', '布局列表'],
  layoutEmpty: ['No layouts', '暂无布局'],
  loading: ['Loading drawing…', '正在加载图纸…'],
  savedScreenshot: ['Exported PNG', '已导出 PNG'],
  snapOn: ['Object snap ON (F3)', '对象捕捉已开启 (F3)'],
  snapOff: ['Object snap OFF (F3)', '对象捕捉已关闭 (F3)'],
  mTitleLen: ['Length', '长度'],
  mTitleArea: ['Area', '面积'],
  mTitlePerim: ['P', '周长'],
  mTitleCoord: ['Coord', '坐标'],
  mTitleAngle: ['Angle', '角度'],
  mTitleSupp: ['Supp', '补角'],
};

const NESTED_STRINGS: Readonly<Record<string, Readonly<Record<string, BilingualPair>>>> = {
  measureHints: {
    length: ['Pick 2 points', '点击两点测距'],
    area: ['Pick vertices, dbl-click to close', '依次点选顶点，双击闭合'],
    coordinate: ['Click for WCS (X,Y)', '点击读取坐标 (X,Y)'],
    arc: ['Pick arc or 3 points', '选圆弧或依次点三点'],
    angle: ['Pick vertex & 2 rays', '点选顶点与两边'],
    setProportion: ['Enter scale 1:N', '输入比例 (1:N)'],
  },
  annReviewShapes: {
    'rect-cloud': ['Rect cloud', '矩形云'],
    'freehand-cloud': ['Free cloud', '自由云'],
    rect: ['Rect', '矩形'],
    ellipse: ['Ellipse', '椭圆'],
    circle: ['Circle', '圆'],
  },
  annReviewBorders: {
    'all-border': ['Full box', '全边框'],
    'bottom-border': ['Underline', '下划线'],
    'no-border': ['None', '无边框'],
  },
  annColorLabels: {
    red: ['Red', '红'],
    amber: ['Amber', '琥珀'],
    yellow: ['Yellow', '黄'],
    emerald: ['Green', '绿'],
    cyan: ['Cyan', '青'],
    blue: ['Blue', '蓝'],
    violet: ['Violet', '紫'],
    contrast: ['Contrast', '对比'],
  },
  annHints: {
    freehand: ['Drag freehand', '拖动绘制手绘线'],
    arrow: ['Click 2 pts for arrow', '点两点绘箭头'],
    text: ['Click canvas for text', '点画布输文字'],
    'text:editing': ['Enter saves·Shift+Enter newline·Esc cancels', 'Enter确认·Shift+Enter换行·Esc取消'],
    'rev-cloud-poly': ['Drag or click vertices, dbl-click ends', '拖动或点顶点，双击结束'],
    'rev-cloud-poly:draft': ['Click vertices, dbl-click ends', '继续点顶点，双击结束'],
    'photo-pin': ['Click canvas for photo pin', '点画布放图钉'],
    'leader-arrow': ['Click leader tip', '点引线起点'],
    'leader-arrow:stage2': ['Click text anchor (Esc resets)', '点文字位置(Esc重选)'],
    'leader-arrow:stage3': ['Enter saves·Shift+Enter newline', 'Enter确认·Shift+Enter换行'],
    line: ['Click 2 pts for line', '点两点绘直线'],
    rect: ['Click 2 corners for rect', '点两点绘矩形'],
    ellipse: ['Click center & edge for ellipse', '点中心与边绘椭圆'],
    'rev-cloud-leader': ['Drag or 2 pts for area', '拖动或点两点框选区域'],
    'rev-cloud-leader:stage2': ['Click box pos (Esc redraws)', '点意见位置(Esc重绘)'],
    'rev-cloud-leader:stage3': ['Enter saves·Shift+Enter newline·Esc back', 'Enter确认·Shift+Enter换行·Esc退回'],
    stamp: ['Pick stamp then click canvas', '选章后点画布连续落章'],
    default: ['Pick a tool to annotate', '选择工具开始绘制'],
  },
  annKinds: {
    text: ['Text', '文字'],
    'leader-arrow': ['Leader', '引线'],
    'leader-ortho': ['Ortho', '正交引线'],
    'rev-cloud-rect': ['Cloud rect', '矩形云线'],
    'rev-cloud-poly': ['Cloud', '云线'],
    'rev-cloud-leader': ['Review', '审图'],
    line: ['Line', '直线'],
    arrow: ['Arrow', '箭头'],
    polyline: ['Polyline', '多段线'],
    rect: ['Rect', '矩形'],
    circle: ['Circle', '正圆'],
    ellipse: ['Ellipse', '椭圆'],
    polygon: ['Polygon', '多边形'],
    highlighter: ['Highlight', '荧光笔'],
    freehand: ['Freehand', '手绘线'],
    stamp: ['Stamp', '图章'],
    'photo-pin': ['Photo', '图片'],
  },
  snapKinds: {
    endpoint: ['Endpoint', '端点'],
    midpoint: ['Midpoint', '中点'],
    center: ['Center', '圆心'],
    quadrant: ['Quadrant', '象限点'],
    intersection: ['Intersection', '交点'],
    perpendicular: ['Perp', '垂足'],
    nearest: ['Nearest', '最近点'],
  },
};

const SIMPLIFIED_CHARS =
  '图测注观浅护关闭长积标设应圆点显隐确删详输审见线说区边样现场选宽颜导纸无书暂层筛两顶双读云椭绿蓝对绘头画继连换径总结签视称载开启补击坐与划红黄动制认续钉后择荧笔';
const TRADITIONAL_CHARS =
  '圖測註觀淺護關閉長積標設應圓點顯隱確刪詳輸審見線說區邊樣現場選寬顏導紙無書暫層篩兩頂雙讀雲橢綠藍對繪頭畫繼連換徑總結籤視稱載開啟補擊座與劃紅黃動製認續釘後擇螢筆';
const ZH_TW_OVERRIDES: Readonly<Record<string, string>> = {
  fullscreen: '全螢幕',
  layerListTitle: '圖層清單',
  layout: '配置',
  layoutListTitle: '配置清單',
  layoutEmpty: '尚無配置',
  loading: '正在載入圖紙…',
  print: '列印',
};

function toTraditional(text: string): string {
  let out = '';
  for (const ch of text) {
    const idx = SIMPLIFIED_CHARS.indexOf(ch);
    out += idx >= 0 ? TRADITIONAL_CHARS[idx]! : ch;
  }
  return out;
}

function buildLocale(index: 0 | 1, traditional: boolean): XCadSdkStrings {
  const result: Record<string, unknown> = {};
  for (const [key, pair] of Object.entries(FLAT_STRINGS)) {
    const base = pair[index];
    result[key] = traditional ? (ZH_TW_OVERRIDES[key] ?? toTraditional(base)) : base;
  }
  for (const [group, entries] of Object.entries(NESTED_STRINGS)) {
    const nested: Record<string, string> = {};
    for (const [key, pair] of Object.entries(entries)) {
      const base = pair[index];
      nested[key] = traditional ? toTraditional(base) : base;
    }
    result[group] = nested;
  }
  return result as unknown as XCadSdkStrings;
}

let cachedLocales: { en: XCadSdkStrings; zh: XCadSdkStrings; tw: XCadSdkStrings } | null = null;

export function getSdkStrings(language: XCadSdkLanguage | undefined): XCadSdkStrings {
  if (!cachedLocales) {
    cachedLocales = {
      en: buildLocale(0, false),
      zh: buildLocale(1, false),
      tw: buildLocale(1, true),
    };
  }
  if (language === 'en') return cachedLocales.en;
  if (language === 'zh-tw') return cachedLocales.tw;
  return cachedLocales.zh;
}
