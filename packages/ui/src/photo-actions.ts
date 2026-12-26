import { execute } from './api';
import { trashMembers, type TrashScope } from './library/trash-review';
import {
  DEFAULT_EXPORT_RECIPE,
  clampExportRecipe,
  formatExportFilename,
  type ExportRecipe,
} from './export-presets';
import { errorMessage, type Asset, type TrashResult } from './model';

/** Structured codes take precedence over incidental text in backend errors. */
export function isNameCollision(error: unknown) {
  if (typeof error === 'object' && error && 'code' in error && typeof error.code === 'string')
    return error.code === 'E_EXISTS';
  return /^E_EXISTS(?:\s*:|$)/.test(errorMessage(error));
}

export type ExportAsset = Pick<Asset, 'id' | 'filename' | 'kind' | 'variants' | 'captured_at'>;
export type OriginalFormatChoice = 'raw' | 'jpeg' | 'both';

export interface OriginalExportTarget {
  id: string;
  filename: string;
  kind: 'raw' | 'raster' | 'video';
}

export interface OriginalExportPlan {
  photoCount: number;
  pairedCount: number;
  rawTargets: OriginalExportTarget[];
  rasterTargets: OriginalExportTarget[];
  videoTargets: OriginalExportTarget[];
  allTargets: OriginalExportTarget[];
  /** True when selection includes both RAW and JPEG/raster files (via RAW+JPEG pairs or mixed selection). */
  needsFormatChoice: boolean;
}

/**
 * Inspects selected assets (and their RAW+JPEG `variants` if paired) to decide whether
 * original export can proceed immediately or needs the user to choose RAW / JPEG / Both.
 */
export async function resolveOriginalExportPlan(
  ids: string[],
  known: ReadonlyMap<string, ExportAsset>,
): Promise<OriginalExportPlan> {
  const rawTargets: OriginalExportTarget[] = [];
  const rasterTargets: OriginalExportTarget[] = [];
  const videoTargets: OriginalExportTarget[] = [];
  const allTargets: OriginalExportTarget[] = [];
  const seen = new Set<string>();
  let pairedCount = 0;

  const pushTarget = (target: OriginalExportTarget) => {
    if (seen.has(target.id)) return;
    seen.add(target.id);
    allTargets.push(target);
    if (target.kind === 'raw') rawTargets.push(target);
    else if (target.kind === 'video') videoTargets.push(target);
    else rasterTargets.push(target);
  };

  for (const id of ids) {
    let asset = known.get(id);
    if (!asset) {
      asset = await execute<Asset>('asset.get', { id });
    }
    if (asset.variants && asset.variants.length > 1) {
      pairedCount++;
      for (const variant of asset.variants) {
        pushTarget({
          id: variant.id,
          filename: variant.filename,
          kind: variant.kind,
        });
      }
    } else {
      pushTarget({
        id: asset.id,
        filename: asset.filename,
        kind: asset.kind,
      });
    }
  }

  return {
    photoCount: ids.length,
    pairedCount,
    rawTargets,
    rasterTargets,
    videoTargets,
    allTargets,
    needsFormatChoice: rawTargets.length > 0 && rasterTargets.length > 0,
  };
}

export function targetsForOriginalChoice(
  plan: OriginalExportPlan,
  choice: OriginalFormatChoice,
): OriginalExportTarget[] {
  if (choice === 'raw') return [...plan.rawTargets, ...plan.videoTargets];
  if (choice === 'jpeg') return [...plan.rasterTargets, ...plan.videoTargets];
  return plan.allTargets;
}

function numberedOriginalName(filename: string, attempt: number): string {
  if (attempt <= 1) return filename;
  const dot = filename.lastIndexOf('.');
  if (dot <= 0) return `${filename}-${attempt}`;
  return `${filename.slice(0, dot)}-${attempt}${filename.slice(dot)}`;
}

/** Copies one original photo untouched to `directory`, numbering the stem on collision. */
export async function exportOriginalUnique(id: string, directory: string, filename: string) {
  const separator = directory.includes('\\') && !directory.includes('/') ? '\\' : '/';
  const baseName = filename.split(/[\\/]/).pop() || filename;
  for (let attempt = 1; attempt <= 50; attempt++) {
    const candidate = numberedOriginalName(baseName, attempt);
    const destination = directory
      ? `${directory.replace(/[\\/]+$/, '')}${separator}${candidate}`
      : candidate;
    try {
      return await execute<{ path: string; bytes: number }>('asset.export_original', {
        id,
        destination,
      });
    } catch (e) {
      if (!isNameCollision(e)) throw e;
    }
  }
  throw new Error('E_EXISTS: 同名原片导出文件过多');
}

/** Copies original files untouched one at a time; individual failures do not abort the rest. */
export async function exportOriginals(
  targets: OriginalExportTarget[],
  directory: string,
  progress: (done: number, total: number) => void,
) {
  const failures: string[] = [];
  let exported = 0;
  for (const [index, target] of targets.entries()) {
    try {
      await exportOriginalUnique(target.id, directory, target.filename);
      exported++;
    } catch (e) {
      failures.push(`${target.filename}：${errorMessage(e)}`);
    }
    progress(index + 1, targets.length);
  }
  return { exported, failures };
}

export function originalExportSummary(
  result: { exported: number; failures: string[] },
  directory: string,
  desktop: boolean,
) {
  if (result.failures.length)
    return {
      error: `已导出 ${result.exported} 个原片，${result.failures.length} 个失败：${result.failures.slice(0, 3).join('；')}${result.failures.length > 3 ? '…' : ''}`,
    };
  return {
    notice: desktop
      ? `已导出 ${result.exported} 个原片文件到 ${directory}。`
      : `已导出 ${result.exported} 个原片文件，并交给浏览器下载。`,
  };
}

/** Exports one photo according to `recipe`, numbering the name until it is free. */
export async function exportUnique(
  id: string,
  directory: string,
  stemOrFilename: string,
  recipe: ExportRecipe = DEFAULT_EXPORT_RECIPE,
  seq = 1,
  capturedAt?: string,
  createParentDir = false,
) {
  const clean = clampExportRecipe(recipe);
  const separator = directory.includes('\\') && !directory.includes('/') ? '\\' : '/';
  const filename = /\.[a-z0-9]+$/i.test(stemOrFilename) ? stemOrFilename : `${stemOrFilename}.jpg`;
  for (let attempt = 1; attempt <= 50; attempt++) {
    const name = formatExportFilename(clean, { filename, captured_at: capturedAt }, seq, attempt);
    const destination = directory ? `${directory.replace(/[\\/]+$/, '')}${separator}${name}` : name;
    try {
      return await execute<{ path: string }>('asset.export', {
        id,
        destination,
        quality: clean.quality,
        color_space: clean.colorSpace,
        ...(clean.maxEdge ? { max_edge: clean.maxEdge } : {}),
        ...(createParentDir ? { create_parent_dir: true } : {}),
      });
    } catch (e) {
      // Export never overwrites: a taken name is reported as E_EXISTS, so try the next one.
      if (!isNameCollision(e)) throw e;
    }
  }
  throw new Error('E_EXISTS: 同名导出文件过多');
}

/** Renders photos with their crops and export recipe to a folder one at a time; failures do not stop the rest. */
export async function exportPhotos(
  ids: string[],
  directory: string,
  known: Map<string, Pick<Asset, 'filename'> & { captured_at?: string }>,
  progress: (done: number, total: number) => void,
  recipe: ExportRecipe = DEFAULT_EXPORT_RECIPE,
  createParentDir = false,
) {
  const failures: string[] = [];
  const paths: string[] = [];
  let exported = 0;
  for (const [index, id] of ids.entries()) {
    const cached = known.get(id);
    let filename = cached?.filename;
    let capturedAt = cached?.captured_at;
    try {
      if (!filename) {
        const loaded = await execute<Asset>('asset.get', { id });
        filename = loaded.filename;
        capturedAt = loaded.captured_at;
      }
      const res = await exportUnique(
        id,
        directory,
        filename,
        recipe,
        index + 1,
        capturedAt,
        createParentDir,
      );
      if (res?.path) paths.push(res.path);
      exported++;
    } catch (e) {
      failures.push(`${filename ?? id}：${errorMessage(e)}`);
    }
    progress(index + 1, ids.length);
  }
  return { exported, failures, paths };
}

export function exportSummary(
  result: { exported: number; failures: string[] },
  directory: string,
  desktop: boolean,
) {
  if (result.failures.length)
    return {
      error: `已导出 ${result.exported} 张，${result.failures.length} 张失败：${result.failures.slice(0, 3).join('；')}${result.failures.length > 3 ? '…' : ''}`,
    };
  return {
    notice: desktop
      ? `已导出 ${result.exported} 张到 ${directory}。`
      : `已生成 ${result.exported} 张 JPEG，并交给浏览器下载。`,
  };
}

/** Materialize the captured file groups per chunk, even on ordinary Delete. */
export async function trashPhotos(
  ids: string[],
  scope: TrashScope = { companions: new Map() },
  opts?: { permanent?: boolean },
): Promise<TrashResult> {
  const permanent = !!opts?.permanent;
  const result: TrashResult = { trashed: [], failed: [], ...(permanent ? { permanent: true } : {}) };
  for (let start = 0; start < ids.length; start += 1000) {
    try {
      const chunk = ids.slice(start, start + 1000);
      const part = await execute<TrashResult>('asset.trash', {
        ids: chunk,
        ...(scope.onlyRejected ? { expected_flag: 'reject' } : {}),
        ...(permanent ? { permanent: true } : {}),
        expected_members: Object.fromEntries(chunk.map((id) => [id, trashMembers(scope, id)])),
      });
      result.trashed.push(...part.trashed);
      if (part.tokens) Object.assign(result.tokens ??= {}, part.tokens);
      result.failed.push(...part.failed);
    } catch (error) {
      for (const id of ids.slice(start)) result.failed.push({id, message:errorMessage(error)});
      break;
    }
  }
  return result;
}

export function isRemovableTrashError(result: TrashResult): boolean {
  return (
    result.failed.length > 0 &&
    result.failed.some((item) => item.message.includes('E_REMOVABLE_TRASH'))
  );
}

export async function restorePhotos(ids: string[], tokens?: Record<string, string>) {
  const result = { restored: [] as string[], failed: [] as { id: string; message: string }[] };
  for (let start = 0; start < ids.length; start += 1000) {
    try {
      const chunk = ids.slice(start, start + 1000);
      const part = await execute<typeof result>('asset.restore', {
        ids: chunk,
        ...(tokens ? { expected: Object.fromEntries(chunk.map((id) => [id, tokens[id]])) } : {}),
      });
      result.restored.push(...part.restored);
      result.failed.push(...part.failed);
    } catch (error) {
      for (const id of ids.slice(start)) result.failed.push({id, message:errorMessage(error)});
      break;
    }
  }
  return result;
}

export function trashSummary(result: TrashResult, permanent = !!result.permanent) {
  const moved = result.trashed.length;
  if (permanent) {
    if (!result.failed.length) return { notice: `已永久删除 ${moved} 个文件（无法恢复）。` };
    return {
      error: `已永久删除 ${moved} 个，${result.failed.length} 个失败：${result.failed
        .slice(0, 3)
        .map((item) => item.message)
        .join('；')}`,
    };
  }
  if (!result.failed.length) return { notice: `已把 ${moved} 张照片移到废纸篓。` };
  const remote = result.failed.every((item) => item.message.includes('E_REMOTE'));
  if (remote) {
    return {
      error: `网络存储上的照片不能移到废纸篓${moved ? `；已移走 ${moved} 张本地照片` : ''}。`,
    };
  }
  const removable = result.failed.every((item) => item.message.includes('E_REMOVABLE_TRASH'));
  if (removable) {
    return {
      error: `所选照片位于移动磁盘（无系统回收站），原片未移动。`,
    };
  }
  return {
    error: `已移走 ${moved} 张，${result.failed.length} 张失败：${result.failed
      .slice(0, 3)
      .map((item) => item.message)
      .join('；')}`,
  };
}

export const formatBytes = (bytes: number) =>
  bytes >= 1e9
    ? `${(bytes / 1e9).toFixed(2)} GB`
    : bytes >= 1e6
      ? `${(bytes / 1e6).toFixed(1)} MB`
      : `${Math.max(1, Math.round(bytes / 1e3))} KB`;
