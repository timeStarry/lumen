import { stepRating } from '../culling';
import type { Asset, ColorLabel, Flag } from '../model';

export interface Marks {
  rating?: number;
  flag?: Flag;
  color_label?: ColorLabel;
}
export type MarkRequest = Marks & { rating_delta?: 1 | -1 };
export interface MarkChange {
  id: string;
  before: Marks;
  after: Marks;
}
export type MarkUpdate = Marks & { id: string };
export interface MarkReceipt {
  ids: string[];
  changes: MarkChange[];
}

export function markValues(source: Marks, fields: MarkRequest): Marks {
  return {
    ...(fields.rating !== undefined || fields.rating_delta !== undefined
      ? { rating: source.rating ?? 0 }
      : {}),
    ...(fields.flag !== undefined ? { flag: source.flag || 'none' } : {}),
    ...(fields.color_label !== undefined ? { color_label: source.color_label || 'none' } : {}),
  };
}

export function markTarget(source: Marks, fields: MarkRequest): Marks {
  if (fields.rating_delta) return { rating: stepRating(source.rating ?? 0, fields.rating_delta) };
  return markValues(fields, fields);
}

export function equalMarks(source: Marks, expected: Marks) {
  return (
    (expected.rating === undefined || (source.rating ?? 0) === expected.rating) &&
    (expected.flag === undefined || (source.flag ?? 'none') === expected.flag) &&
    (expected.color_label === undefined || (source.color_label ?? 'none') === expected.color_label)
  );
}

export interface PendingMark {
  request: MarkRequest;
  ids: string[];
}

/** Per-field projection. A late commit or error cannot overwrite a newer keystroke. */
export function createPendingMarks(
  get: (id: string) => Asset | undefined,
  patch: (values: MarkUpdate[]) => void,
) {
  const base = new Map<string, Marks>();
  const actions: PendingMark[] = [];
  const projected = new Map<string, Marks>();

  function add(action: PendingMark) {
    const updates: MarkUpdate[] = [];
    for (const id of action.ids) {
      const item = get(id);
      if (!item) continue;
      const original = base.get(id);
      base.set(id, { ...markValues(item, action.request), ...original });
      const fields = markTarget(item, action.request);
      projected.set(id, { ...projected.get(id), ...fields });
      if (!equalMarks(item, fields)) updates.push({ id, ...fields });
    }
    actions.push(action);
    patch(updates);
  }

  function settle(action: PendingMark | undefined, updates: MarkUpdate[]) {
    if (action) {
      const at = actions.indexOf(action);
      if (at >= 0) actions.splice(at, 1);
    }
    for (const { id, ...fields } of updates) {
      if (get(id)) base.set(id, { ...base.get(id), ...fields });
    }
    // Unloaded rows never need to stay in the optimistic projection.
    projected.clear();
    for (const pending of actions) {
      for (const id of pending.ids) {
        const original = base.get(id);
        if (!original) continue;
        const previous = projected.get(id);
        projected.set(id, {
          ...previous,
          ...markTarget({ ...original, ...previous }, pending.request),
        });
      }
    }
    const values: MarkUpdate[] = [];
    for (const [id, fields] of base) {
      values.push({ id, ...fields, ...projected.get(id) });
      if (!projected.has(id)) base.delete(id);
    }
    patch(values);
  }

  return {
    add,
    settle,
    committed: (id: string) => base.get(id),
    overlay: (item: Asset): Asset =>
      projected.has(item.id) ? { ...item, ...projected.get(item.id) } : item,
  };
}

/** Keep browser-only files subject to the same undo conflict checks as the desktop. */
export function applyBrowserMarks(targets: Asset[], params: Record<string, unknown>) {
  const byId = new Map(targets.map((item) => [item.id, item]));
  const request = params as MarkRequest;
  let changes: MarkChange[] = [];
  if (Array.isArray(params.restore)) {
    changes = (params.restore as MarkChange[]).map(({ id, before, after }) => {
      const target = byId.get(id);
      if (!target || !equalMarks(target, after))
        throw new Error('E_CONFLICT: 照片已移除或标记已更新。');
      return { id, before: after, after: before };
    });
  } else {
    for (const item of targets) {
      const after = markTarget(item, request);
      if (!equalMarks(item, after))
        changes.push({ id: item.id, before: markValues(item, request), after });
    }
  }
  for (const change of changes) Object.assign(byId.get(change.id)!, change.after);
  return { updated: targets.length, ...(params.return_changes ? { changes } : {}) };
}
