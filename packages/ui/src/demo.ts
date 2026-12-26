import { browserCullMarks } from './library/cull-snapshot';
import {
  formatDurationSeconds,
  histogramFromPixels,
  isVideoExtension,
  validCrop,
  type Asset,
  type Collection,
  type ColorLabel,
  type Crop,
  type Library,
  TIER_PIXELS,
  type Preview,
  type PreviewTier,
  type AssetListOptions,
  type Flag,
  type SmartCollectionRules,
} from './model';
import { applyBrowserMarks } from './library/marks';
import { browserAssetFacets, browserAssetList } from './workspace';
import type { AiPacksSnapshot, AiPackView } from './api';
import {
  applySections,
  defaultRecipe,
  extractSections,
  isIdentityRecipe,
  normalizeRecipe,
  resetSections,
  serializeRecipeForApi,
  type EditPreset,
  type EditRecipe,
  type EditSection,
  type EditSnapshot,
} from './edit/recipe';

const files = new Map<string, File>();
const assets = new Map<string, Asset>();
const demoCollections = new Map<string, Collection>();
const demoCollectionItems = new Map<string, Set<string>>();
const demoSnapshots = new Map<string, EditSnapshot>();
const demoPresets = new Map<string, EditPreset>();
interface BatchItem {
  id: string;
  beforeEdit: EditRecipe | null;
  beforeCrop: Crop | null;
  after: string;
}
function editFingerprint(asset: Asset) {
  return JSON.stringify([asset.edit ?? null, asset.crop ?? null]);
}

const demoBatches = new Map<
  string,
  {
    id: string;
    label: string;
    source: 'user' | 'auto' | 'ai';
    undone: boolean;
    created_at: string;
    items: BatchItem[];
  }
>();

let demoRuntimeAvailable = false;
let demoRuntimePath: string | null = null;

const demoAiPacks: AiPackView[] = [
  {
    id: 'sr-2x',
    display_name: '超分辨率 2× 模型（Real-ESRGAN x2）',
    category: 'super_res',
    version: '1.0.0',
    filename: 'realesrgan_x2.onnx',
    estimated_bytes: 17_200_000,
    description: '将照片长宽各放大 2 倍（像素量 4 倍），支持 512×512 羽化分块与 DirectML/CoreML 加速，适合人像、风光大幅输出与裁切补救。',
    fallback_engine: 'builtin:lanczos_detail',
    active_engine: 'builtin:lanczos_detail',
    implemented: true,
    status: 'not_installed',
  },
  {
    id: 'sr-4x',
    display_name: '超分辨率 4× 模型（Real-ESRGAN x4）',
    category: 'super_res',
    version: '1.0.0',
    filename: 'realesrgan_x4.onnx',
    estimated_bytes: 67_000_000,
    description: '将小尺寸或大幅裁切照片长宽各放大 4 倍（像素量 16 倍），适合低像素老照片、网络图或长焦重裁画面精细重构。',
    fallback_engine: 'builtin:lanczos_detail',
    active_engine: 'builtin:lanczos_detail',
    implemented: true,
    status: 'not_installed',
  },
  {
    id: 'geocalib-level',
    display_name: 'GeoCalib 重力场调平',
    category: 'level',
    version: '1.0.0',
    filename: 'geocalib_level_v1.onnx',
    estimated_bytes: 18_400_000,
    description: '基于重力场深度学习估计，补充无明显直线或自然风光场景的自动水平与透视调平。',
    fallback_engine: 'builtin:lsd',
    active_engine: 'builtin:lsd',
    implemented: false,
    status: 'not_installed',
  },
  {
    id: 'fivek-tone',
    display_name: 'FiveK 白盒色调模型',
    category: 'tone',
    version: '1.0.0',
    filename: 'fivek_tone_v1.onnx',
    estimated_bytes: 12_600_000,
    description: '学习专业摄影师调色偏好，直接输出可微调的白盒曝光/高光/阴影/对比度滑块参数。',
    fallback_engine: 'builtin:oklab',
    active_engine: 'builtin:oklab',
    implemented: false,
    status: 'not_installed',
  },
  {
    id: 'nafnet-denoise',
    display_name: 'NAFNet 深度高感降噪',
    category: 'denoise',
    version: '1.0.0',
    filename: 'nafnet_denoise_v1.onnx',
    estimated_bytes: 28_500_000,
    description: '针对 ISO 3200+ 暗光与 RAW 暗部提亮的神经网络降噪（支持 DirectML/CoreML 加速），中间底图仅存受管缓存，绝不污染照片目录。',
    fallback_engine: 'builtin:haar_mad',
    active_engine: 'builtin:haar_mad',
    implemented: true,
    status: 'not_installed',
  },
];

function demoAiPacksSnapshot(implementedOnly = true): AiPacksSnapshot {
  const visible = implementedOnly ? demoAiPacks.filter((p) => p.implemented) : demoAiPacks;
  const synced = visible.map((p) => ({
    ...p,
    active_engine:
      p.implemented && p.status === 'installed' && demoRuntimeAvailable
        ? `onnx:${p.id}`
        : p.fallback_engine,
  }));
  const installed = synced.filter((p) => p.status === 'installed');
  return {
    runtime: {
      runtime_available: demoRuntimeAvailable,
      runtime_managed: demoRuntimeAvailable,
      runtime_source: demoRuntimeAvailable ? 'managed' : 'none',
      has_system_runtime: false,
      runtime_path: demoRuntimePath,
      runtime_version: demoRuntimeAvailable ? '1.19.2' : null,
      provider: demoRuntimeAvailable ? 'DirectML' : 'builtin',
      packs_dir: 'C:\\Users\\demo\\AppData\\Local\\app.nebulume.desktop\\ai-packs',
      cache_dir: 'C:\\Users\\demo\\AppData\\Local\\app.nebulume.desktop\\cache\\ai-denoise',
      installed_count: installed.length,
      total_installed_bytes: installed.reduce((sum, p) => sum + (p.installed_bytes || 0), 0),
    },
    packs: synced,
  };
}
const previewCache = new Map<string, Promise<{ url: string; width: number; height: number }>>();
const mediaUrlCache = new Map<string, string>();
const videoPosterCache = new Map<string, HTMLCanvasElement>();
const browserLibrary: Library = {
  id: 'browser',
  name: '临时图片库',
  root: '浏览器内存 · 关闭页面后清除',
  created_at: new Date().toISOString(),
  pair_raw_jpeg: false,
};
let libraryVisible = true;

function renderVideoSlateCanvas(width = 1280, height = 720): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, width);
  canvas.height = Math.max(1, height);
  const ctx = canvas.getContext('2d');
  if (ctx) {
    ctx.fillStyle = '#1e1f22';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }
  return canvas;
}

async function probeBrowserVideo(
  file: File,
): Promise<{ canvas: HTMLCanvasElement; width?: number; height?: number; duration?: number }> {
  const url = URL.createObjectURL(file);
  try {
    return await new Promise((resolve) => {
      const video = document.createElement('video');
      video.preload = 'metadata';
      video.muted = true;
      video.playsInline = true;
      let settled = false;
      const finish = (
        result: { canvas: HTMLCanvasElement; width?: number; height?: number; duration?: number },
      ) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        video.removeAttribute('src');
        video.load();
        resolve(result);
      };
      const timer = setTimeout(() => finish({ canvas: renderVideoSlateCanvas() }), 900);
      video.onerror = () => finish({ canvas: renderVideoSlateCanvas() });
      video.onloadedmetadata = () => {
        const w = video.videoWidth || undefined;
        const h = video.videoHeight || undefined;
        const dur = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : undefined;
        if (!w || !h) {
          finish({ canvas: renderVideoSlateCanvas(), duration: dur });
          return;
        }
        video.onseeked = () => {
          const canvas = document.createElement('canvas');
          canvas.width = w;
          canvas.height = h;
          const ctx = canvas.getContext('2d');
          if (ctx) {
            try {
              ctx.drawImage(video, 0, 0, w, h);
              finish({ canvas, width: w, height: h, duration: dur });
              return;
            } catch {
              /* Fall back to aspect-matched slate below. */
            }
          }
          finish({ canvas: renderVideoSlateCanvas(w, h), width: w, height: h, duration: dur });
        };
        try {
          video.currentTime = dur && dur > 0.2 ? Math.min(0.5, dur * 0.1) : 0;
        } catch {
          finish({ canvas: renderVideoSlateCanvas(w, h), width: w, height: h, duration: dur });
        }
      };
      video.src = url;
    });
  } finally {
    URL.revokeObjectURL(url);
  }
}

async function canvasFor(id: string): Promise<HTMLCanvasElement> {
  const cachedPoster = videoPosterCache.get(id);
  if (cachedPoster) return cachedPoster;
  const file = files.get(id);
  if (!file) throw new Error('此图片已不在浏览器会话中，请重新选择文件。');
  if (assets.get(id)?.kind === 'video') {
    const poster = renderVideoSlateCanvas(assets.get(id)?.width || 1280, assets.get(id)?.height || 720);
    videoPosterCache.set(id, poster);
    return poster;
  }
  const url = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    const canvas = document.createElement('canvas');
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext('2d');
    if (!context) throw new Error('当前浏览器无法创建画布。');
    context.drawImage(image, 0, 0);
    return canvas;
  } catch {
    throw new Error('浏览器无法解码此文件。RAW、TIFF 等格式请使用桌面版并查看编解码能力。');
  } finally {
    URL.revokeObjectURL(url);
  }
}

function applyCrop(original: HTMLCanvasElement, crop?: Crop | null): HTMLCanvasElement {
  if (!crop) return original;
  const output = document.createElement('canvas');
  output.width = Math.max(1, Math.round(crop.width * original.width));
  output.height = Math.max(1, Math.round(crop.height * original.height));
  output
    .getContext('2d')!
    .drawImage(
      original,
      crop.x * original.width,
      crop.y * original.height,
      crop.width * original.width,
      crop.height * original.height,
      0,
      0,
      output.width,
      output.height,
    );
  return output;
}

export async function addBrowserFiles(
  selected: File[],
): Promise<{ added: number; added_ids: string[]; errors: string[] }> {
  const errors: string[] = [];
  let added = 0;
  const addedIds: string[] = [];
  libraryVisible = true;
  for (const file of selected) {
    const id = crypto.randomUUID();
    const extension = file.name.split('.').pop()?.toLowerCase() || '';
    const isVideo = isVideoExtension(extension) || file.type.startsWith('video/');
    files.set(id, file);
    try {
      if (isVideo) {
        const probed = await probeBrowserVideo(file);
        videoPosterCache.set(id, probed.canvas);
        const metadata: Record<string, string> = {
          Format: (extension || 'video').toUpperCase(),
          'Preview Source': 'video_poster',
        };
        if (probed.duration !== undefined) {
          metadata.Duration = formatDurationSeconds(probed.duration);
        }
        assets.set(id, {
          id,
          library_id: 'browser',
          path: file.name,
          filename: file.name,
          extension,
          kind: 'video',
          size: file.size,
          created_at: '',
          captured_at: localStamp(file.lastModified),
          capture_status: 'available',
          modified_at: new Date(file.lastModified).toISOString(),
          width: probed.width,
          height: probed.height,
          rating: 0,
          flag: 'none',
          metadata,
          availability: 'available',
        });
        added++;
        addedIds.push(id);
        continue;
      }
      const canvas = await canvasFor(id);
      assets.set(id, {
        id,
        library_id: 'browser',
        path: file.name,
        filename: file.name,
        extension,
        kind: 'raster',
        size: file.size,
        created_at: '',
        // Browser files carry no readable EXIF here; the file time stands in so the demo groups by day.
        captured_at: localStamp(file.lastModified),
        capture_status: 'available',
        modified_at: new Date(file.lastModified).toISOString(),
        width: canvas.width,
        height: canvas.height,
        rating: 0,
        flag: 'none',
        metadata: {},
        availability: 'available',
      });
      added++;
      addedIds.push(id);
    } catch (error) {
      files.delete(id);
      errors.push(`${file.name}：${(error as Error).message}`);
    }
  }
  return { added, added_ids: addedIds, errors };
}

export async function demoCommand<T>(command: string, params: Record<string, unknown>): Promise<T> {
  const asset = assets.get(String(params.id));
  let result: unknown;
  switch (command) {
    case 'system.info':
      result = {
        version: __APP_VERSION__,
        mode: 'browser',
        limits: ['浏览器演示：临时文件会话，EXIF / RAW / 远程存储 / SD 卡导入需桌面端。'],
      };
      break;
    case 'library.list':
      result = libraryVisible
        ? [
            {
              ...browserLibrary,
              asset_count: [...assets.values()].length,
              latest_capture: null,
              cover_asset_ids: [...assets.values()].slice(0, 4).map((asset) => asset.id),
            },
          ]
        : [];
      break;
    case 'library.update':
      if (params.id !== browserLibrary.id || !libraryVisible) throw new Error('图片库不存在。');
      if (params.storage_id !== undefined || params.source_prefix !== undefined)
        throw new Error('更改实际存储位置需要桌面版。');
      if (params.name !== undefined) {
        if (!String(params.name).trim()) throw new Error('请输入图片库名称。');
        browserLibrary.name = String(params.name).trim();
      }
      if (params.pair_raw_jpeg !== undefined) browserLibrary.pair_raw_jpeg = !!params.pair_raw_jpeg;
      result = { ...browserLibrary };
      break;
    case 'library.remove':
      if (params.id !== browserLibrary.id || !libraryVisible) throw new Error('图片库不存在。');
      assets.clear();
      files.clear();
      demoCollections.clear();
      demoCollectionItems.clear();
      clearDemoPreviews();
      libraryVisible = false;
      result = { id: browserLibrary.id };
      break;
    case 'storage.list':
      result = [];
      break;
    case 'asset.stats': {
      const resolved = resolveDemoListOptions(params as AssetListOptions);
      const listed = browserAssetList(
        [...assets.values()],
        { ...resolved.options, limit: 100000, offset: 0 },
        browserLibrary.pair_raw_jpeg,
        resolved.allowedIds,
      ).items;
      result = browserStats(listed);
      break;
    }
    case 'library.folders':
      // Browser files have no folders.
      result = { library_id: String(params.library_id), total: assets.size, folders: [] };
      break;
    case 'asset.facets':
      result = browserAssetFacets([...assets.values()], String(params.library_id));
      break;
    case 'asset.list': {
      const resolved = resolveDemoListOptions(params as AssetListOptions);
      result = browserAssetList(
        [...assets.values()],
        resolved.options,
        browserLibrary.pair_raw_jpeg,
        resolved.allowedIds,
      );
      break;
    }
    case 'asset.ids': {
      const resolved = resolveDemoListOptions(params as AssetListOptions);
      const listed = browserAssetList(
        [...assets.values()],
        { ...resolved.options, limit: 100000, offset: 0 },
        browserLibrary.pair_raw_jpeg,
        resolved.allowedIds,
      );
      result = {
        ids: listed.items.map((item) => item.id),
        ...(params.include_companions === true ? { companions: {} } : {}),
        total: listed.total,
        file_total: listed.file_total ?? listed.total,
      };
      break;
    }
    case 'asset.get':
      if (!asset) throw new Error('图片不存在。');
      result = { ...asset };
      break;
    case 'asset.focus':
      if (!asset) throw new Error('图片不存在。');
      result = {
        status: 'unsupported',
        reason: '浏览器模式无法读取相机厂商的对焦记录，请使用桌面版。',
        source: null,
        coordinate_space: 'oriented_full_image',
        orientation: 1,
        regions: [],
      };
      break;
    case 'asset.rate':
      if (!asset) throw new Error('图片不存在。');
      if (
        !Number.isInteger(params.rating) ||
        Number(params.rating) < 0 ||
        Number(params.rating) > 5
      )
        throw new Error('评级必须是 0 至 5 的整数。');
      asset.rating = Number(params.rating);
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    case 'asset.flag':
      if (!asset) throw new Error('图片不存在。');
      if (!['none', 'pick', 'reject'].includes(String(params.flag)))
        throw new Error('旗标必须是 none、pick 或 reject。');
      asset.flag = params.flag as Flag;
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    case 'asset.label':
      if (!asset) throw new Error('图片不存在。');
      if (!['none', 'red', 'yellow', 'green', 'blue'].includes(String(params.color_label)))
        throw new Error('色标无效。');
      asset.color_label = params.color_label as ColorLabel;
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    case 'asset.cull_marks':
      result = browserCullMarks(assets, params);
      break;
    case 'asset.mark_batch': {
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const targets = ids.map((id) => assets.get(id));
      if (!ids.length || targets.some((target) => !target)) throw new Error('图片不存在。');
      result = applyBrowserMarks(targets as Asset[], params);
      for (const target of targets) autoSyncDemoSidecar(target!);
      break;
    }
    case 'collection.list': {
      const libId = String(params.library_id || browserLibrary.id);
      result = [...demoCollections.values()]
        .filter((c) => c.library_id === libId)
        .map((c) => hydrateDemoCollection(c));
      break;
    }
    case 'collection.get': {
      const coll = demoCollections.get(String(params.id));
      if (!coll) throw new Error('精选集不存在。');
      result = hydrateDemoCollection(coll);
      break;
    }
    case 'collection.create': {
      const name = String(params.name || '').trim();
      if (!name) throw new Error('请输入精选集名称。');
      const kind = params.kind === 'smart' ? 'smart' : 'manual';
      const id = crypto.randomUUID();
      const created: Collection = {
        id,
        library_id: String(params.library_id || browserLibrary.id),
        name,
        kind,
        rules: kind === 'smart' ? ((params.rules as SmartCollectionRules) ?? {}) : null,
        item_count: 0,
        created_at: new Date().toISOString(),
      };
      demoCollections.set(id, created);
      if (kind === 'manual') {
        const initial = new Set<string>(
          Array.isArray(params.asset_ids) ? (params.asset_ids as string[]) : [],
        );
        demoCollectionItems.set(id, initial);
      }
      result = hydrateDemoCollection(created);
      break;
    }
    case 'collection.update': {
      const coll = demoCollections.get(String(params.id));
      if (!coll) throw new Error('精选集不存在。');
      if (params.name !== undefined) {
        const nextName = String(params.name).trim();
        if (!nextName) throw new Error('请输入精选集名称。');
        coll.name = nextName;
      }
      if (coll.kind === 'smart' && params.rules !== undefined) {
        coll.rules = (params.rules as SmartCollectionRules) ?? {};
      }
      result = hydrateDemoCollection(coll);
      break;
    }
    case 'collection.delete': {
      const id = String(params.id);
      demoCollections.delete(id);
      demoCollectionItems.delete(id);
      result = { id };
      break;
    }
    case 'collection.add_assets': {
      const coll = demoCollections.get(String(params.id));
      if (!coll || coll.kind !== 'manual') throw new Error('智能精选集按规则自动聚合，不支持手动添加。');
      const set = demoCollectionItems.get(coll.id) ?? new Set<string>();
      const ids = Array.isArray(params.asset_ids) ? (params.asset_ids as string[]) : [];
      let added = 0;
      for (const id of ids) {
        if (assets.has(id) && !set.has(id)) {
          set.add(id);
          added++;
        }
      }
      demoCollectionItems.set(coll.id, set);
      result = { added, collection: hydrateDemoCollection(coll) };
      break;
    }
    case 'collection.remove_assets': {
      const coll = demoCollections.get(String(params.id));
      if (!coll || coll.kind !== 'manual') throw new Error('智能精选集不支持手动移除。');
      const set = demoCollectionItems.get(coll.id) ?? new Set<string>();
      const ids = Array.isArray(params.asset_ids) ? (params.asset_ids as string[]) : [];
      let removed = 0;
      for (const id of ids) if (set.delete(id)) removed++;
      result = { removed, collection: hydrateDemoCollection(coll) };
      break;
    }
    case 'library.keywords': {
      const libId = String(params.library_id || browserLibrary.id);
      const counts = new Map<string, number>();
      for (const item of assets.values()) {
        if (item.library_id !== libId) continue;
        const expanded = new Set<string>();
        for (const kw of item.keywords || []) {
          const segments = kw
            .split('>')
            .map((s) => s.trim())
            .filter(Boolean);
          for (let i = 1; i <= segments.length; i++) {
            expanded.add(segments.slice(0, i).join(' > '));
          }
        }
        for (const path of expanded) counts.set(path, (counts.get(path) || 0) + 1);
      }
      result = [...counts.entries()]
        .map(([path, count]) => ({ path, count }))
        .sort((a, b) => b.count - a.count || a.path.localeCompare(b.path));
      break;
    }
    case 'asset.keywords.set': {
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const add = Array.isArray(params.add)
        ? (params.add as string[]).map(normalizeDemoKeyword).filter(Boolean)
        : [];
      const remove = new Set(
        Array.isArray(params.remove)
          ? (params.remove as string[]).map(normalizeDemoKeyword).filter(Boolean)
          : [],
      );
      let latest: string[] = [];
      for (const id of ids) {
        const target = assets.get(id);
        if (!target) continue;
        const set = new Set((target.keywords || []).filter((k) => !remove.has(k)));
        for (const kw of add) set.add(kw);
        target.keywords = [...set].sort();
        latest = target.keywords;
        autoSyncDemoSidecar(target);
      }
      result = { updated: ids.length, keywords: latest };
      break;
    }
    case 'library.relocate': {
      if (params.id !== browserLibrary.id) throw new Error('图片库不存在。');
      if (typeof params.root === 'string' && params.root.trim()) {
        browserLibrary.root = params.root.trim();
      }
      result = { ...browserLibrary };
      break;
    }
    case 'asset.trash': {
      // Browser files cannot be deleted; the demo only takes them out of its catalog.
      if ('expected_flag' in params && params.expected_flag !== 'reject')
        throw new Error('E_INVALID: 淘汰标记条件无效。');
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const reviewed = params.expected_members as Record<string, unknown> | undefined;
      if ('expected_members' in params && (!reviewed || ids.some((id) => {
        const group = reviewed[id];
        // The browser catalog has no filesystem pairs.
        return !Array.isArray(group) || group.length !== 1 || group[0] !== id;
      }))) throw new Error('E_CONFLICT: 照片清单已变化，请重新核对。');
      const permanent = params.permanent === true;
      const trashed: string[] = [];
      const failed = [];
      const tokens: Record<string, string> = {};
      for (const id of ids) {
        const target = assets.get(id);
        if (!target) continue;
        if (params.expected_flag === 'reject' && target.flag !== 'reject') {
          failed.push({ id, message: 'E_CONFLICT: 淘汰标记已更改，已保留该文件。' });
          continue;
        }
        if (!permanent) {
          const token = String(++trashSequence);
          tokens[id] = token;
          browserTrash.set(id, { asset: target, token });
        }
        assets.delete(id);
        trashed.push(id);
      }
      result = { trashed, tokens, failed, ...(permanent ? { permanent: true } : {}) };
      break;
    }
    case 'asset.restore': {
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const restored: string[] = [];
      const expected = params.expected as Record<string, string> | undefined;
      const failed = [];
      for (const id of ids) {
        const target = browserTrash.get(id);
        if (!target || (expected && expected[id] !== target.token)) {
          failed.push({ id, message: 'E_CONFLICT: 移除记录已改变。' });
          continue;
        }
        assets.set(id, target.asset);
        browserTrash.delete(id);
        restored.push(id);
      }
      result = { restored, failed };
      break;
    }
    case 'asset.crop': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video') throw new Error('E_UNSUPPORTED: 视频文件不支持画面裁剪。');
      const crop = {
        x: Number(params.x),
        y: Number(params.y),
        width: Number(params.width),
        height: Number(params.height),
      };
      if (!validCrop(crop)) throw new Error('裁剪区域超出图像。');
      const nextEdit = normalizeRecipe(asset.edit, crop);
      nextEdit.geometry.crop = crop;
      asset.edit = serializeRecipeForApi(nextEdit);
      asset.crop = asset.edit?.geometry.crop ?? null;
      asset.has_edits = Boolean(asset.edit || asset.crop);
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    }
    case 'asset.reset_crop': {
      if (!asset) throw new Error('图片不存在。');
      const nextEdit = normalizeRecipe(asset.edit, null);
      nextEdit.geometry.crop = null;
      asset.edit = serializeRecipeForApi(nextEdit);
      asset.crop = null;
      asset.has_edits = Boolean(asset.edit);
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    }
    case 'edit.get': {
      if (!asset) throw new Error('图片不存在。');
      const eff = serializeRecipeForApi(normalizeRecipe(asset.edit, asset.crop));
      result = {
        id: asset.id,
        edit: eff,
        has_edits: Boolean(eff),
        external_xmp_advanced: Boolean(asset.external_xmp_advanced),
      };
      break;
    }
    case 'edit.set': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video') throw new Error('E_UNSUPPORTED: 视频暂不支持调色与裁剪编辑');
      let next: EditRecipe | null = null;
      if ('recipe' in params) {
        next = params.recipe
          ? serializeRecipeForApi(normalizeRecipe(params.recipe as Partial<EditRecipe>))
          : null;
      } else if (params.patch && typeof params.patch === 'object') {
        const cur = normalizeRecipe(asset.edit, asset.crop);
        const p = params.patch as Record<string, Record<string, unknown>>;
        const merged = {
          ...cur,
          geometry: { ...cur.geometry, ...(p.geometry || {}) },
          optics: { ...cur.optics, ...(p.optics || {}) },
          wb: { ...cur.wb, ...(p.wb || {}) },
          tone: { ...cur.tone, ...(p.tone || {}) },
          color: { ...cur.color, ...(p.color || {}) },
          detail: { ...cur.detail, ...(p.detail || {}) },
        } as EditRecipe;
        next = serializeRecipeForApi(normalizeRecipe(merged));
      }
      asset.edit = next;
      asset.crop = next?.geometry.crop ?? null;
      asset.has_edits = Boolean(next || asset.crop);
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    }
    case 'edit.reset': {
      if (!asset) throw new Error('图片不存在。');
      const secs = Array.isArray(params.sections) ? (params.sections as EditSection[]) : [];
      if (!secs.length || (secs as string[]).includes('all')) {
        asset.edit = null;
        asset.crop = null;
        asset.has_edits = false;
      } else {
        const cur = normalizeRecipe(asset.edit, asset.crop);
        const next = serializeRecipeForApi(resetSections(cur, secs));
        asset.edit = next;
        asset.crop = next?.geometry.crop ?? null;
        asset.has_edits = Boolean(next);
      }
      autoSyncDemoSidecar(asset);
      result = { ...asset };
      break;
    }
    case 'edit.analyze': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video') throw new Error('E_UNSUPPORTED: 视频暂不支持图像诊断分析');
      const canvas = await canvasFor(asset.id);
      const data = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data;
      let sumL = 0;
      const total = Math.max(1, canvas.width * canvas.height);
      for (let i = 0; i < data.length; i += 4) {
        sumL += (0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2]) / 255;
      }
      const meanLuma = sumL / total;
      result = {
        id: asset.id,
        analysis: { mean_luma: meanLuma },
        optical: {
          analyzed_width: canvas.width,
          analyzed_height: canvas.height,
          mean_luma: Math.round(meanLuma * 1000) / 1000,
          is_night_scene: meanLuma < 0.24,
          skin_ratio: 0,
          sigma_luma: 0.006,
          sigma_chroma: 0.003,
          effective_iso: 200,
          auto_level: { angle_deg: 0, confidence: 0.2, applied: false, reason: '未检测到清晰水平或垂直参考线' },
          auto_wb: { temp: 5650, tint: 2, confidence: 0.72, ambient_protected: false },
          lens_profile: null,
        },
      };
      break;
    }
    case 'edit.auto': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video') throw new Error('E_UNSUPPORTED: 视频暂不支持一键智能编辑');
      const actions = Array.isArray(params.actions) ? (params.actions as string[]) : ['all'];
      const style = String(params.style || 'natural');
      const strength = Math.max(0, Math.min(100, Number(params.strength ?? 80))) / 100;
      const targetParam = typeof params.target_param === 'string' ? params.target_param : null;
      const shouldApply = params.apply !== false;
      const canvas = await canvasFor(asset.id);
      const data = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data;
      let sumL = 0;
      let sumR = 0;
      let sumG = 0;
      let sumB = 0;
      const total = Math.max(1, canvas.width * canvas.height);
      for (let i = 0; i < data.length; i += 4) {
        sumR += data[i] / 255;
        sumG += data[i + 1] / 255;
        sumB += data[i + 2] / 255;
        sumL += (0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2]) / 255;
      }
      const meanL = sumL / total;
      const avgR = sumR / total;
      const avgG = sumG / total;
      const avgB = sumB / total;
      const solvedExp = Math.round(Math.max(-1.2, Math.min(1.4, (0.52 - meanL) * 2.2)) * strength * 100) / 100;
      const solvedContrast = Math.round((style === 'vivid' ? 22 : style === 'portrait' ? 6 : 12) * strength);
      const solvedVib = Math.round((style === 'vivid' ? 24 : style === 'portrait' ? 8 : 14) * strength);
      const solvedTemp = Math.round((5500 + (avgB - avgR) * 1400 * strength) / 10) * 10;
      const solvedTint = Math.round(((avgG - (avgR + avgB) * 0.5) * 80) * strength);

      const next = normalizeRecipe(asset.edit, asset.crop);
      const appliedActions: string[] = [];
      const skipped: Record<string, string> = {};
      if (targetParam) {
        if (targetParam === 'exposure') next.tone.exposure = solvedExp;
        else if (targetParam === 'contrast') next.tone.contrast = solvedContrast;
        else if (targetParam === 'highlights') next.tone.highlights = Math.round(-16 * strength);
        else if (targetParam === 'shadows') next.tone.shadows = Math.round(18 * strength);
        else if (targetParam === 'whites') next.tone.whites = Math.round(10 * strength);
        else if (targetParam === 'blacks') next.tone.blacks = Math.round(-8 * strength);
        else if (targetParam === 'vibrance') next.color.vibrance = solvedVib;
        else if (targetParam === 'saturation') next.color.saturation = Math.round(4 * strength);
        appliedActions.push(`param:${targetParam}`);
      } else {
        const hasAll = !actions.length || actions.includes('all');
        const want = (k: string) => hasAll || actions.includes(k);
        if (want('wb')) {
          next.wb.mode = 'custom';
          next.wb.temp = Math.max(2000, Math.min(15000, solvedTemp));
          next.wb.tint = Math.max(-150, Math.min(150, solvedTint));
          appliedActions.push('wb');
        }
        if (want('tone')) {
          next.tone.exposure = solvedExp;
          next.tone.contrast = solvedContrast;
          next.tone.highlights = Math.round(-14 * strength);
          next.tone.shadows = Math.round(16 * strength);
          appliedActions.push('tone');
        }
        if (want('color')) {
          next.color.vibrance = solvedVib;
          appliedActions.push('color');
        }
        if (want('level')) {
          skipped.level = '未检测到清晰水平或垂直参考线';
        }
        if (want('denoise')) {
          skipped.denoise = '画面洁净低噪，已保持零降噪以保留细节';
        }
        if (want('optics')) {
          skipped.optics = '未在内置镜头库中匹配到 EXIF 镜头信息';
        }
      }
      if (shouldApply) {
        asset.edit = serializeRecipeForApi(next);
        asset.crop = asset.edit?.geometry.crop ?? null;
        asset.has_edits = Boolean(asset.edit || asset.crop);
        autoSyncDemoSidecar(asset);
      }
      result = {
        id: asset.id,
        applied: shouldApply,
        asset: { ...asset },
        recipe: next,
        applied_actions: appliedActions,
        skipped,
        optical: {
          analyzed_width: canvas.width,
          analyzed_height: canvas.height,
          mean_luma: Math.round(meanL * 1000) / 1000,
          is_night_scene: meanL < 0.24,
          skin_ratio: 0,
          sigma_luma: 0.006,
          sigma_chroma: 0.003,
          effective_iso: 200,
          auto_level: { angle_deg: 0, confidence: 0.2, applied: false, reason: skipped.level ?? null },
          auto_wb: { temp: solvedTemp, tint: solvedTint, confidence: 0.72, ambient_protected: false },
          lens_profile: null,
        },
      };
      break;
    }
    case 'edit.batch_auto': {
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const batchId = crypto.randomUUID();
      const items: BatchItem[] = [];
      const skipped: string[] = [];
      if (ids.some((id) => !assets.has(id))) throw new Error('E_NOT_FOUND: 图片不存在。');
      for (const targetId of new Set(ids)) {
        const target = assets.get(targetId);
        if (!target) throw new Error(`图片 ${targetId} 不存在。`);
        if (target.kind === 'video') {
          skipped.push(targetId);
          continue;
        }
        const beforeEdit = target.edit ? normalizeRecipe(target.edit) : null;
        const beforeCrop = target.crop ? { ...target.crop } : null;
        const next = normalizeRecipe(target.edit, target.crop);
        next.tone.exposure = 0.25;
        next.tone.contrast = 12;
        next.color.vibrance = 14;
        target.edit = serializeRecipeForApi(next);
        target.crop = target.edit?.geometry.crop ?? null;
        target.has_edits = Boolean(target.edit || target.crop);
        items.push({id: targetId, beforeEdit, beforeCrop, after: editFingerprint(target)});
        autoSyncDemoSidecar(target);
      }
      if (items.length) {
        demoBatches.set(batchId, {
          id: batchId,
          label: String(params.label || '批量一键优化'),
          source: (params.source as 'user' | 'auto' | 'ai') || 'auto',
          undone: false,
          created_at: new Date().toISOString(),
          items,
        });
      }
      result = { batch_id: items.length ? batchId : null, updated: items.length, skipped };
      break;
    }
    case 'edit.batch_apply': {
      const ids = Array.isArray(params.ids) ? (params.ids as string[]) : [];
      const secs = Array.isArray(params.sections) ? (params.sections as EditSection[]) : [];
      const srcRecipe = params.recipe
        ? normalizeRecipe(params.recipe as Partial<EditRecipe>)
        : null;
      const batchId = crypto.randomUUID();
      const items: BatchItem[] = [];
      const skipped: string[] = [];
      if (ids.some((id) => !assets.has(id))) throw new Error('E_NOT_FOUND: 图片不存在。');
      for (const id of new Set(ids)) {
        const target = assets.get(id)!;
        if (target.kind === 'video') {
          skipped.push(id);
          continue;
        }
        const beforeEdit = target.edit ? normalizeRecipe(target.edit) : null;
        const beforeCrop = target.crop ? { ...target.crop } : null;
        let next: EditRecipe | null = null;
        if (params.recipe === null) {
          next = secs.length
            ? serializeRecipeForApi(resetSections(normalizeRecipe(target.edit, target.crop), secs))
            : null;
        } else if (srcRecipe) {
          next = secs.length
            ? serializeRecipeForApi(applySections(normalizeRecipe(target.edit, target.crop), srcRecipe, secs))
            : serializeRecipeForApi(srcRecipe);
        } else if (params.patch && typeof params.patch === 'object') {
          const cur = normalizeRecipe(target.edit, target.crop);
          const p = params.patch as Record<string, Record<string, unknown>>;
          const merged = {
            ...cur,
            geometry: { ...cur.geometry, ...(p.geometry || {}) },
            optics: { ...cur.optics, ...(p.optics || {}) },
            wb: { ...cur.wb, ...(p.wb || {}) },
            tone: { ...cur.tone, ...(p.tone || {}) },
            curve: { ...cur.curve, ...(p.curve || {}) },
            color: { ...cur.color, ...(p.color || {}) },
            detail: { ...cur.detail, ...(p.detail || {}) },
          } as EditRecipe;
          next = serializeRecipeForApi(normalizeRecipe(merged));
        }
        target.edit = next;
        target.crop = next?.geometry.crop ?? null;
        target.has_edits = Boolean(next || target.crop);
        items.push({id, beforeEdit, beforeCrop, after: editFingerprint(target)});
        autoSyncDemoSidecar(target);
      }
      if (items.length) {
        demoBatches.set(batchId, {
          id: batchId,
          label: String(params.label || '批量编辑'),
          source: (params.source as 'user' | 'auto' | 'ai') || 'user',
          undone: false,
          created_at: new Date().toISOString(),
          items,
        });
      }
      result = { batch_id: items.length ? batchId : null, updated: items.length, skipped };
      break;
    }
    case 'ai.packs.list':
    case 'ai.packs.verify': {
      const implOnly = params.implemented_only !== false;
      result = demoAiPacksSnapshot(implOnly);
      break;
    }
    case 'ai.packs.install': {
      const packId = String(params.id || '');
      const pack = demoAiPacks.find((p) => p.id === packId);
      if (!pack) throw new Error(`未知扩展包：${packId}`);
      pack.status = 'installed';
      pack.installed_bytes = pack.estimated_bytes;
      pack.sha256 = 'a'.repeat(64);
      pack.installed_at = new Date().toISOString();
      pack.source_label = `local:${String(params.path || pack.filename)}`;
      pack.issue = null;
      result = { pack: { ...pack }, snapshot: demoAiPacksSnapshot(params.implemented_only !== false) };
      break;
    }
    case 'ai.packs.remove': {
      const packId = String(params.id || '');
      const pack = demoAiPacks.find((p) => p.id === packId);
      if (!pack) throw new Error(`未知扩展包：${packId}`);
      pack.status = 'not_installed';
      pack.installed_bytes = null;
      pack.sha256 = null;
      pack.installed_at = null;
      pack.source_label = null;
      pack.issue = null;
      result = { pack: { ...pack }, snapshot: demoAiPacksSnapshot(params.implemented_only !== false) };
      break;
    }
    case 'ai.runtime.install': {
      demoRuntimeAvailable = true;
      demoRuntimePath = `browser-demo/ai-packs/runtime/${String(params.path || 'onnxruntime.dll').split(/[\\/]/).pop()}`;
      const snap = demoAiPacksSnapshot(true);
      result = { runtime: snap.runtime, snapshot: snap };
      break;
    }
    case 'ai.runtime.remove': {
      demoRuntimeAvailable = false;
      demoRuntimePath = null;
      const snap = demoAiPacksSnapshot(true);
      result = { runtime: snap.runtime, snapshot: snap };
      break;
    }
    case 'asset.super_res.prepare': {
      if (!asset) throw new Error('E_NOT_FOUND: 找不到指定照片');
      if (asset.kind === 'video') throw new Error('E_INVALID: 视频文件暂不支持超分辨率放大');
      const scale = Number(params.scale) === 4 ? 4 : 2;
      const checkOnly = Boolean(params.check_only);
      const srcW = asset.width || 4000;
      const srcH = asset.height || 2667;
      const dstW = srcW * scale;
      const dstH = srcH * scale;
      if (dstW > 16384 || dstH > 16384 || dstW * dstH > 150_000_000) {
        throw new Error('E_LIMIT: 输出分辨率超出安全上限（16384 px / 150 MP）');
      }
      const key = `${asset.id}:${scale}`;
      const cached = demoSrPrepared.has(key);
      if (checkOnly && !cached) {
        throw new Error('E_CACHE_MISS: 超分辨率底图尚未生成');
      }
      demoSrPrepared.add(key);
      const packId = scale === 4 ? 'sr-4x' : 'sr-2x';
      const installed =
        demoAiPacks.some((p) => p.id === packId && p.status === 'installed') &&
        demoRuntimeAvailable;
      result = {
        cached,
        source_width: srcW,
        source_height: srcH,
        width: dstW,
        height: dstH,
        scale,
        engine: installed ? `onnx:${packId}` : 'builtin:lanczos_detail',
        execution_provider: installed ? 'DirectML' : 'builtin',
        fallback_reason: installed ? null : '未安装 ONNX Runtime 与模型包',
      };
      break;
    }
    case 'asset.super_res': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video') throw new Error('E_INVALID: 视频文件暂不支持超分辨率放大');
      const scale = Number(params.scale) === 4 ? 4 : 2;
      const fmt = String(params.format || 'jpg');
      const ext = fmt === 'png' ? 'png' : fmt === 'tiff' ? 'tiff' : 'jpg';
      const srcCanvas = applyCrop(await canvasFor(asset.id), asset.crop);
      const dstW = srcCanvas.width * scale;
      const dstH = srcCanvas.height * scale;
      if (dstW > 16384 || dstH > 16384 || dstW * dstH > 150_000_000) {
        throw new Error(`E_LIMIT: ${scale}× 输出尺寸超过安全上限（16384 px / 150 MP）`);
      }
      const outCanvas = document.createElement('canvas');
      outCanvas.width = Math.min(dstW, 4096);
      outCanvas.height = Math.min(dstH, 4096);
      const ctx = outCanvas.getContext('2d')!;
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(srcCanvas, 0, 0, outCanvas.width, outCanvas.height);
      const blob = await new Promise<Blob>((resolve, reject) =>
        outCanvas.toBlob(
          (b) => (b ? resolve(b) : reject(new Error('浏览器演示无法编码超分图'))),
          ext === 'png' ? 'image/png' : 'image/jpeg',
          0.95,
        ),
      );
      const stem = asset.filename.replace(/\.[^.]+$/, '');
      const newName = `${stem}_SR${scale}x.${ext}`;
      const newId = crypto.randomUUID();
      const newFile = new File([blob], newName, { type: blob.type || 'image/jpeg' });
      files.set(newId, newFile);
      const newAsset: Asset = {
        ...asset,
        id: newId,
        filename: newName,
        path: `${asset.path.replace(/[^\\/]+$/, '')}${newName}`,
        extension: ext,
        kind: 'raster',
        size: newFile.size,
        width: dstW,
        height: dstH,
        edit: null,
        crop: null,
        has_edits: false,
        flag: 'none',
        variants: undefined,
        modified_at: new Date().toISOString(),
      };
      assets.set(newId, newAsset);
      const packId = scale === 4 ? 'sr-4x' : 'sr-2x';
      const pack = demoAiPacks.find((p) => p.id === packId);
      const useOnnx = Boolean(demoRuntimeAvailable && pack?.status === 'installed');
      result = {
        result: {
          path: newAsset.path,
          source_width: srcCanvas.width,
          source_height: srcCanvas.height,
          width: dstW,
          height: dstH,
          scale,
          format: ext,
          engine: useOnnx ? `onnx:${packId}` : 'builtin:lanczos_detail',
          execution_provider: useOnnx ? 'DirectML' : 'builtin',
          fallback_reason: useOnnx ? null : '未安装 ONNX Runtime 与超分模型包',
          tiles: Math.max(1, Math.ceil(srcCanvas.width / 512) * Math.ceil(srcCanvas.height / 512)),
        },
        asset: newAsset,
      };
      break;
    }
    case 'edit.batch_undo': {
      const batchId = String(params.batch_id || '');
      const entry = demoBatches.get(batchId);
      if (!entry) throw new Error('E_NOT_FOUND: Edit batch does not exist');
      if (entry.undone) throw new Error('E_CONFLICT: Edit batch has already been undone');
      for (const item of entry.items) {
        const target = assets.get(item.id);
        if (!target) throw new Error('E_NOT_FOUND: 批次中的照片已移除。');
        if (editFingerprint(target) !== item.after)
          throw new Error('E_CONFLICT: 批次中的照片有更新的编辑，已保留这些修改。');
      }
      let restored = 0;
      for (const item of entry.items) {
        const target = assets.get(item.id)!;
        target.edit = item.beforeEdit;
        target.crop = item.beforeCrop;
        target.has_edits = Boolean(item.beforeEdit || item.beforeCrop);
        autoSyncDemoSidecar(target);
        restored++;
      }
      entry.undone = true;
      result = { batch_id: batchId, restored };
      break;
    }
    case 'edit.batch_list': {
      result = [...demoBatches.values()]
        .reverse()
        .map((b) => ({
          id: b.id,
          label: b.label,
          source: b.source,
          count: b.items.length,
          undone: b.undone,
          created_at: b.created_at,
        }));
      break;
    }
    case 'edit.snapshot.list': {
      const aid = String(params.asset_id || '');
      result = [...demoSnapshots.values()]
        .filter((s) => s.asset_id === aid)
        .reverse();
      break;
    }
    case 'edit.snapshot.create': {
      const target = assets.get(String(params.asset_id || ''));
      if (!target) throw new Error('图片不存在。');
      const snap: EditSnapshot = {
        id: crypto.randomUUID(),
        asset_id: target.id,
        name: String(params.name || '快照'),
        source: (params.source as 'user' | 'auto' | 'ai') || 'user',
        edit: serializeRecipeForApi(normalizeRecipe(target.edit, target.crop)),
        created_at: new Date().toISOString(),
      };
      demoSnapshots.set(snap.id, snap);
      result = snap;
      break;
    }
    case 'edit.snapshot.restore': {
      const snap = demoSnapshots.get(String(params.id || ''));
      if (!snap) throw new Error('快照不存在。');
      const target = assets.get(snap.asset_id);
      if (!target) throw new Error('图片不存在。');
      target.edit = snap.edit ? normalizeRecipe(snap.edit) : null;
      target.crop = target.edit?.geometry.crop ?? null;
      target.has_edits = Boolean(target.edit || target.crop);
      result = { ...target };
      break;
    }
    case 'edit.snapshot.delete': {
      const sid = String(params.id || '');
      demoSnapshots.delete(sid);
      result = { id: sid, deleted: true };
      break;
    }
    case 'edit.preset.list': {
      result = [...demoPresets.values()];
      break;
    }
    case 'edit.preset.save': {
      const pid = (params.id as string) || crypto.randomUUID();
      const now = new Date().toISOString();
      const sections = (
        Array.isArray(params.sections) && params.sections.length
          ? params.sections
          : ['wb', 'tone', 'color', 'detail']
      ) as EditSection[];
      const recipe = extractSections(
        normalizeRecipe(params.recipe as Partial<EditRecipe>),
        sections,
      );
      const preset: EditPreset = {
        id: pid,
        name: String(params.name || '预设'),
        category: String(params.category || '自定义'),
        recipe: isIdentityRecipe(recipe) ? defaultRecipe() : recipe,
        sections,
        created_at: demoPresets.get(pid)?.created_at || now,
        updated_at: now,
      };
      demoPresets.set(pid, preset);
      result = preset;
      break;
    }
    case 'edit.preset.delete': {
      const pid = String(params.id || '');
      demoPresets.delete(pid);
      result = { id: pid, deleted: true };
      break;
    }
    case 'asset.preview': {
      const tier = demoTier(params);
      if (!asset || !files.has(asset.id))
        throw new Error('此图片已不在浏览器会话中，请重新选择文件。');
      const rendered = demoPreviewSize(asset, tier, !!params.uncropped);
      const crop = params.uncropped ? null : asset?.crop;
      result = {
        width: rendered.width,
        height: rendered.height,
        tier,
        source: params.prefer_raw
          ? 'raw_demosaic'
          : crop
            ? '浏览器真实文件 · 已应用裁剪'
            : '浏览器真实文件解码',
        coordinate_mapping: {
          orientation: 1,
          full_width: asset.width || rendered.width,
          full_height: asset.height || rendered.height,
          crop: crop || { x: 0, y: 0, width: 1, height: 1 },
        },
      } satisfies Preview;
      break;
    }
    case 'asset.histogram': {
      if (asset?.kind === 'video')
        throw new Error('E_UNSUPPORTED: 视频文件无静态像素直方图。');
      const canvas = applyCrop(await canvasFor(String(params.id)), asset?.crop);
      result = {
        ...histogramFromPixels(
          canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data,
        ),
        source: asset?.crop ? '浏览器真实裁剪 · 显示 RGB' : '浏览器解码原图 · 显示 RGB',
      };
      break;
    }
    case 'asset.export': {
      if (!asset) throw new Error('图片不存在。');
      if (asset.kind === 'video')
        throw new Error('E_UNSUPPORTED: 视频文件不支持 JPEG 预设导出，请使用“导出原片”。');
      const cropped = applyCrop(await canvasFor(asset.id), asset.crop);
      let output = cropped;
      const maxEdge = typeof params.max_edge === 'number' ? params.max_edge : 0;
      if (maxEdge > 0 && Math.max(cropped.width, cropped.height) > maxEdge) {
        const scale = maxEdge / Math.max(cropped.width, cropped.height);
        output = document.createElement('canvas');
        output.width = Math.max(1, Math.round(cropped.width * scale));
        output.height = Math.max(1, Math.round(cropped.height * scale));
        output.getContext('2d')!.drawImage(cropped, 0, 0, output.width, output.height);
      }
      const quality =
        typeof params.quality === 'number' ? Math.min(1, Math.max(0.3, params.quality / 100)) : 0.95;
      const blob = await new Promise<Blob>((resolve, reject) =>
        output.toBlob(
          (b) => (b ? resolve(b) : reject(new Error('JPEG 编码失败'))),
          'image/jpeg',
          quality,
        ),
      );
      const requestedName =
        typeof params.destination === 'string' && params.destination.trim()
          ? params.destination.split(/[\\/]/).pop()!
          : asset.filename.replace(/\.[^.]+$/, '') + '-edited.jpg';
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = requestedName;
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
      result = {
        path: link.download,
        width: output.width,
        height: output.height,
        quality: Math.round(quality * 100),
        color_space: typeof params.color_space === 'string' ? params.color_space : 'preserve',
      };
      break;
    }
    case 'asset.export_original': {
      if (!asset) throw new Error('图片不存在。');
      const file = files.get(asset.id);
      if (!file) throw new Error('此图片已不在浏览器会话中，请重新选择文件。');
      const requestedName =
        typeof params.destination === 'string' && params.destination.trim()
          ? params.destination.split(/[\\/]/).pop()!
          : asset.filename;
      const url = URL.createObjectURL(file);
      const link = document.createElement('a');
      link.href = url;
      link.download = requestedName;
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
      result = {
        path: link.download,
        bytes: file.size,
      };
      break;
    }
    case 'xmp.policy.get':
      result = { auto_write: demoXmpAutoWrite };
      break;
    case 'xmp.policy.set':
      demoXmpAutoWrite = Boolean(params.auto_write);
      result = { auto_write: demoXmpAutoWrite };
      break;
    case 'asset.xmp.write': {
      const targets = resolveDemoTargets(params);
      let written = 0;
      let skipped = 0;
      for (const item of targets) {
        const hasKeywords = (item.keywords?.length || 0) > 0;
        const hasColor = item.color_label && item.color_label !== 'none';
        if (
          !item.rating &&
          (!item.flag || item.flag === 'none') &&
          !hasColor &&
          !hasKeywords &&
          !item.crop &&
          !demoSidecars.has(item.id)
        ) {
          skipped++;
        } else {
          demoSidecars.set(item.id, {
            rating: item.rating,
            flag: item.flag || 'none',
            color_label: item.color_label || 'none',
            keywords: [...(item.keywords || [])],
            crop: item.crop ? { ...item.crop } : null,
          });
          written++;
        }
      }
      result = { written, skipped, errors: [] };
      break;
    }
    case 'asset.xmp.read': {
      const targets = resolveDemoTargets(params);
      let updated = 0;
      let unchanged = 0;
      let missing_sidecar = 0;
      for (const item of targets) {
        const sidecar = demoSidecars.get(item.id);
        if (!sidecar) {
          missing_sidecar++;
          continue;
        }
        const changed =
          item.rating !== sidecar.rating ||
          (item.flag || 'none') !== sidecar.flag ||
          (item.color_label || 'none') !== sidecar.color_label ||
          JSON.stringify(item.keywords || []) !== JSON.stringify(sidecar.keywords || []) ||
          JSON.stringify(item.crop || null) !== JSON.stringify(sidecar.crop || null);
        if (changed) {
          item.rating = sidecar.rating;
          item.flag = sidecar.flag;
          item.color_label = sidecar.color_label;
          item.keywords = [...sidecar.keywords];
          item.crop = sidecar.crop ? { ...sidecar.crop } : null;
          updated++;
        } else {
          unchanged++;
        }
      }
      result = { updated, unchanged, missing_sidecar, errors: [] };
      break;
    }
    default:
      throw new Error('此功能需要 Lumen 桌面版。浏览器演示不会模拟文件系统或远程操作成功。');
  }
  return result as T;
}

const demoAutoTiers: PreviewTier[] = ['t256', 't512', 't1024', 'p2560'];
function demoTier(params: Record<string, unknown>): PreviewTier {
  if (typeof params.tier === 'string' && params.tier in TIER_PIXELS)
    return params.tier as PreviewTier;
  const max = Number(params.max_size || 2560);
  return demoAutoTiers.find((t) => TIER_PIXELS[t] >= max) ?? 'p2560';
}
function demoPreviewSize(asset: Asset, tier: PreviewTier, uncropped: boolean) {
  const crop = uncropped ? null : asset.crop;
  const width = Math.max(1, Math.round((asset.width || 1) * (crop?.width ?? 1)));
  const height = Math.max(1, Math.round((asset.height || 1) * (crop?.height ?? 1)));
  const ratio = Math.min(1, TIER_PIXELS[tier] / Math.max(width, height));
  return {
    width: Math.max(1, Math.round(width * ratio)),
    height: Math.max(1, Math.round(height * ratio)),
  };
}
/** Blob URLs may still be on their way into an <img>; revoke them only after a grace period. */
const REVOKE_GRACE_MS = 30_000;
function retireDemoPreview(entry: Promise<{ url: string }>) {
  void entry
    .then(({ url }) => setTimeout(() => URL.revokeObjectURL(url), REVOKE_GRACE_MS))
    .catch(() => {});
}
function clearDemoPreviews() {
  for (const entry of previewCache.values()) retireDemoPreview(entry);
  previewCache.clear();
  for (const url of mediaUrlCache.values()) URL.revokeObjectURL(url);
  mediaUrlCache.clear();
  videoPosterCache.clear();
}

export function demoMediaUrl(id: string): string {
  const existing = mediaUrlCache.get(id);
  if (existing) return existing;
  const file = files.get(id);
  if (!file) throw new Error('此视频已不在浏览器会话中，请重新选择文件。');
  const url = URL.createObjectURL(file);
  mediaUrlCache.set(id, url);
  return url;
}
function renderDemoPreview(
  id: string,
  tier: PreviewTier,
  uncropped: boolean,
  revision: number,
  preferRaw = false,
) {
  const crop = uncropped ? null : assets.get(id)?.crop;
  const key = JSON.stringify([id, tier, uncropped, revision, crop || null, preferRaw]);
  let entry = previewCache.get(key);
  if (entry) {
    // Least-recently handed out goes first.
    previewCache.delete(key);
    previewCache.set(key, entry);
  } else {
    entry = (async () => {
      const original = applyCrop(await canvasFor(id), crop);
      const ratio = Math.min(1, TIER_PIXELS[tier] / Math.max(original.width, original.height));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(original.width * ratio));
      canvas.height = Math.max(1, Math.round(original.height * ratio));
      canvas.getContext('2d')!.drawImage(original, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob(
          (b) => (b ? resolve(b) : reject(new Error('JPEG 编码失败'))),
          'image/jpeg',
          0.88,
        ),
      );
      return { url: URL.createObjectURL(blob), width: canvas.width, height: canvas.height };
    })();
    const created = entry;
    created.catch(() => {
      if (previewCache.get(key) === created) previewCache.delete(key);
    });
    previewCache.set(key, entry);
    if (previewCache.size > 200) {
      const oldest = previewCache.keys().next().value!;
      retireDemoPreview(previewCache.get(oldest)!);
      previewCache.delete(oldest);
    }
  }
  return entry;
}
const demoSrPrepared = new Set<string>();

/** Browser demo counterpart of the desktop `neb` protocol URL. */
export async function demoPreviewUrl(
  id: string,
  tier: PreviewTier,
  uncropped = false,
  revision = 0,
  preferRaw = false,
  superResScale: 1 | 2 | 4 = 1,
): Promise<string> {
  void superResScale;
  return (await renderDemoPreview(id, tier, uncropped, revision, preferRaw)).url;
}

/** Camera-style local wall time, `YYYY-MM-DDTHH:mm:ss`, as the catalog stores it. */
function localStamp(time: number): string {
  const d = new Date(time);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/** Overview numbers for the demo, from the same list the grid shows. */
function browserStats(items: Asset[]) {
  const days = new Map<string, number>();
  const cameras = new Map<string, number>();
  const lenses = new Map<string, number>();
  let picks = 0;
  let rejects = 0;
  let rated = 0;
  let undated = 0;
  for (const item of items) {
    if (item.flag === 'pick') picks++;
    else if (item.flag === 'reject') rejects++;
    else if (item.rating > 0) rated++;
    const day = item.captured_at?.slice(0, 10);
    if (day) days.set(day, (days.get(day) ?? 0) + 1);
    else undated++;
    const camera = item.metadata?.Camera;
    if (camera) cameras.set(camera, (cameras.get(camera) ?? 0) + 1);
    const lens = item.metadata?.Lens;
    if (lens) lenses.set(lens, (lenses.get(lens) ?? 0) + 1);
  }
  const ranked = (map: Map<string, number>) =>
    [...map]
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, 12)
      .map(([name, count]) => ({ name, count }));
  return {
    photos: items.length,
    files: items.length,
    bytes: items.reduce((sum, item) => sum + item.size, 0),
    picks,
    rejects,
    rated,
    unprocessed: items.length - picks - rejects - rated,
    undated,
    days: [...days]
      .sort((a, b) => a[0].localeCompare(b[0]))
      .map(([day, count]) => ({ day, count })),
    cameras: ranked(cameras),
    lenses: ranked(lenses),
    focal: [],
    iso: [],
  };
}

const browserTrash = new Map<string, { asset: Asset; token: string }>();
let trashSequence = 0;
let demoXmpAutoWrite = true;
const demoSidecars = new Map<
  string,
  { rating: number; flag: Flag; color_label: ColorLabel; keywords: string[]; crop: Asset['crop'] }
>();
function autoSyncDemoSidecar(item: Asset) {
  if (!demoXmpAutoWrite) return;
  if (
    !item.rating &&
    (!item.flag || item.flag === 'none') &&
    (!item.color_label || item.color_label === 'none') &&
    !(item.keywords && item.keywords.length) &&
    !item.crop &&
    !demoSidecars.has(item.id)
  )
    return;
  demoSidecars.set(item.id, {
    rating: item.rating,
    flag: item.flag || 'none',
    color_label: item.color_label || 'none',
    keywords: [...(item.keywords || [])],
    crop: item.crop ? { ...item.crop } : null,
  });
}
function normalizeDemoKeyword(raw: unknown): string {
  return String(raw || '')
    .split(/[>|/]/)
    .map((part) => part.trim())
    .filter(Boolean)
    .join(' > ');
}
function resolveDemoListOptions(options: AssetListOptions): {
  options: AssetListOptions;
  allowedIds?: ReadonlySet<string>;
} {
  if (!options.collection_id) return { options };
  const coll = demoCollections.get(options.collection_id);
  if (!coll) return { options, allowedIds: new Set() };
  if (coll.kind === 'manual') {
    return { options, allowedIds: demoCollectionItems.get(coll.id) ?? new Set() };
  }
  const rules = coll.rules ?? {};
  const merged: AssetListOptions = {
    ...options,
    rating: Math.max(options.rating ?? 0, rules.rating ?? 0) || undefined,
    rating_max:
      options.rating_max !== undefined && rules.rating_max !== undefined
        ? Math.min(options.rating_max, rules.rating_max)
        : (options.rating_max ?? rules.rating_max ?? undefined),
    flag: options.flag && options.flag !== 'any' ? options.flag : (rules.flag ?? undefined),
    color_label:
      options.color_label && options.color_label !== 'any'
        ? options.color_label
        : (rules.color_label ?? undefined),
    format:
      options.format && options.format !== 'all' ? options.format : (rules.format ?? undefined),
    camera: options.camera || rules.camera || undefined,
    lens: options.lens || rules.lens || undefined,
    keyword: options.keyword || rules.keyword || undefined,
    query: [options.query, rules.query].filter(Boolean).join(' ').trim() || undefined,
    captured_from: options.captured_from || rules.captured_from || undefined,
    captured_to: options.captured_to || rules.captured_to || undefined,
  };
  return { options: merged };
}
function hydrateDemoCollection(coll: Collection): Collection {
  const { options, allowedIds } = resolveDemoListOptions({
    library_id: coll.library_id,
    collection_id: coll.id,
  });
  const total = browserAssetList(
    [...assets.values()],
    { ...options, limit: 100000, offset: 0 },
    browserLibrary.pair_raw_jpeg,
    allowedIds,
  ).total;
  return { ...coll, item_count: total };
}
function resolveDemoTargets(params: Record<string, unknown>): Asset[] {
  if (Array.isArray(params.ids)) {
    return (params.ids as string[])
      .map((id) => assets.get(id))
      .filter((item): item is Asset => !!item);
  }
  if (typeof params.library_id === 'string') {
    return [...assets.values()].filter((item) => item.library_id === params.library_id);
  }
  return [];
}
