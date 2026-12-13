import { errorMessage, type Asset, type AssetListOptions, type ColorLabel } from '../model';
import { chunkIds } from '../selection';
import { publishMarks } from './flag-sync';
import { markHudText, type UndoEntry, type UndoHistory } from '../undo';
import {
  createPendingMarks,
  markTarget,
  type MarkRequest,
  type Marks,
  type MarkChange,
  type MarkUpdate,
  type MarkReceipt,
  type PendingMark,
} from './marks';

interface Port {
  ids: () => string[];
  get: (id: string) => Asset | undefined;
  list: () => AssetListOptions;
  execute: <T>(command: string, params: Record<string, unknown>) => Promise<T>;
  patch: (changes: MarkUpdate[]) => void;
  history: UndoHistory;
  hud: (label: string, icon: 'star' | 'flag') => void;
  notice: (message: string) => void;
  error: (message: string) => void;
  reload: () => Promise<void>;
  refreshCounts: (request: MarkRequest) => void;
  onSettled?: () => void;
}

export function affectsListing(options: AssetListOptions, request: MarkRequest) {
  if (options.collection_id) return true;
  const stars = request.rating !== undefined || request.rating_delta !== undefined;
  if (options.review_state && (request.flag || stars)) return true;
  if (stars && (options.rating || options.rating_max !== undefined || options.sort_by === 'rating'))
    return true;
  if (request.flag && options.flag && options.flag !== 'any') return true;
  return !!request.color_label && !!options.color_label && options.color_label !== 'any';
}

/** Serialise writes without delaying visual feedback. Persist the server's actual
 * per-member changes, including paired originals and unloaded Ctrl+A results. */
export function createMarkActions(port: Port) {
  const observers = new Set<(updates: MarkUpdate[]) => void>();
  const projection = createPendingMarks(port.get, (updates) => {
    port.patch(updates);
    for (const listener of observers) listener(updates);
  });
  function observe(listener: (updates: MarkUpdate[]) => void) {
    observers.add(listener);
    return () => {
      observers.delete(listener);
    };
  }
  let tail: Promise<unknown> = Promise.resolve();
  function enqueue(run: () => Promise<void>) {
    const job = port.history.ordered(run);
    tail = job.catch(() => undefined);
    return job;
  }

  async function write(action: PendingMark, receipts: MarkReceipt[], confirmed: MarkUpdate[]) {
    // Single items need the same transactional before-image as paired and batch
    // edits. The selected row may predate an update from another window.
    for (const ids of chunkIds(action.ids)) {
      const result = await port.execute<{ changes: MarkChange[] }>('asset.mark_batch', {
        ids,
        ...action.request,
        return_changes: true,
      });
      if (!Array.isArray(result?.changes))
        throw new Error('缺少标记回执，请刷新核对结果并检查桌面版本。');
      if (result.changes.length) receipts.push({ ids, changes: result.changes });
      publishMarks(result.changes, 'after');
      const changed = new Set(result.changes.map((change) => change.id));
      for (const id of ids) {
        if (changed.has(id) || !port.get(id)) continue;
        // Unchanged rows have no undo receipt. For +/- this proves the
        // stored value was already at the corresponding end of the range.
        const delta = action.request.rating_delta;
        const value = delta ? { rating: delta === 1 ? 5 : 0 } : markTarget({}, action.request);
        confirmed.push({ id, ...value });
      }
    }
  }

  /** Roll back only committed chunks. If one conflicts it remains retryable,
   * and another undo will not attempt to restore an already restored chunk. */
  async function restore(receipts: MarkReceipt[], updates: MarkUpdate[]) {
    let firstError: unknown;
    for (let i = receipts.length - 1; i >= 0; i--) {
      const { ids, changes } = receipts[i];
      try {
        await port.execute('asset.mark_batch', { ids, restore: changes });
        publishMarks(changes, 'before');
        for (const change of changes) updates.push({ id: change.id, ...change.before });
        receipts.splice(i, 1);
      } catch (error) {
        firstError ??= error;
      }
    }
    if (firstError) throw firstError;
  }

  function sync(library: string | undefined, request: MarkRequest, failed: boolean) {
    port.onSettled?.();
    const options = port.list();
    if (library !== options.library_id) return;
    port.refreshCounts(request);
    if (failed || affectsListing(options, request))
      void port
        .reload()
        .catch((error) => port.error(`标记状态需要重新加载。${errorMessage(error)}`));
  }

  function restorer(receipts: MarkReceipt[], library: string | undefined, request: MarkRequest) {
    return () =>
      enqueue(async () => {
        const updates: MarkUpdate[] = [];
        if (!receipts.length) return;
        try {
          await restore(receipts, updates);
        } finally {
          projection.settle(undefined, updates);
          sync(library, request, !!receipts.length);
        }
      });
  }

  function run(request: MarkRequest, fromKeyboard: boolean) {
    const ids = port.ids();
    if (!ids.length) return Promise.resolve();
    const library = port.list().library_id;
    const item = ids.length === 1 ? port.get(ids[0]) : undefined;
    const text =
      request.rating_delta && !item
        ? request.rating_delta > 0
          ? '星级 +1'
          : '星级 -1'
        : markHudText(markTarget(item ?? {}, request));
    if (fromKeyboard) port.hud(text, request.flag || request.color_label ? 'flag' : 'star');
    const action = { ids, request };
    const receipts: MarkReceipt[] = [];
    projection.add(action);
    const entry: UndoEntry = {
      label: ids.length > 1 ? `标记 ${ids.length} 张照片` : text,
      ids,
      revert: restorer(receipts, library, request),
    };
    port.history.push(entry);
    return enqueue(async () => {
      let failed = false;
      const confirmed: MarkUpdate[] = [];
      try {
        await write(action, receipts, confirmed);
        entry.weight = receipts.reduce((sum, receipt) => sum + receipt.changes.length, 0);
        if (ids.length > 1 && receipts.length) {
          const count = receipts.reduce((sum, receipt) => sum + receipt.changes.length, 0);
          port.notice(`已更新 ${count} 个文件的标记。`);
        }
      } catch (error) {
        failed = true;
        try {
          await restore(receipts, []);
          port.error(`标记未保存：${errorMessage(error)}`);
        } catch (rollback) {
          port.error(
            `部分标记未能回滚，可再次撤销。${errorMessage(error)} · ${errorMessage(rollback)}`,
          );
        }
      } finally {
        if (!receipts.length) port.history.remove(entry);
        for (const receipt of receipts)
          for (const { id, after } of receipt.changes)
            if (port.get(id)) confirmed.push({ id, ...after });
        projection.settle(action, confirmed);
        if (failed || receipts.length || confirmed.length) sync(library, request, failed);
      }
    });
  }

  return {
    observe,
    restorer,
    markSelection: (mark: Marks, fromKeyboard = false) => run(mark, fromKeyboard),
    stepSelectionRating: (delta: 1 | -1, fromKeyboard = false) =>
      run({ rating_delta: delta }, fromKeyboard),
    rate: (rating: number) => run({ rating }, false),
    setInspectorColorLabel: (color_label: ColorLabel) => run({ color_label }, false),
    toggleColor: (color: ColorLabel) => {
      const allSame = port.ids().every((id) => port.get(id)?.color_label === color);
      return run({ color_label: allSame ? 'none' : color }, true);
    },
    overlay: projection.overlay,
    settled: () => tail,
  };
}
