import { batch } from 'solid-js';
import {
  errorMessage,
  type Asset,
  type AssetListOptions,
  type Library,
  type TrashResult,
} from '../model';
import {
  isRemovableTrashError,
  restorePhotos,
  trashPhotos,
  trashSummary,
} from '../photo-actions';
import type { PermanentDeleteRequest } from './PermanentDeleteDialog';
import type { createSelection } from '../selection';
import type { UndoEntry, UndoHistory } from '../undo';
import type { ViewerSession } from './viewer-session';
import { snapshotCompanions } from './trash-review';
import { networkAsset, networkLibrary } from '../network-path';

export function afterRemoval(
  order: readonly string[],
  selected: string | undefined,
  gone: ReadonlySet<string>,
) {
  const remaining = order.filter((id) => !gone.has(id));
  if (selected && !gone.has(selected)) return selected;
  const at = Math.max(0, order.indexOf(selected ?? ''));
  return order.slice(at).find((id) => !gone.has(id)) ?? remaining.at(-1);
}

/** Only restore files still outstanding; successfully restored members must
 * never turn a partial retry into a spurious "already exists" failure. */
export function createRestore(
  { trashed, tokens }: TrashResult,
  apply: (restored: string[]) => Promise<void>,
) {
  return restorePending(new Set(trashed), tokens, apply);
}

function restorePending(
  pending: Set<string>,
  tokens: TrashResult['tokens'],
  apply: (restored: string[]) => Promise<void>,
) {
  return async () => {
    const result = await restorePhotos([...pending], tokens);
    for (const id of result.restored) pending.delete(id);
    if (result.restored.length) await apply(result.restored);
    if (pending.size)
      throw new Error(
        `${pending.size} 个文件未能放回，可重试撤销。${result.failed[0]?.message ?? ''}`,
      );
  };
}

/** Reserve the undo step before the first await. An immediate Ctrl+Z waits
 * for the real filesystem receipt, not an earlier, unrelated rating step. */
export function reserveTrashUndo(
  history: UndoHistory,
  ids: string[],
  weight = ids.length,
  session?: ViewerSession,
) {
  let complete!: () => void;
  const pending = new Promise<void>((resolve) => {
    complete = resolve;
  });
  let restore: (() => Promise<void>) | undefined;
  const entry: UndoEntry = {
    label: '移到废纸篓',
    ids,
    weight,
    pendingRemoval: true,
    revert: async () => {
      await pending;
      await restore?.();
    },
  };
  history.push(entry);
  return (result?: TrashResult, apply?: (restored: string[]) => Promise<void>) => {
    entry.pendingRemoval = false;
    if (result?.trashed.length && apply) {
      entry.ids = result.trashed;
      entry.label = `已把 ${result.trashed.length} 个文件移到废纸篓。`;
      const outstanding = new Set(result.trashed);
      restore = restorePending(outstanding, result.tokens, apply);
      if (session) {
        const refresh = session.refresh;
        session.save(
          entry,
          restorePending(outstanding, result.tokens, async () => refresh()),
        );
      }
      history.showToast(entry);
    } else history.remove(entry);
    complete();
  };
}

interface TrashPort {
  library: () => Library | undefined;
  ids: () => string[];
  items: () => Asset[];
  setItems: (assets: Asset[]) => void;
  list: () => AssetListOptions;
  selection: ReturnType<typeof createSelection>;
  total: () => number;
  setTotal: (value: number) => void;
  setFileTotal: (value: number | undefined) => void;
  fileTotal: () => number | undefined;
  busy: () => string;
  setBusy: (value: string) => void;
  error: (value: string) => void;
  notice?: (value: string) => void;
  confirmPermanent?: (request: PermanentDeleteRequest) => void;
  clear: () => void;
  history: UndoHistory;
  focus: (id: string) => void;
  beforeWrite: () => Promise<unknown>;
  reload: () => Promise<void>;
  refreshFolders: () => Promise<void>;
  cancelRead: () => void;
  active: () => boolean;
}

export function createTrashActions(port: TrashPort) {
  const canTrash = (item?: Asset) =>
    !!port.library() && !networkLibrary(port.library()) && (!item || !networkAsset(item));

  function describeSelection(
    ids: string[],
    companions: ReadonlyMap<string, string>,
  ): { fileCount: number; paired: boolean; locationHint?: string } {
    const files = new Set<string>();
    let paired = false;
    for (const id of ids) {
      files.add(id);
      const other = companions.get(id);
      if (other) {
        files.add(other);
        paired = true;
      }
    }
    const lib = port.library();
    const locationHint = lib
      ? lib.volume_label
        ? `移动磁盘 · ${lib.volume_label} · ${lib.root}`
        : `移动磁盘 · ${lib.root}`
      : undefined;
    return { fileCount: files.size, paired, locationHint };
  }

  async function runTrash(ids: string[], permanent: boolean) {
    if (!ids.length || port.busy()) return;
    if (!canTrash()) {
      port.error('网络位置的照片不能移到本机废纸篓。可按 X 标记淘汰。');
      return;
    }
    const options = port.list();
    const current = () => JSON.stringify(options) === JSON.stringify(port.list());
    const before = port.items().slice();
    const total = port.total();
    const fileTotal = port.fileTotal();
    const selection = port.selection;
    const previous = selection.selectedId();
    const companions = selection.fullCompanions() ?? snapshotCompanions(before);
    const requested = new Set(ids);
    if (before.some((item) => requested.has(item.id) && !canTrash(item))) {
      port.error('所选照片中含有网络位置的文件，已保留全部原片。');
      return;
    }
    const next = afterRemoval(
      before.map((asset) => asset.id),
      previous,
      requested,
    );
    const scrollTo = (id?: string) => {
      if (id)
        queueMicrotask(() => {
          if (port.active() && current() && selection.selectedId() === id) port.focus(id);
        });
    };
    const refresh = async () => {
      if (options.library_id !== port.list().library_id) return;
      try {
        await Promise.all([port.reload(), port.refreshFolders()]);
      } catch (error) {
        port.error(`无法刷新图片库。${errorMessage(error)}`);
      }
    };
    const focusBack = (restored: string[]) => {
      if (!current() || !restored.length || selection.picked().size) return;
      if (selection.selectedId() && selection.selectedId() !== next) return;
      const visible = new Set(port.items().map((asset) => asset.id));
      const back = new Set(restored.filter((id) => visible.has(id)));
      const target = previous && back.has(previous) ? previous : back.values().next().value;
      if (!target) return;
      selection.reset(target);
      if (back.size > 1) selection.setPicked(back);
      scrollTo(target);
    };

    port.clear();
    port.history.dismiss();
    port.cancelRead();
    batch(() => {
      port.setBusy(
        permanent
          ? `正在永久删除（${ids.length} 张）…`
          : `正在移到废纸篓（${ids.length} 张）…`,
      );
      port.setItems(before.filter((item) => !requested.has(item.id)));
      port.setTotal(Math.max(0, total - requested.size));
      port.setFileTotal(undefined);
      selection.reset(next);
    });
    scrollTo(next);

    const finish = permanent ? undefined : reserveTrashUndo(port.history, ids);
    const writing = (async () => {
      let result: TrashResult;
      try {
        await port.beforeWrite();
        result = await trashPhotos(ids, { companions }, { permanent });
      } catch (error) {
        result = { trashed: [], failed: ids.map((id) => ({ id, message: errorMessage(error) })) };
      } finally {
        port.setBusy('');
      }
      if (!permanent && result.trashed.length === 0 && isRemovableTrashError(result) && port.confirmPermanent) {
        finish?.();
        if (current()) {
          batch(() => {
            port.setItems(before);
            port.setTotal(total);
            port.setFileTotal(fileTotal);
          });
          focusBack(ids);
        }
        const meta = describeSelection(ids, companions);
        port.confirmPermanent({
          ids,
          fileCount: meta.fileCount,
          paired: meta.paired,
          locationHint: meta.locationHint,
          confirm: () => runTrash(ids, true),
        });
        return;
      }
      const summary = trashSummary(result, permanent);
      if (summary.error) port.error(summary.error);
      else if (permanent && summary.notice) port.notice?.(summary.notice);
      finish?.(result, async (restored) => {
        await refresh();
        focusBack(restored);
      });
      if (current() && result.failed.length) {
        const gone = new Set(result.trashed);
        batch(() => {
          port.setItems(before.filter((item) => !gone.has(item.id)));
          port.setTotal(total - ids.filter((id) => gone.has(id)).length);
          port.setFileTotal(
            fileTotal === undefined ? undefined : Math.max(0, fileTotal - gone.size),
          );
        });
        focusBack(result.failed.map((item) => item.id));
      }
      await refresh();
    })();
    await writing;
  }

  async function trashSelection(ids = port.ids()) {
    if (!ids.length || port.busy()) return;
    if (!canTrash()) {
      port.error('网络位置的照片不能移到本机废纸篓。可按 X 标记淘汰。');
      return;
    }
    const lib = port.library();
    if (lib?.removable && port.confirmPermanent) {
      const before = port.items().slice();
      const companions = port.selection.fullCompanions() ?? snapshotCompanions(before);
      const requested = new Set(ids);
      if (before.some((item) => requested.has(item.id) && !canTrash(item))) {
        port.error('所选照片中含有网络位置的文件，已保留全部原片。');
        return;
      }
      const meta = describeSelection(ids, companions);
      port.confirmPermanent({
        ids: [...ids],
        fileCount: meta.fileCount,
        paired: meta.paired,
        locationHint: meta.locationHint,
        confirm: () => runTrash([...ids], true),
      });
      return;
    }
    await runTrash(ids, false);
  }
  return { canTrash, trashSelection };
}
