import { invoke, isTauri } from '@tauri-apps/api/core';
import { emit, listen } from '@tauri-apps/api/event';
import { open, save } from '@tauri-apps/plugin-dialog';
import type { Volume } from './model';
import { createPreviewScheduler, type PreviewRequestOptions } from './concurrency';

export const desktop = isTauri();
/** Shared lanes for preview metadata IPC and `neb` image loads. */
export const schedulePreview = createPreviewScheduler();
/** Preview options stay client-side. Signals cancel queued work, never in-flight native IPC. */
export function execute<T>(
  command: string,
  params: Record<string, unknown> = {},
  options: PreviewRequestOptions = {},
): Promise<T> {
  const run = () =>
    desktop
      ? invoke<T>('execute', { command, params })
      : import('./demo').then(({ demoCommand }) => demoCommand<T>(command, params));
  return command === 'asset.preview' ? schedulePreview(run, options) : run();
}
export async function chooseDirectory(title: string, defaultPath?: string): Promise<string | null> {
  if (!desktop) return null;
  const selected = await open({
    directory: true,
    multiple: false,
    title,
    ...(defaultPath ? { defaultPath } : {}),
  });
  return typeof selected === 'string' ? selected : null;
}
export async function chooseSave(defaultPath: string): Promise<string | null> {
  if (!desktop) return defaultPath;
  return save({ title: '导出为新文件', defaultPath });
}
export async function chooseImage(): Promise<string | null> {
  if (!desktop) return null;
  const selected = await open({
    title: '打开影像文件',
    multiple: false,
    filters: [
      {
        name: '影像',
        extensions: [
          'jpg',
          'jpeg',
          'png',
          'webp',
          'tif',
          'tiff',
          'bmp',
          'gif',
          'dng',
          'cr2',
          'ico',
          'pnm',
          'pgm',
          'ppm',
          'nef',
          'arw',
          'raf',
          'orf',
          'rw2',
          'pef',
          'srw',
        ],
      },
    ],
  });
  return typeof selected === 'string' ? selected : null;
}
export type ViewerQueueContext = import('./library/viewer-opening').ViewerQueue;
export function openViewerWindow(
  assetId: string,
  assetIds: string[],
  extra: { mode?: 'view' | 'cull'; queue?: ViewerQueueContext; fromFile?: boolean } = {},
): Promise<string> {
  // Ordinary viewing keeps its original payload; culling adds mode and queue.
  return invoke<string>('open_viewer', {
    assetId,
    assetIds,
    ...(extra.mode ? { mode: extra.mode } : {}),
    ...(extra.queue ? { queue: extra.queue } : {}),
    ...(extra.fromFile ? { fromFile: true } : {}),
  });
}
export function viewerContext(): Promise<{
  asset_id: string;
  asset_ids: string[];
  mode?: 'view' | 'cull';
  queue?: ViewerQueueContext | null;
  /** Opened from a file: a single photo browses the images in its folder. */
  from_file?: boolean;
}> {
  return invoke('viewer_context');
}
export function listVolumes(): Promise<Volume[]> {
  return desktop ? invoke('list_volumes') : Promise.resolve([]);
}
export function revealInFolder(path: string): Promise<void> {
  if (!desktop) return Promise.reject(new Error('此功能需要 Lumen 桌面版。'));
  return invoke('reveal_in_folder', { path });
}
export function openDataDirectory(): Promise<void> {
  if (!desktop) return Promise.reject(new Error('此功能需要 Lumen 桌面版。'));
  return invoke('open_data_dir');
}
export function openProjectUrl(url: string): Promise<void> {
  if (!desktop) {
    if (typeof window !== 'undefined') window.open(url, '_blank', 'noopener,noreferrer');
    return Promise.resolve();
  }
  return invoke('open_url', { url });
}
export function openExternal(options: {
  id?: string;
  path: string;
  appPath?: string;
}): Promise<void> {
  if (!desktop) return Promise.reject(new Error('此功能需要 Lumen 桌面版。'));
  return invoke('open_external', {
    id: options.id ?? null,
    path: options.path,
    appPath: options.appPath ?? null,
  });
}
export async function chooseExternalApp(): Promise<string | null> {
  if (!desktop) return null;
  const selected = await open({
    title: '选择外部精修软件',
    multiple: false,
  });
  return typeof selected === 'string' ? selected : null;
}
export function ejectVolume(
  path: string,
): Promise<{ path: string; name: string; ejected: boolean }> {
  if (!desktop) return Promise.reject(new Error('此功能需要 Lumen 桌面版。'));
  return invoke('eject_volume', { path });
}
const PREGENERATE_KEY = 'nebulume.pregenerate-previews';
/** Background grid-preview rendering after a scan; on unless the user turned it off. */
export function readPregenerate(): boolean {
  try {
    return localStorage.getItem(PREGENERATE_KEY) !== 'false';
  } catch {
    return true;
  }
}
export function writePregenerate(value: boolean) {
  try {
    localStorage.setItem(PREGENERATE_KEY, String(value));
  } catch {
    /* The preference remains effective for this session. */
  }
}
export interface PregenerateProgress {
  job_id: string;
  library_id: string;
  status: 'running' | 'completed' | 'cancelled' | 'skipped' | 'failed';
  processed: number;
  total: number;
  rendered: number;
  cached: number;
  failed: number;
  skipped: number;
  cancelled: boolean;
  skip_reason: 'memory_only' | 'no_local_assets' | null;
  error: string | null;
}
/** Resolves with the terminal report. The caller applies the automatic-scan preference. */
export function pregeneratePreviews(
  libraryId: string,
  tier: string,
  jobId: string,
): Promise<PregenerateProgress> {
  if (!desktop) return Promise.reject(new Error('此功能需要 Lumen 桌面版。'));
  return invoke('pregenerate_previews', { libraryId, tier, jobId });
}
export function cancelPregeneration(jobId: string): Promise<boolean> {
  if (!desktop) return Promise.resolve(false);
  return invoke('cancel_pregeneration', { jobId });
}
const WATCH_KEY = 'nebulume.watch-libraries';
/** Automatic re-indexing when local library folders change; on unless turned off. */
export function readWatchLibraries(): boolean {
  try {
    return localStorage.getItem(WATCH_KEY) !== 'false';
  } catch {
    return true;
  }
}
export function writeWatchLibraries(value: boolean) {
  try {
    localStorage.setItem(WATCH_KEY, String(value));
  } catch {
    /* The preference remains effective for this session. */
  }
}
/** (Re)starts watching every online local library; returns the watched ids. */
export function watchLibraries(enabled = readWatchLibraries()): Promise<string[]> {
  if (!desktop) return Promise.resolve([]);
  return invoke('watch_libraries', { enabled });
}

export interface CliStatus {
  bundled: boolean;
  binary_path: string | null;
  bin_dir: string | null;
  on_path: boolean;
  path_registered?: boolean;
  review_identifier?: string;
  command_prefix?: string | null;
  version: string | null;
  command_name: string;
  data_dir: string;
  skill_markdown: string;
  agent_prompt: string;
}

export interface CliProbeResult {
  ok: boolean;
  binary_path: string;
  latency_ms: number;
  version: string | null;
  summary: string;
}

export const AI_PACKS_CHANGED_EVENT = 'lumen-ai-packs-changed';
export const AI_OPEN_SETTINGS_EVENT = 'lumen-open-ai-settings';
export const IMPORT_SOURCE_EVENT = 'lumen:import-source';

export interface ImportSourceRequest {
  seq: number;
  path: string;
}

export async function takePendingImport(): Promise<ImportSourceRequest | null> {
  if (!desktop) return null;
  try {
    return (await invoke<ImportSourceRequest | null>('take_pending_import')) ?? null;
  } catch {
    return null;
  }
}

export function broadcastAiPacksChanged(snapshot: AiPacksSnapshot): void {
  window.dispatchEvent(new CustomEvent(AI_PACKS_CHANGED_EVENT, { detail: snapshot }));
  if (desktop) {
    void emit(AI_PACKS_CHANGED_EVENT, snapshot)
      .catch(() => undefined);
  }
}

function safeUnlisten(fn: (() => void | Promise<void>) | null | undefined): void {
  if (!fn) return;
  void Promise.resolve()
    .then(() => fn())
    .catch(() => undefined);
}

export function subscribeAiPacksChanged(handler: (snapshot: AiPacksSnapshot) => void): () => void {
  const onLocal = (ev: Event) => {
    const detail = (ev as CustomEvent<AiPacksSnapshot>).detail;
    if (detail) handler(detail);
  };
  window.addEventListener(AI_PACKS_CHANGED_EVENT, onLocal);
  let unlistenTauri: (() => void) | null = null;
  let active = true;
  if (desktop) {
    void listen<AiPacksSnapshot>(AI_PACKS_CHANGED_EVENT, (event) => {
      if (active && event.payload) handler(event.payload);
    })
      .then((unlisten) => {
        if (!active) safeUnlisten(unlisten);
        else unlistenTauri = unlisten;
      })
      .catch(() => undefined);
  }
  return () => {
    active = false;
    window.removeEventListener(AI_PACKS_CHANGED_EVENT, onLocal);
    safeUnlisten(unlistenTauri);
  };
}

export async function requestOpenAiSettingsInManager(): Promise<void> {
  if (!desktop) return;
  try {
    await invoke('show_manager');
    await emit(AI_OPEN_SETTINGS_EVENT, { hash: '#settings-ai' });
  } catch {
    /* Standalone viewer stays usable if manager launch fails. */
  }
}

export type AiPackCategory = 'level' | 'tone' | 'denoise' | 'super_res' | 'segmentation';
export type AiPackStatus = 'not_installed' | 'installed' | 'corrupted';
export type AiRuntimeSource = 'env' | 'managed' | 'bundled' | 'system' | 'none';

export interface AiRuntimeStatus {
  runtime_available: boolean;
  runtime_managed?: boolean;
  runtime_source?: AiRuntimeSource | string;
  has_system_runtime?: boolean;
  runtime_path?: string | null;
  runtime_version?: string | null;
  provider?: string;
  packs_dir: string;
  cache_dir: string;
  total_installed_bytes: number;
  installed_count: number;
}

export interface AiPackView {
  id: string;
  display_name: string;
  category: AiPackCategory;
  version: string;
  filename: string;
  estimated_bytes: number;
  description: string;
  fallback_engine: string;
  active_engine: string;
  implemented?: boolean;
  status: AiPackStatus;
  installed_bytes?: number | null;
  sha256?: string | null;
  installed_at?: string | null;
  source_label?: string | null;
  issue?: string | null;
}

export interface AiPacksSnapshot {
  runtime: AiRuntimeStatus;
  packs: AiPackView[];
}

export interface SuperResProgressEvent {
  job_id: string;
  asset_id: string;
  phase: string;
  completed_tiles: number;
  total_tiles: number;
  percent: number;
  engine: string;
  execution_provider: string;
}

export interface PrepareSuperResBaseResult {
  cached: boolean;
  source_width: number;
  source_height: number;
  width: number;
  height: number;
  scale: 2 | 4;
  engine: string;
  execution_provider: string;
  fallback_reason?: string | null;
}

function cliCommand<T>(command: string, params?: Record<string, unknown>): Promise<T> {
  if (!desktop) return Promise.reject(new Error('命令行工具需要 Lumen 桌面版。'));
  return invoke<T>(command, params);
}

export function getCliStatus(): Promise<CliStatus> {
  return cliCommand('cli_status');
}
export function installCliToPath(): Promise<CliStatus> {
  return cliCommand('cli_install_path');
}
export function uninstallCliFromPath(): Promise<CliStatus> {
  return cliCommand('cli_uninstall_path');
}
export function probeCli(): Promise<CliProbeResult> {
  return cliCommand('cli_probe');
}

export async function chooseSkillExportPath(): Promise<string | null> {
  if (!desktop) return null;
  return save({
    title: '导出 Lumen Agent Skill 指南',
    defaultPath: 'LUMEN-SKILL.md',
    filters: [{ name: 'Markdown', extensions: ['md'] }],
  });
}

export function exportCliSkill(path: string): Promise<string> {
  return cliCommand('cli_export_skill', { path });
}

export async function chooseModelFile(packName: string): Promise<string | null> {
  if (!desktop) return `${packName}.onnx`;
  const selected = await open({
    title: `导入本地模型文件（${packName}）`,
    multiple: false,
    filters: [{ name: 'ONNX 模型包', extensions: ['onnx', 'nebpack', 'ort'] }],
  });
  return typeof selected === 'string' ? selected : null;
}

export async function chooseRuntimeFile(): Promise<string | null> {
  if (!desktop) return 'onnxruntime.dll';
  const selected = await open({
    title: '选择 ONNX Runtime 共享库文件',
    multiple: false,
    filters: [{ name: 'ONNX Runtime 动态库', extensions: ['dll', 'dylib', 'so'] }],
  });
  return typeof selected === 'string' ? selected : null;
}

const demoCancelledJobs = new Set<string>();

export async function prepareSuperResBase(
  request: {
    job_id: string;
    id: string;
    scale: 2 | 4;
    check_only?: boolean;
  },
  onProgress?: (ev: SuperResProgressEvent) => void,
  signal?: AbortSignal,
): Promise<PrepareSuperResBaseResult> {
  if (signal?.aborted) {
    throw new Error('E_CANCELLED: 已取消超分辨率重建');
  }
  if (!desktop) {
    demoCancelledJobs.delete(request.job_id);
    const res = await execute<PrepareSuperResBaseResult>('asset.super_res.prepare', {
      id: request.id,
      scale: request.scale,
      check_only: !!request.check_only,
    });
    if (signal?.aborted) {
      throw new Error('E_CANCELLED: 已取消超分辨率重建');
    }
    if (!res.cached && !request.check_only) {
      for (const [phase, done, total, percent] of [
        ['decode', 0, 4, 8] as const,
        ['upscale', 2, 4, 52] as const,
        ['upscale', 4, 4, 90] as const,
        ['cache', 4, 4, 96] as const,
      ]) {
        if (signal?.aborted || demoCancelledJobs.has(request.job_id)) {
          demoCancelledJobs.delete(request.job_id);
          throw new Error('E_CANCELLED: 已取消超分辨率重建');
        }
        onProgress?.({
          job_id: request.job_id,
          asset_id: request.id,
          phase,
          completed_tiles: done,
          total_tiles: total,
          percent,
          engine: res.engine,
          execution_provider: res.execution_provider,
        });
        await new Promise((r) => setTimeout(r, 45));
      }
      if (signal?.aborted || demoCancelledJobs.has(request.job_id)) {
        demoCancelledJobs.delete(request.job_id);
        throw new Error('E_CANCELLED: 已取消超分辨率重建');
      }
      onProgress?.({
        job_id: request.job_id,
        asset_id: request.id,
        phase: 'done',
        completed_tiles: 4,
        total_tiles: 4,
        percent: 100,
        engine: res.engine,
        execution_provider: res.execution_provider,
      });
    }
    return res;
  }
  const unlisten = await listen<SuperResProgressEvent>('super-res-progress', (event) => {
    if (event.payload?.job_id === request.job_id) {
      onProgress?.(event.payload);
    }
  });
  if (signal?.aborted) {
    safeUnlisten(unlisten);
    throw new Error('E_CANCELLED: 已取消超分辨率重建');
  }
  try {
    return await invoke<PrepareSuperResBaseResult>('prepare_super_res_base', { request });
  } finally {
    safeUnlisten(unlisten);
  }
}

export function cancelSuperRes(jobId?: string): Promise<boolean> {
  if (!desktop) {
    if (jobId) demoCancelledJobs.add(jobId);
    return Promise.resolve(true);
  }
  return invoke<boolean>('cancel_super_res', { jobId: jobId ?? null });
}
