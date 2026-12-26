import type { XCadSdkLanguage } from './types.js';

export interface XCadSdkStrings {
  fullscreen: string;
  exitFullscreen: string;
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
  measureArcRadius: string;
  measureArcChord: string;
  measureCopy: string;
  measureCopied: string;
  annHide: string;
  annShow: string;
  annConfirm: string;
  annCancel: string;
  annDelete: string;
  annInspect: string;
  annViewPhoto: string;
  annTextPlaceholder: string;
  annReviewPlaceholder: string;
  annLeaderPlaceholder: string;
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
  loadFailed: string;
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

/** Packed `key~en~zh` bilingual table (empty `en` capitalizes `key`); `zh-tw` derives from `zh`. */
const FLAT_RAW =
  'fullscreen~~全屏\nexitFullscreen~Exit fullscreen~退出全屏\nfit~~全图\nzoomWindow~Zoom~放大\npan~~平移\nmeasures~Measure~测量\nannotations~Markup~批注\nbgColor~Theme~外观\nbgDark~Dark~深色\nbgLight~Light~浅色\nbgGray~Gray~护眼灰\nbgCycleTooltip~Cycle theme (Dark/Light/Gray)~切换深色/浅色/护眼灰\nclose~~关闭\nmeasureLength~Length~测量长度\nmeasureArea~Area~测量面积\nmeasureCoord~Coord~测量坐标\nmeasureArc~Arc~测量弧长\nmeasureAngle~Angle~测量角度\nmeasureProportion~Scale~设置比例\nmeasureProportionApply~Apply~应用\nmeasureArcStep1~Pick arc end~指定圆弧端点\nmeasureArcStep2~Pick point on arc~指定圆弧上一点\nmeasureArcLength~Arc~弧长\nmeasureArcRadius~Radius~半径\nmeasureArcChord~Chord~弦长\nmeasureCopy~Copy~复制\nmeasureCopied~Copied~已复制\nannHide~Hide~隐藏\nannShow~Show~显示\nannConfirm~Save~确定\nannCancel~Cancel~取消\nannDelete~Delete~删除\nannInspect~View~详情\nannViewPhoto~View photos~查看照片\nannTextPlaceholder~Enter text…~输入文字…\nannReviewPlaceholder~Review comment…~输入审图意见…\nannLeaderPlaceholder~Leader note…~输入引线说明…\nannReviewShapeLabel~Region shape~区域框型\nannReviewBorderLabel~Text border~文字边框\nannStampTitle~Stamp presets~审图章样式\nannPhotoTitle~Site photo~现场照片\nannPhotoCaption~Caption (optional)~照片说明（可选）\nannLineWidth~Width~线宽\nannColor~Color~颜色\nlayer~Layers~图层\nlayerListTitle~Layers~图层列表\nlayerAll~Show / Hide all~全显 / 全隐\nlayerShowAll~Show all~全显\nlayerHideAll~Hide all~全隐\nlayerFilterPlaceholder~Filter layers…~筛选图层名称…\nlayerEmpty~No matching layers~无匹配图层\nlayout~Layouts~布局\nlayoutListTitle~Layouts~布局列表\nlayoutEmpty~No layouts~暂无布局\nloading~Loading drawing…~正在加载图纸…\nloadFailed~Failed to load drawing~图纸加载失败\nsnapOn~Object snap ON (F3)~对象捕捉已开启 (F3)\nsnapOff~Object snap OFF (F3)~对象捕捉已关闭 (F3)\nmTitleLen~Length~长度\nmTitleArea~Area~面积\nmTitlePerim~P~周长\nmTitleCoord~Coord~坐标\nmTitleAngle~Angle~角度\nmTitleSupp~Supp~补角';

const NESTED_RAW =
  '@measureHints\nlength~Pick 2 points to measure distance~点击图纸两点，测量直线段净距\narea~Pick polygon vertices, dbl-click or right-click to close~依次拾取多边形顶点，双击或右键闭合计算面积\ncoordinate~Snap any endpoint or intersection for WCS (X, Y)~捕捉任意端点或交点，读取世界坐标系 (X, Y)\narc~Click an arc, or pick start, end, and point on arc~单击圆弧图元，或依次拾取起点、端点、弧上一点\nangle~Pick vertex and two ray points to measure angle~依次拾取角顶点与两条边方向点，测量夹角\nsetProportion~Enter drawing scale (default 1:1)~输入图纸比例（默认 1:1）\n@annReviewShapes\nrect-cloud~Rect cloud~矩形云\nfreehand-cloud~Free cloud~自由云\nrect~~矩形\nellipse~~椭圆\ncircle~~圆\n@annReviewBorders\nall-border~Full box~全边框\nbottom-border~Underline~下划线\nno-border~None~无边框\n@annColorLabels\nred~~红\namber~~琥珀\nyellow~~黄\nemerald~Green~绿\ncyan~~青\nblue~~蓝\nviolet~~紫\ncontrast~~对比\n@annHints\nfreehand~Drag to draw freehand~按住拖动自由绘制手绘线\narrow~Drag or click 2 points to draw arrow~按住拖动或点击两点绘制箭头\ntext~Click canvas to enter text~点击画布输入文字\ntext:editing~Enter text (Enter confirms · Shift+Enter newline · Esc cancels)~输入批注文字（Enter 确认 · Shift+Enter 换行 · Esc 取消）\nrev-cloud-poly~Drag to draw cloud (close at start), or click vertices~按住拖动绘制云线（回起点闭合），或依次点击顶点\nrev-cloud-poly:draft~Click cloud vertices, dbl-click or return to start to close~依次点击云线顶点，双击或回起点闭合结束\nphoto-pin~Click canvas to place site photo pin~点击画布定位现场照片图钉\nleader-arrow~Click to set leader arrow start~点击确定引线箭头起点\nleader-arrow:stage2~Click to place leader text (Esc resets start)~点击确定引线文字位置（Esc 重选起点）\nleader-arrow:stage3~Enter leader note (Enter confirms · Shift+Enter newline)~输入引线说明（Enter 确认 · Shift+Enter 换行）\nline~Drag or click 2 points to draw line~按住拖动或点击两点绘制直线\nrect~Drag or click 2 points to draw rectangle~按住拖动或点击两点绘制矩形\nellipse~Drag or click 2 points to draw ellipse~按住拖动或点击两点绘制椭圆\nrev-cloud-leader~Drag to box review region~按下拖动框选审图区域\nrev-cloud-leader:stage2~Click to place review comment box (Esc redraws region)~点击确定意见框位置（Esc 重绘区域）\nrev-cloud-leader:stage3~Enter review comment (Enter confirms · Shift+Enter newline · Esc back)~输入审图意见（Enter 确认 · Shift+Enter 换行 · Esc 退回定位）\nstamp~Pick a stamp preset, then click canvas to place~选择审图章样式后，点击画布放置图章\ndefault~Click or drag on canvas to annotate~在画布上点击或拖动以绘制批注\n@annKinds\ntext~~文字\nleader-arrow~Leader~引线\nleader-ortho~Ortho~正交引线\nrev-cloud-rect~Cloud rect~矩形云线\nrev-cloud-poly~Cloud~云线\nrev-cloud-leader~Review~审图\nline~~直线\narrow~~箭头\npolyline~~多段线\nrect~~矩形\ncircle~~正圆\nellipse~~椭圆\npolygon~~多边形\nhighlighter~Highlight~荧光笔\nfreehand~~手绘线\nstamp~~图章\nphoto-pin~Photo~图片\n@snapKinds\nendpoint~~端点\nmidpoint~~中点\ncenter~~圆心\nquadrant~~象限点\nintersection~~交点\nperpendicular~Perp~垂足\nnearest~~最近点';

const SIMPLIFIED_CHARS =
  '图测注观浅护关闭长积标设应圆点显隐确删详输审见线说区边样现场选宽颜纸无暂层筛两顶双读云椭绿蓝对绘头画换结称载开启补击坐与划红黄动制认钉后择荧笔净计键单条夹败径复';
const TRADITIONAL_CHARS =
  '圖測註觀淺護關閉長積標設應圓點顯隱確刪詳輸審見線說區邊樣現場選寬顏紙無暫層篩兩頂雙讀雲橢綠藍對繪頭畫換結稱載開啟補擊座與劃紅黃動製認釘後擇螢筆淨計鍵單條夾敗徑複';
const ZH_TW_OVERRIDES: Readonly<Record<string, string>> = {
  fullscreen: '全螢幕',
  exitFullscreen: '退出全螢幕',
  layerListTitle: '圖層清單',
  layout: '配置',
  layoutListTitle: '配置清單',
  layoutEmpty: '尚無配置',
  loading: '正在載入圖紙…',
  loadFailed: '圖紙載入失敗',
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
  const pick = (parts: string[]) => parts[index + 1] || parts[0]![0]!.toUpperCase() + parts[0]!.slice(1);
  const result: Record<string, unknown> = {};
  for (const line of FLAT_RAW.split('\n')) {
    const parts = line.split('~');
    const key = parts[0]!;
    const base = pick(parts);
    result[key] = traditional ? (ZH_TW_OVERRIDES[key] ?? toTraditional(base)) : base;
  }
  let cur: Record<string, string> = {};
  for (const line of NESTED_RAW.split('\n')) {
    if (line.startsWith('@')) {
      cur = {};
      result[line.slice(1)] = cur;
    } else {
      const parts = line.split('~');
      const base = pick(parts);
      cur[parts[0]!] = traditional ? toTraditional(base) : base;
    }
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
