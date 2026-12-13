import { markOf } from './culling';
import { publishMarks } from './library/flag-sync';
import type { ViewerSession } from './library/viewer-session';
import { createCatalogUpdates } from './library/catalog-updates';
import {
  createPendingMarks,
  markTarget,
  type MarkChange,
  type MarkRequest,
  type MarkUpdate,
  type PendingMark,
} from './library/marks';
import { errorMessage, type Asset, type AssetListResult } from './model';
import { markHudText, type UndoEntry, type UndoHistory } from './undo';

interface ViewerMarkPort {
  execute: <T>(command: string, params: Record<string, unknown>) => Promise<T>;
  history: UndoHistory;
  session?: ViewerSession;
  get: (id: string) => Asset | undefined;
  patch: (updates: (MarkUpdate & Partial<Pick<Asset, 'variants' | 'size'>>)[]) => void;
  publish: (asset: Asset, field: 'rating' | 'flag' | 'color_label') => Promise<void>;
  currentId: () => string | undefined;
  revisit: (id: string) => void;
  error: (message: string) => void;
}

/** Both viewer modes share one ordered stream of writes and conditional restores.
 * Keyboard feedback and navigation never wait for a previous catalog request. */
export function createViewerMarks(port: ViewerMarkPort) {
  const projection = createPendingMarks(port.get, port.patch);
  const reads = createCatalogUpdates();
  let tail = Promise.resolve();
  let pending = 0;
  let failures = 0;
  let sequence = 0;

  function enqueue(work: () => Promise<void>) {
    pending++;
    const job = port.history.ordered(work);
    tail = job.then(
      () => {
        pending--;
      },
      () => {
        pending--;
        failures++;
      },
    );
    return job;
  }

  /** A native close must keep the webview alive until all accepted keys have run.
   * Keep it open on write failure so the user can see the error. */
  async function flush() {
    const start = failures;
    while (pending) await tail;
    return start === failures;
  }

  // A list/detail read can start before a write and arrive after it has settled.
  // Only those in-flight reads retain the newer marks.
  async function readAsset(id: string) {
    const read = reads.capture();
    try {
      return projection.overlay(read.apply(await port.execute<Asset>('asset.get', { id })));
    } finally {
      read.release();
    }
  }

  async function readPage(params: Record<string, unknown>) {
    const read = reads.capture();
    try {
      const page = await port.execute<AssetListResult>('asset.list', params);
      return { ...page, items: page.items.map((item) => projection.overlay(read.apply(item))) };
    } finally {
      read.release();
    }
  }

  /** A post-commit read or event failure must never turn a saved mark into a
   * failed write, or offer to restore a change that was already undone. */
  async function reconcile(
    id: string,
    request: MarkRequest,
    committed: MarkUpdate[],
    action?: PendingMark,
    conflictIds: string[] = [],
  ) {
    const updates = new Map(committed.map((update) => [update.id, update]));
    const members = new Set([id, ...updates.keys(), ...conflictIds]);
    const assets: Asset[] = [];
    const read = reads.capture();
    try {
      const rows = await Promise.all(
        [...members].map(async (member) => {
          try {
            const saved = await port.execute<Asset>('asset.get', { id: member });
            if (saved.id !== member) throw new Error('照片标识不匹配。');
            return saved;
          } catch (error) {
            port.error(`无法刷新照片标记，请重新打开照片核对。${errorMessage(error)}`);
          }
        }),
      );
      // An update from another window can arrive while either half of the
      // pair is being read. Do not publish an older row back to the grid.
      for (const row of rows) {
        if (!row) continue;
        const asset = read.apply(row);
        updates.set(asset.id, markOf(asset));
        assets.push(asset);
      }
    } finally {
      read.release();
    }
    const values = [...updates.values()];
    for (const value of values) reads.record(value);
    projection.settle(action, values);
    const field = request.flag ? 'flag' : request.color_label ? 'color_label' : 'rating';
    for (const saved of assets) {
      try {
        await port.publish(saved, field);
      } catch (error) {
        port.error(`未能通知图库刷新标记。${errorMessage(error)}`);
      }
    }
  }

  function submit(
    targetId: string,
    fields: MarkRequest,
    options: { toggleColor?: boolean; resolveId?: () => Promise<string>; revisit?: boolean } = {},
  ) {
    sequence++;
    const source = port.get(targetId);
    const toggle = options.toggleColor && fields.color_label;
    const request =
      toggle && source?.color_label === toggle ? { color_label: 'none' as const } : fields;
    const target = markTarget(source ?? {}, request);
    const label =
      !source && fields.rating_delta
        ? fields.rating_delta > 0
          ? '星级 +1'
          : '星级 -1'
        : markHudText(target);
    // Pair metadata is a hint for the optimistic UI only. The server resolves
    // the current pair itself, and records each member's own previous values.
    const members = new Set([targetId, ...(source?.variants?.map((item) => item.id) ?? [])]);
    const action: PendingMark = { ids: [...members], request };
    if (source) projection.add(action);
    let id = targetId;
    let changes: MarkChange[] = [];
    const entry: UndoEntry = {
      ids: [id],
      label,
      revert: () => {
        const undo = ++sequence;
        const focused = port.currentId();
        return enqueue(async () => {
          if (!changes.length) return;
          try {
            await port.execute('asset.mark_batch', { ids: [id], restore: changes });
            publishMarks(changes, 'before');
          } catch (error) {
            await reconcile(
              id,
              request,
              [],
              undefined,
              changes.map((change) => change.id),
            );
            throw error;
          }
          await reconcile(
            id,
            request,
            changes.map(({ id, before }) => ({ id, ...before })),
          );
          if (options.revisit && undo === sequence && focused === port.currentId())
            port.revisit(id);
        });
      },
    };
    // Reserve the history position before the first await, even when the file
    // is still being opened. A following Ctrl+Z queues directly behind this key.
    port.history.push(entry);
    const done = enqueue(async () => {
      try {
        if (options.resolveId) id = await options.resolveId();
        let command = request;
        if (toggle && !source) {
          const loaded = await port.execute<Asset>('asset.get', { id });
          if (loaded.color_label === toggle) command = { color_label: 'none' };
        }
        const result = await port.execute<{ changes: MarkChange[] }>('asset.mark_batch', {
          ids: [id],
          ...command,
          return_changes: true,
        });
        if (!Array.isArray(result?.changes))
          throw new Error('缺少标记回执，请刷新核对结果并检查桌面版本。');
        changes = result.changes;
        publishMarks(changes, 'after');
      } catch (error) {
        port.history.remove(entry);
        if (source) projection.settle(action, []);
        throw error;
      }
      if (changes.length) {
        entry.ids = changes.map((change) => change.id);
        port.session?.saveMark(entry, source?.library_id, { ids: [id], changes }, request);
      } else port.history.remove(entry);
      await reconcile(
        id,
        request,
        changes.map(({ id, after }) => ({ id, ...after })),
        source ? action : undefined,
      );
    }).then(
      () => true,
      (error) => {
        port.error(`标记未保存：${errorMessage(error)}`);
        return false;
      },
    );
    return { target, label, done };
  }

  function receive(updates: MarkUpdate[]) {
    for (const update of updates) reads.record(update);
    projection.settle(undefined, updates);
  }

  /** On a rejected move, refresh affected flags and file groups. Keep simultaneous
   * local keys projected on top of the committed values. */
  async function refreshFlags(ids: string[]) {
    let failed = false;
    const targets = [...new Set(ids)].filter((id) => port.get(id));
    for (let i = 0; i < targets.length; i += 8) {
      const read = reads.capture();
      try {
        const values = await Promise.all(
          targets.slice(i, i + 8).map(async (id) => {
            try {
              const item = await port.execute<Asset>('asset.get', { id });
              if (item.id === id) return item;
            } catch {
              // The photo could have been removed by another window.
            }
            failed = true;
          }),
        );
        // A rejected review can mean pairing changed while its flags stayed the same.
        // Refresh the next confirmation without replacing other pending marks or edits.
        port.patch(
          values.flatMap((item) =>
            item ? [{ id: item.id, variants: item.variants, size: item.size }] : [],
          ),
        );
        receive(
          values.flatMap((item) => (item ? [{ id: item.id, flag: read.apply(item).flag }] : [])),
        );
      } finally {
        read.release();
      }
    }
    return !failed;
  }

  return {
    submit,
    flush,
    refreshFlags,
    readAsset,
    readPage,
    receive,
    overlay: projection.overlay,
    pending: () => pending > 0,
  };
}
