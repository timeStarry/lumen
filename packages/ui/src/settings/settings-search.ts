import type { IconName } from '../Icon';
import { SHORTCUT_GROUPS } from '../keymap';

export type SettingsSectionId =
  | 'settings-appearance'
  | 'settings-browsing'
  | 'settings-shortcuts'
  | 'settings-edit'
  | 'settings-cache'
  | 'settings-ai'
  | 'settings-about';

export interface SettingsSectionMeta {
  id: SettingsSectionId;
  label: string;
  icon: IconName;
  title: string;
  subtitle: string;
}

export interface SettingsNavGroup {
  id: 'app' | 'workflow' | 'system';
  label: string;
  items: readonly SettingsSectionMeta[];
}

export const SETTINGS_NAV_GROUPS: readonly SettingsNavGroup[] = [
  {
    id: 'app',
    label: '应用',
    items: [
      {
        id: 'settings-appearance',
        label: '外观',
        icon: 'sun',
        title: '外观',
        subtitle: '调整界面主题色与动效反馈，保持安静专注的看图体验。',
      },
      {
        id: 'settings-browsing',
        label: '浏览与选片',
        icon: 'eye',
        title: '浏览与选片',
        subtitle: '配置图库默认排序、查看器预加载与高速选片交互行为。',
      },
      {
        id: 'settings-shortcuts',
        label: '快捷键',
        icon: 'clipboard',
        title: '快捷键',
        subtitle: '图片库、查看器、暗房编辑与选图模式的全部键盘热键速查。',
      },
    ],
  },
  {
    id: 'workflow',
    label: '修图与数据',
    items: [
      {
        id: 'settings-edit',
        label: '编辑与导出',
        icon: 'adjustments-horizontal',
        title: '编辑与导出',
        subtitle: '设置 RAW + JPG 编辑默认目标、XMP 元数据同步与成片导出目录。',
      },
      {
        id: 'settings-cache',
        label: '缓存与离线',
        icon: 'device-floppy',
        title: '缓存与离线',
        subtitle: '管理本地预览缓存配额、目录迁移、自动回收与离线固定原片。',
      },
      {
        id: 'settings-ai',
        label: '智能与 AI',
        icon: 'sparkles',
        title: '智能与 AI',
        subtitle: '配置端内 CLI 与 AI Agent 集成、ONNX 推理运行时及本地增强模型。',
      },
    ],
  },
  {
    id: 'system',
    label: '系统',
    items: [
      {
        id: 'settings-about',
        label: '关于',
        icon: 'info-circle',
        title: '关于',
        subtitle: '查看版本信息、软件更新状态、本地数据目录与诊断摘要。',
      },
    ],
  },
] as const;

export const SETTINGS_SECTIONS: readonly SettingsSectionMeta[] = SETTINGS_NAV_GROUPS.flatMap(
  (group) => group.items,
);

export const SETTINGS_SECTION_MAP: Record<SettingsSectionId, SettingsSectionMeta> = Object.fromEntries(
  SETTINGS_SECTIONS.map((section) => [section.id, section]),
) as Record<SettingsSectionId, SettingsSectionMeta>;

export const SETTINGS_HASH_ALIASES: Record<string, SettingsSectionId> = {
  '#settings-general': 'settings-appearance',
  '#settings-export': 'settings-edit',
};

export function resolveSettingsHash(hash: string): SettingsSectionId {
  const aliased = SETTINGS_HASH_ALIASES[hash];
  if (aliased) return aliased;
  const matched = SETTINGS_SECTIONS.find((section) => `#${section.id}` === hash);
  return matched ? matched.id : 'settings-appearance';
}

export interface SettingsSearchEntry {
  id: string;
  sectionId: SettingsSectionId;
  groupTitle: string;
  title: string;
  summary: string;
  keywords: readonly string[];
  settingId: string;
  fallbackSettingId?: string;
  shortcut?: string;
  isShortcut?: boolean;
  desktopOnly?: boolean;
  browserOnly?: boolean;
}

const STATIC_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  // 外观
  {
    id: 'appearance-theme',
    sectionId: 'settings-appearance',
    groupTitle: '主题与动效',
    title: '外观主题',
    summary: '切换深色、浅色或跟随系统主题色',
    keywords: ['theme', 'dark', 'light', 'system', '外观', '主题', '深色', '浅色', '暗色', '跟随系统'],
    settingId: 'appearance-theme',
  },
  {
    id: 'appearance-motion',
    sectionId: 'settings-appearance',
    groupTitle: '主题与动效',
    title: '界面动效',
    summary: '控制弹簧回弹、转场动画与减少动效偏好',
    keywords: ['motion', 'animation', 'reduced', 'spring', '动效', '动画', '过渡', '减少动效'],
    settingId: 'appearance-motion',
  },

  // 浏览与选片
  {
    id: 'browsing-viewer-window',
    sectionId: 'settings-browsing',
    groupTitle: '查看与选片',
    title: '在独立窗口中查看照片',
    summary: '设置预览和选片时使用当前窗口或打开新窗口',
    keywords: ['viewer', 'window', 'preview', '双击', '独立窗口', '查看器', '新窗口', '预览', '选片', '双屏'],
    settingId: 'browsing-viewer-window',
  },
  {
    id: 'browsing-prefetch',
    sectionId: 'settings-browsing',
    groupTitle: '查看与选片',
    title: '查看器预加载',
    summary: '沿翻页方向提前加载后续照片',
    keywords: ['prefetch', 'preload', 'viewer', 'decode', '预加载', '预取', '查看器', '翻页'],
    settingId: 'browsing-prefetch',
  },
  {
    id: 'browsing-auto-advance',
    sectionId: 'settings-browsing',
    groupTitle: '查看与选片',
    title: '打标后自动下一张',
    summary: '打星、打旗或标色后自动翻到下一张照片',
    keywords: ['auto advance', 'cull', 'culling', 'rating', 'flag', '选片', '打标', '自动下一张', '星级', '旗标'],
    settingId: 'browsing-auto-advance',
  },
  {
    id: 'browsing-toolbar-autohide',
    sectionId: 'settings-browsing',
    groupTitle: '查看与选片',
    title: '自动隐藏查看器顶栏',
    summary: '控制查看器顶部工具栏半透明悬浮隐去或固定常驻',
    keywords: ['toolbar', 'header', 'autohide', 'viewer', '顶栏', '工具栏', '自动隐藏'],
    settingId: 'browsing-toolbar-autohide',
  },
  {
    id: 'browsing-overlay-fades',
    sectionId: 'settings-browsing',
    groupTitle: '查看与选片',
    title: '叠加信息随工具栏淡出',
    summary: '控制查看器四角 EXIF 与叠加信息是否随工具栏隐藏',
    keywords: ['overlay', 'hud', 'exif', 'fade', '叠加信息', '淡出', '四角信息'],
    settingId: 'browsing-overlay-fades',
  },
  {
    id: 'browsing-default-sort',
    sectionId: 'settings-browsing',
    groupTitle: '图片库与索引',
    title: '图片库默认排序',
    summary: '设置进入图片库或重置视图时的默认排序字段与方向',
    keywords: ['sort', 'order', 'library', 'date', 'filename', '排序', '默认排序', '图片库', '升序', '降序'],
    settingId: 'browsing-default-sort',
  },
  {
    id: 'browsing-pregenerate',
    sectionId: 'settings-browsing',
    groupTitle: '图片库与索引',
    title: '扫描后预生成缩略图',
    summary: '扫描本地库后在后台按当前网格尺寸预渲染缩略图',
    keywords: ['thumbnail', 'pregenerate', 'scan', 'preview', '缩略图', '预生成', '扫描'],
    settingId: 'browsing-pregenerate',
    desktopOnly: true,
  },
  {
    id: 'browsing-watch',
    sectionId: 'settings-browsing',
    groupTitle: '图片库与索引',
    title: '自动更新本地图片库',
    summary: '监听本地文件夹新增、删除、移动或改名并自动重新索引',
    keywords: ['watch', 'monitor', 'reindex', 'sync', '监听', '自动更新', '索引', '本地库'],
    settingId: 'browsing-watch',
    desktopOnly: true,
  },

  // 编辑与导出
  {
    id: 'edit-pair-target',
    sectionId: 'settings-edit',
    groupTitle: '编辑与元数据',
    title: '配对 RAW + JPG 编辑目标',
    summary: '开启 RAW + JPG 合并显示时按 E 进入编辑的默认源文件',
    keywords: ['raw', 'jpg', 'jpeg', 'pair', 'edit', 'nef', 'arw', 'cr3', '配对', '合并', '编辑目标'],
    settingId: 'edit-pair-target',
  },
  {
    id: 'edit-xmp-sync',
    sectionId: 'settings-edit',
    groupTitle: '编辑与元数据',
    title: '自动同步 .xmp 伴随文件',
    summary: '打标、编辑或交给外部编辑器时，更新同名 .xmp 伴随文件',
    keywords: ['xmp', 'sidecar', 'metadata', 'lightroom', 'acr', '伴随文件', '元数据', '同步'],
    settingId: 'edit-xmp-sync',
  },
  {
    id: 'edit-xmp-network',
    sectionId: 'settings-edit',
    groupTitle: '编辑与元数据',
    title: '同步网络图片库的 .xmp',
    summary: '选择是否自动联网读写 WebDAV 或 S3 伴随文件',
    keywords: ['xmp', 'webdav', 's3', 'nas', '同步', '远端', '联网', '写入'],
    settingId: 'edit-xmp-network',
    desktopOnly: true,
  },
  {
    id: 'edit-save-mode',
    sectionId: 'settings-edit',
    groupTitle: '导出成片（JPEG）',
    title: '成片默认导出位置',
    summary: '设置导出成片（JPEG）时的默认保存目录模式',
    keywords: ['export', 'save', 'jpeg', 'jpg', 'output', 'directory', '导出', '成片', '保存位置', '目录'],
    settingId: 'edit-save-mode',
  },
  {
    id: 'edit-save-subfolder',
    sectionId: 'settings-edit',
    groupTitle: '导出成片（JPEG）',
    title: '导出子文件夹名称',
    summary: '按子文件夹导出时在原片目录下自动创建的目录名称',
    keywords: ['subfolder', 'folder', 'export', '子文件夹', '导出目录'],
    settingId: 'edit-save-subfolder',
    fallbackSettingId: 'edit-save-mode',
  },
  {
    id: 'edit-save-fixed-dir',
    sectionId: 'settings-edit',
    groupTitle: '导出成片（JPEG）',
    title: '固定导出文件夹',
    summary: '指定成片固定导出的目标文件夹路径',
    keywords: ['fixed', 'directory', 'path', 'export', '固定目录', '导出文件夹'],
    settingId: 'edit-save-fixed-dir',
    fallbackSettingId: 'edit-save-mode',
  },
  {
    id: 'edit-save-ask',
    sectionId: 'settings-edit',
    groupTitle: '导出成片（JPEG）',
    title: '导出成片前每次询问',
    summary: '控制点击导出成片时是否打开确认弹窗或按上次预设静默出片',
    keywords: ['ask', 'confirm', 'silent', 'export', '询问', '静默导出', '弹窗'],
    settingId: 'edit-save-ask',
  },

  // 缓存与离线
  {
    id: 'cache-browser-note',
    sectionId: 'settings-cache',
    groupTitle: '缓存与离线',
    title: '本地缓存与离线保留（桌面应用）',
    summary: '缓存位置、容量上限与离线固定原片需在桌面应用中设置',
    keywords: ['cache', 'offline', 'quota', 'location', 'clean', '缓存', '离线', '配额', '目录', '清理'],
    settingId: 'cache-panel',
    browserOnly: true,
  },
  {
    id: 'cache-location',
    sectionId: 'settings-cache',
    groupTitle: '存储占用与缓存目录',
    title: '缓存目录与清理',
    summary: '查看当前缓存占用、更改缓存位置、迁移或清理缓存',
    keywords: ['cache', 'location', 'clean', 'migrate', 'disk', 'storage', '缓存', '目录', '迁移', '清理', '空间'],
    settingId: 'cache-location',
    fallbackSettingId: 'cache-panel',
    desktopOnly: true,
  },
  {
    id: 'cache-budget',
    sectionId: 'settings-cache',
    groupTitle: '容量上限与回收策略',
    title: '缓存最大容量',
    summary: '设置本地预览与远端缓存的总空间配额（GiB）',
    keywords: ['budget', 'quota', 'limit', 'gib', 'gb', 'cache', '配额', '上限', '容量', '最大容量'],
    settingId: 'cache-budget',
    fallbackSettingId: 'cache-panel',
    desktopOnly: true,
  },
  {
    id: 'cache-preview',
    sectionId: 'settings-cache',
    groupTitle: '容量上限与回收策略',
    title: '远端预览获取',
    summary: '选择网络存储（WebDAV / S3 / NAS）的预览与原片缓存模式',
    keywords: ['remote', 'preview', 'stream', 'memory', 'nas', 'webdav', 's3', '远端预览', '纯内存', '轻量预览'],
    settingId: 'cache-preview',
    fallbackSettingId: 'cache-panel',
    desktopOnly: true,
  },
  {
    id: 'cache-reclaim',
    sectionId: 'settings-cache',
    groupTitle: '容量上限与回收策略',
    title: '普通原图自动回收',
    summary: '配置超过期限未访问的非固定原图缓存自动释放周期',
    keywords: ['reclaim', 'evict', 'days', 'expire', '自动回收', '释放', '过期'],
    settingId: 'cache-reclaim',
    fallbackSettingId: 'cache-panel',
    desktopOnly: true,
  },
  {
    id: 'cache-pinned',
    sectionId: 'settings-cache',
    groupTitle: '离线固定照片',
    title: '离线固定照片',
    summary: '查看或解除已离线固定在本地的原图文件',
    keywords: ['offline', 'pin', 'pinned', '离线', '固定', '本地保留'],
    settingId: 'cache-pinned',
    fallbackSettingId: 'cache-panel',
    desktopOnly: true,
  },

  // 智能与 AI
  {
    id: 'ai-cli',
    sectionId: 'settings-ai',
    groupTitle: '端内附带 CLI 与 AI Agent 集成',
    title: '随附命令行工具（lumen-cli）',
    summary: '将 lumen-cli 注册到系统 PATH 并执行通道自检',
    keywords: ['cli', 'lumen-cli', 'path', 'terminal', 'probe', '命令行', '终端', '通道自检'],
    settingId: 'ai-cli',
  },
  {
    id: 'ai-agent',
    sectionId: 'settings-ai',
    groupTitle: '端内附带 CLI 与 AI Agent 集成',
    title: 'AI Agent 快速接入',
    summary: '复制 Agent 引导指令或导出 SKILL.md 技能指南',
    keywords: ['agent', 'skill', 'prompt', 'claude', 'codex', 'antigravity', '智能体', '引导指令', '技能'],
    settingId: 'ai-agent',
  },
  {
    id: 'ai-builtin-engine',
    sectionId: 'settings-ai',
    groupTitle: '内置光学与智能引擎',
    title: '纯本地白盒计算引擎',
    summary: '离线自动调平、白平衡、光影色彩、小波降噪与镜头校正',
    keywords: ['rust', 'whitebox', 'level', 'wb', 'auto', '白盒', '计算引擎', '离线', '自动优化'],
    settingId: 'ai-builtin-engine',
  },
  {
    id: 'ai-onnx-runtime',
    sectionId: 'settings-ai',
    groupTitle: 'ONNX 推理运行时',
    title: 'ONNX Runtime 共享运行库',
    summary: '自动探测系统 ONNX Runtime 或手动导入覆盖硬件加速运行库',
    keywords: ['onnx', 'ort', 'runtime', 'directml', 'coreml', 'gpu', 'dll', '运行库', '推理', '运行时', '硬件加速'],
    settingId: 'ai-onnx-runtime',
  },
  {
    id: 'ai-models',
    sectionId: 'settings-ai',
    groupTitle: '本地 AI 增强模型（可选）',
    title: '本地 AI 增强模型（超分 / 深度降噪）',
    summary: '按需导入或校验 Real-ESRGAN 超分辨率放大与 NAFNet 深度高感降噪模型',
    keywords: ['model', 'superres', 'super-res', 'esrgan', 'realesrgan', 'denoise', 'nafnet', 'onnx', '超分', '超分辨率', '放大', '降噪', '高感降噪', '模型'],
    settingId: 'ai-models',
  },

  // 关于
  {
    id: 'about-update-status',
    sectionId: 'settings-about',
    groupTitle: '软件更新',
    title: '版本状态与检查更新',
    summary: '检查 Lumen 最新版本、查看更新内容并重启安装',
    keywords: ['update', 'version', 'upgrade', 'release', '更新', '版本', '检查更新', '升级'],
    settingId: 'about-update-status',
  },
  {
    id: 'about-auto-update',
    sectionId: 'settings-about',
    groupTitle: '软件更新',
    title: '自动检查更新',
    summary: '启动应用时在后台静默检查新版本',
    keywords: ['auto update', 'background', '自动检查更新', '自动更新'],
    settingId: 'about-auto-update',
    fallbackSettingId: 'about-update-status',
  },
  {
    id: 'about-data-dir',
    sectionId: 'settings-about',
    groupTitle: '数据与支持',
    title: '本地目录与索引（打开数据目录）',
    summary: '在访达或资源管理器中查看目录数据库与日志位置',
    keywords: ['data', 'directory', 'database', 'logs', 'folder', '数据目录', '日志', '数据库'],
    settingId: 'about-data-dir',
    desktopOnly: true,
  },
  {
    id: 'about-diagnostics',
    sectionId: 'settings-about',
    groupTitle: '数据与支持',
    title: '技术支持诊断摘要',
    summary: '复制脱敏的版本与平台环境信息用于反馈排查',
    keywords: ['diagnostics', 'support', 'bug', 'copy', '诊断', '诊断摘要', '环境信息', '反馈'],
    settingId: 'about-diagnostics',
  },
];

export function buildSettingsSearchEntries(options: { desktop: boolean }): SettingsSearchEntry[] {
  const entries: SettingsSearchEntry[] = STATIC_SEARCH_ENTRIES.filter((entry) => {
    if (entry.desktopOnly && !options.desktop) return false;
    if (entry.browserOnly && options.desktop) return false;
    return true;
  });
  SHORTCUT_GROUPS.forEach((group, groupIndex) => {
    group.rows.forEach(([action, keys], rowIndex) => {
      entries.push({
        id: `shortcut-${groupIndex}-${rowIndex}`,
        sectionId: 'settings-shortcuts',
        groupTitle: group.title,
        title: action,
        summary: '',
        keywords: ['shortcut', 'hotkey', 'keymap', '快捷键', '热键', group.title, keys],
        settingId: `shortcuts-group-${groupIndex}`,
        shortcut: keys,
        isShortcut: true,
      });
    });
  });
  return entries;
}

function scoreField(text: string, token: string): number {
  const lower = text.toLowerCase();
  if (lower === token) return 120;
  if (lower.startsWith(token)) return 90;
  const idx = lower.indexOf(token);
  if (idx >= 0) return Math.max(50, 75 - idx);
  let ti = 0;
  for (let i = 0; i < lower.length && ti < token.length; i += 1) {
    if (lower[i] === token[ti]) ti += 1;
  }
  return ti === token.length ? 25 : 0;
}

export interface SettingsSearchGroup {
  sectionId: SettingsSectionId;
  sectionLabel: string;
  items: SettingsSearchEntry[];
  totalInSection: number;
  overflowCount: number;
}

export interface SettingsSearchResult {
  query: string;
  totalMatches: number;
  sectionCounts: Partial<Record<SettingsSectionId, number>>;
  groups: SettingsSearchGroup[];
}

export function searchSettings(
  query: string,
  options: { desktop: boolean; maxShortcuts?: number },
): SettingsSearchResult {
  const trimmed = query.trim();
  const tokens = trimmed
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  if (tokens.length === 0) {
    return { query: trimmed, totalMatches: 0, sectionCounts: {}, groups: [] };
  }

  const maxShortcuts = options.maxShortcuts ?? 6;
  const entries = buildSettingsSearchEntries({ desktop: options.desktop });
  const buckets = new Map<SettingsSectionId, Array<{ entry: SettingsSearchEntry; score: number }>>();

  for (const entry of entries) {
    const section = SETTINGS_SECTION_MAP[entry.sectionId];
    let total = 0;
    let matchedAll = true;
    for (const token of tokens) {
      const titleScore = scoreField(entry.title, token) * 2;
      const summaryScore = scoreField(entry.summary, token);
      const groupScore = scoreField(entry.groupTitle, token);
      const sectionScore = scoreField(section.label, token);
      const kwScore = entry.keywords.reduce((best, kw) => Math.max(best, scoreField(kw, token)), 0);
      const best = Math.max(titleScore, summaryScore, groupScore, sectionScore, kwScore);
      if (best === 0) {
        matchedAll = false;
        break;
      }
      total += best;
    }
    if (matchedAll) {
      const bucket = buckets.get(entry.sectionId) ?? [];
      bucket.push({ entry, score: total });
      buckets.set(entry.sectionId, bucket);
    }
  }

  const sectionCounts: Partial<Record<SettingsSectionId, number>> = {};
  const groups: SettingsSearchGroup[] = [];
  let totalMatches = 0;

  for (const section of SETTINGS_SECTIONS) {
    const hits = buckets.get(section.id);
    if (!hits || hits.length === 0) continue;
    hits.sort((a, b) => b.score - a.score);
    const totalInSection = hits.length;
    sectionCounts[section.id] = totalInSection;
    totalMatches += totalInSection;
    const capped =
      section.id === 'settings-shortcuts' && totalInSection > maxShortcuts
        ? hits.slice(0, maxShortcuts)
        : hits;
    groups.push({
      sectionId: section.id,
      sectionLabel: section.label,
      items: capped.map((h) => h.entry),
      totalInSection,
      overflowCount: Math.max(0, totalInSection - capped.length),
    });
  }

  return {
    query: trimmed,
    totalMatches,
    sectionCounts,
    groups,
  };
}
