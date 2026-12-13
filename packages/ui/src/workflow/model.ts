import { batchLabel } from '../library/batch-navigation';
import { errorMessage, type AssetListOptions, type Library, type LibraryStats } from '../model';
import { overviewAction } from '../library/overview-actions';
import type { Workflow } from './types';

export function workIssue(error: unknown, creating = false) {
  const message = errorMessage(error);
  const code = typeof error === 'object' && error && 'code' in error ? error.code : '';
  if (code === 'E_CONFLICT' || message.includes('E_CONFLICT'))
    return creating
      ? '图片库位置已变更，请重新选择来源。'
      : '工作或来源已变更，请核对最新进度后再试。';
  if (code === 'E_NOT_FOUND' || message.includes('E_NOT_FOUND'))
    return creating
      ? '在这个来源中找不到已入库的照片，请重新选择。'
      : '找不到这项工作或它的来源，请刷新工作列表。';
  return message;
}

/** These are explicit links, never edits or automatic stage transitions. Custom names
 * keep the neutral gallery action. Do not infer a photographer's intent from substrings. */
export function nextPhotoAction(work: Workflow, stats: LibraryStats) {
  const stage = !work.archived && work.stages[work.completed];
  const { groups, action } = overviewAction(stats);
  if (stage === '选片' && action) {
    return {
      label: action.button,
      pick: action.group.pick,
      route: 'cull' as const,
      hint: action.note,
    };
  }
  if (stage === '精修' || stage === '交付') {
    const chosen = groups.find((item) => item.key === 'pick' && item.count);
    if (chosen)
      return {
        label: '查看留用',
        pick: chosen.pick,
        route: 'photos' as const,
        hint: `打开这项工作中留用的 ${chosen.count.toLocaleString()} 张照片`,
      };
  }
  return { label: '查看全部照片', route: 'photos' as const, hint: '打开这项工作中的全部照片' };
}

export type WorkGroup = 'pending' | 'done' | 'archived';
export const groups: { value: WorkGroup; label: string }[] = [
  { value: 'pending', label: '待办' },
  { value: 'done', label: '已完成' },
  { value: 'archived', label: '已归档' },
];

export function groupOf(work: Workflow): WorkGroup {
  if (work.archived) return 'archived';
  return work.completed === work.stages.length ? 'done' : 'pending';
}

export function sourceName(work: Workflow) {
  if (work.import_batch_id) return work.batch ? `导入 · ${batchLabel(work.batch)}` : '导入批次';
  return work.folder || '整个图片库';
}

// Work records are replaced on refresh. Only build the localized source label
// when a search actually needs it, once per record while the user types.
const indexedSources = new WeakMap<Workflow, string>();
function matchesWork(item: Workflow, term: string) {
  if (item.name.toLowerCase().includes(term) || item.library_name.toLowerCase().includes(term))
    return true;
  if (item.stages.some((stage) => stage.toLowerCase().includes(term))) return true;
  let source = indexedSources.get(item);
  if (source === undefined) {
    source = sourceName(item).toLowerCase();
    indexedSources.set(item, source);
  }
  return source.includes(term);
}

export function workList(items: Workflow[], group: WorkGroup, query: string) {
  const term = query.toLowerCase().trim();
  const counts = { pending: 0, done: 0, archived: 0 };
  const rows: Workflow[] = [];
  for (const item of items) {
    const status = groupOf(item);
    counts[status]++;
    if (status !== group) continue;
    if (term && !matchesWork(item, term)) continue;
    rows.push(item);
  }
  return { rows, counts };
}

/** Never interpret a missing receipt, a hidden library, or two sources as an entire library. */
export function workLibrary(work: Workflow, libraries: Library[]) {
  if (work.source_unavailable || !work.library_id) return;
  if (work.import_batch_id != null || work.batch != null) {
    if (
      !work.import_batch_id ||
      work.folder ||
      work.batch?.id !== work.import_batch_id ||
      work.batch.library_id !== work.library_id
    )
      return;
  }
  return libraries.find((library) => !library.hidden && library.id === work.library_id);
}

export function workScope(work: Workflow): AssetListOptions {
  return {
    library_id: work.library_id,
    ...(work.folder ? { folder: work.folder } : {}),
    ...(work.import_batch_id ? { import_batch_id: work.import_batch_id } : {}),
  };
}

export function inWork(work: Workflow, options: AssetListOptions) {
  return (
    work.library_id === options.library_id &&
    !options.collection_id &&
    (work.folder ?? '') === (options.folder ?? '') &&
    (work.import_batch_id ?? '') === (options.import_batch_id ?? '')
  );
}

export type WorkPatch =
  | { name: string; stages: string[] }
  | { completed: number }
  | { archived: boolean };

export function previousPatch(work: Workflow, change: WorkPatch): WorkPatch {
  if ('completed' in change) return { completed: work.completed };
  if ('archived' in change) return { archived: work.archived };
  return { name: work.name, stages: work.stages };
}

export function changeName(work: Workflow, change: WorkPatch) {
  if ('completed' in change)
    return change.completed > work.completed
      ? `完成「${work.stages[work.completed]}」`
      : `重新打开「${work.stages[change.completed]}」`;
  if ('archived' in change) return change.archived ? '归档工作' : '恢复工作';
  return '编辑工作';
}
