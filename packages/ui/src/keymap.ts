/**
 * The single list of keyboard shortcuts. The settings page renders it; Tooltips and
 * `aria-keyshortcuts` should read their keys from `KEYS` so the two never drift.
 * Canonical key chords use ⌘. Localize only at display and accessibility boundaries.
 */
export type ShortcutGroup = { title: string; rows: [string, string][] };

export const KEYS = {
  open: '⌘O',
  pick: 'P',
  reject: 'X',
  info: 'I',
  overlay: 'D',
  crop: 'R',
  edit: 'E',
  focus: 'Shift+F',
  zoom: 'Z',
  clipping: 'J',
  rawMode: 'Shift+R',
  filmstrip: 'T',
  eyedropper: 'W',
  splitCompare: 'Y',
  beforeAfter: '\\',
  sidebar: '⌘B',
  commandPalette: '⌘K',
  quickPreview: 'Space',
  close: 'Esc',
  undo: '⌘Z',
  trash: '⌘⌫',
  search: '⌘F',
  importFiles: '⌘Enter',
  workflow: '⌘4',
  newWork: '⌘N',
} as const;

export const REVIEW_NAVIGATION = {
  ArrowUp: 'previous',
  ArrowDown: 'next',
  Home: 'first',
  End: 'last',
  PageUp: 'pageUp',
  PageDown: 'pageDown',
} as const;

const applePlatform =
  typeof navigator !== 'undefined' && /Mac|iPhone|iPad|iPod/.test(navigator.platform);

function canonicalChord(value: string): string {
  return value
    .replace(/Meta\+([^ ]+) Control\+\1/g, '⌘$1')
    .replace(/(?:Ctrl|Meta)\+/g, '⌘')
    .replace(/⌘\s*/g, '⌘')
    .replace(/⇧\s*/g, '⇧')
    .replace(/Shift\+(?=[A-Z])/g, '⇧')
    .replace(/Shift (?=[A-Z])/g, '⇧');
}

export function displayShortcut(value: string, apple = applePlatform): string {
  const keys = canonicalChord(value);
  return apple
    ? keys
    : keys.replaceAll('⌘', 'Ctrl+').replaceAll('⇧', 'Shift+').replaceAll('⌫', 'Backspace');
}

export function ariaShortcut(value?: string, apple = applePlatform): string | undefined {
  if (!value) return undefined;
  return canonicalChord(value)
    .replaceAll('⌘', apple ? 'Meta+' : 'Control+')
    .replaceAll('⇧', 'Shift+')
    .replaceAll('⌫', 'Backspace')
    .replaceAll('↵', 'Enter')
    .replace(/\bEsc\b/g, 'Escape')
    .replace(/\bCtrl\+/g, 'Control+');
}

export function isOpenShortcut(event: KeyboardEvent) {
  return (
    (event.ctrlKey || event.metaKey) &&
    !event.shiftKey &&
    !event.altKey &&
    event.key.toLowerCase() === 'o'
  );
}

export const SHORTCUT_GROUPS: ShortcutGroup[] = [
  {
    title: '图片库网格',
    rows: [
      ['打开单张照片', KEYS.open],
      ['全局命令面板（跳转图库 / 精选集 / 筛选）', '⌘ K'],
      ['打开应用设置 / 快捷键速查', '⌘ , / ?'],
      ['快速预览 / 打开照片', 'Space / Enter / 双击'],
      ['移动焦点（左右 / 上下一行）', '← → ↑ ↓'],
      ['首张 / 末张 / 翻一屏', 'Home / End / PgUp PgDn'],
      ['范围选择 / 增减选择 / 全选当前筛选', 'Shift 点击 / ⌘ 点击 / ⌘ A'],
      ['评级 / 清除评级（作用于所选）', '1–5 / 0'],
      ['降低 / 提高星级（作用于所选，饱和于 0–5 星）', '[ / ]'],
      ['留用 / 淘汰 / 清除旗标（作用于所选）', 'P / X / U'],
      ['红 / 黄 / 绿 / 蓝色标（再按清除）', '6 / 7 / 8 / 9'],
      ['移到废纸篓', '⌘ ⌫'],
      ['撤销上一次标记或移到废纸篓', '⌘ Z'],
      ['照片菜单', '右键 / Shift F10'],
      ['取消多选，否则关闭详情', 'Esc'],
      ['显示或隐藏详情', 'I'],
      ['显示或隐藏图片库侧栏', '⌘ B'],
      ['搜索当前图片库', '⌘ F'],
      ['照片 / 选片 / 概览', '⌘ 1 / 2 / 3'],
      ['导出成片（应用无损编辑与裁剪）', '⌘ ⇧ E'],
      ['以当前筛选开始选片', 'Shift C'],
    ],
  },
  {
    title: '工作流',
    rows: [
      ['打开工作流', KEYS.workflow],
      ['新建工作', KEYS.newWork],
      ['搜索工作', KEYS.search],
      ['切换工作 / 首项 / 末项', '↑ ↓ / Home / End'],
      ['撤销上一步', KEYS.undo],
    ],
  },
  {
    title: '导入',
    rows: [
      ['扫描来源（输入路径后）', 'Enter'],
      ['核对清单中移动或勾选文件', '↑ ↓ / Space'],
      ['首项 / 末项 / 翻一屏', 'Home / End / PgUp PgDn'],
      ['导入已选文件，扫描期间可选择自动导入新文件', KEYS.importFiles],
    ],
  },
  {
    title: '查看窗口',
    rows: [
      ['上一张 / 下一张', '← / →'],
      ['进入或收起无损暗房编辑', 'E'],
      ['进入或退出裁剪与拉直', 'R'],
      ['显示或隐藏底部胶片条', 'T'],
      ['评级 / 清除评级', '1–5 / 0'],
      ['降低 / 提高星级（饱和于 0–5 星）', '[ / ]'],
      ['留用 / 淘汰 / 清除旗标', 'P / X / U'],
      ['红 / 黄 / 绿 / 蓝色标（再按清除）', '6 / 7 / 8 / 9'],
      ['显示或隐藏叠加信息', 'D'],
      ['影像信息', 'I'],
      ['显示或隐藏相机对焦点', 'Shift F'],
      ['适合窗口 ↔ 原生像素 1:1', 'Z / 双击'],
      ['高光 / 暗部溢出警告', 'J'],
      ['自动预览 ↔ 优先 RAW 显影', 'Shift R'],
      ['全屏', 'F'],
      ['导出成片（JPEG）', '⌘ ⇧ E'],
      ['移到废纸篓', '⌘ ⌫'],
      ['撤销上一次标记或移到废纸篓', '⌘ Z'],
      ['切换到选片', 'Shift C'],
      ['退出全屏 / 返回网格', 'Esc / Space'],
    ],
  },
  {
    title: '无损编辑暗房',
    rows: [
      ['进入 / 收起编辑工作台', 'E'],
      ['一键智能优化', '⌘ U'],
      ['按住快速预览原图', '\\'],
      ['开启 / 关闭分屏前后对比', 'Y'],
      ['白平衡灰点吸管', 'W'],
      ['裁剪与自由拉直 / 切换构图参考线 / 翻转比例', 'R / O / X'],
      ['局部蒙版面板 / 切换蒙版叠加预览', 'M / O'],
      ['白色 / 黑色色阶溢出阈值预览', 'Alt + 拖动滑块'],
      ['单参数智能自动计算 / 复位', 'Shift + 双击 / 双击'],
      ['适合窗口 ↔ 原生像素 1:1', 'Space / Z'],
      ['高光 / 暗部溢出警告', 'J'],
      ['撤销 / 重做编辑步骤', '⌘ Z / ⌘ ⇧ Z'],
      ['立即同步保存无损配方', '⌘ S'],
      ['复制 / 粘贴调色参数', '⌘ ⇧ C / ⌘ ⇧ V'],
      ['导出成片（JPEG）', '⌘ ⇧ E'],
      ['显示或隐藏底部胶片条', 'T'],
      ['退出裁剪或收起编辑面板', 'Esc'],
    ],
  },
  {
    title: '选图模式',
    rows: [
      ['打星 / 清除星级', '1–5 / 0'],
      ['降低 / 提高星级（饱和于 0–5 星）', '[ / ]'],
      ['留用 / 淘汰 / 清除旗标', 'P / X / U'],
      ['红 / 黄 / 绿 / 蓝色标（再按清除）', '6 / 7 / 8 / 9'],
      ['单张 / 2·4 图同步对比', 'G / C'],
      ['直接进入暗房微调当前照片', 'E'],
      ['显示或隐藏底部胶片条', 'T'],
      ['适合窗口 ↔ 原生像素 1:1', 'Z'],
      ['高光 / 暗部溢出警告', 'J'],
      ['自动预览 ↔ 优先 RAW 显影', 'Shift R'],
      ['撤销上一次标记', '⌘ Z'],
      ['显示或隐藏叠加信息', 'Tab / D'],
      ['显示或隐藏相机对焦点', 'Shift F'],
      ['切回普通查看', 'Shift C'],
      ['退出选片或返回网格', 'Esc / Space'],
    ],
  },
];
