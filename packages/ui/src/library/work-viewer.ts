import type { AssetIdsResult } from '../model';
import type { ViewerQueue } from './viewer-opening';

export const WORK_PHOTO_GONE = '这张照片已不在当前工作范围内，请返回图片库重新选择。';
export const WORK_SCOPE_FAILED = '无法核实工作范围，请返回图片库检查工作来源后重试。';

export function workQueue(queue?: ViewerQueue | null): queue is ViewerQueue & {
  options: { workflow_id: string };
} {
  return queue?.options.workflow_id !== undefined;
}

/** Membership and the current RAW/JPEG relationship must come from the same read.
 * The work query already checks the library binding inside its transaction.
 * Never fall back to a seed, a partial page or a second, less restrictive query. */
export async function readWorkQueue(
  queue: ViewerQueue,
  requested: string,
  read: (params: Record<string, unknown>) => Promise<AssetIdsResult>,
): Promise<string[]> {
  const { options, library_id, replace_representative_id: paired } = queue;
  if (
    typeof options.workflow_id !== 'string' ||
    !options.workflow_id.trim() ||
    !library_id ||
    (options.library_id !== undefined && options.library_id !== library_id)
  )
    throw new Error(WORK_SCOPE_FAILED);
  const replace = !!paired && paired !== requested;
  const snapshot = await read({
    ...options,
    library_id,
    ...(replace ? { include_companions: true } : {}),
  });
  const ids = snapshot?.ids;
  if (
    !Array.isArray(ids) ||
    ids.length !== snapshot.total ||
    ids.some((id) => typeof id !== 'string' || !id) ||
    new Set(ids).size !== ids.length
  )
    throw new Error(WORK_SCOPE_FAILED);
  if (ids.includes(requested)) return ids;
  if (replace && ids.includes(paired) && snapshot.companions?.[paired] === requested)
    return ids.map((id) => (id === paired ? requested : id));
  throw new Error(WORK_PHOTO_GONE);
}
