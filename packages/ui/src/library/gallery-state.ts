import { createEffect, createMemo, createSignal, onCleanup } from 'solid-js';
import { buildBurstStacks } from '../burst-stacks';
import { createSelection } from '../selection';
import { snapshotCompanions } from './trash-review';
import type { Asset, AssetIdsResult, AssetListOptions } from '../model';
import { errorMessage } from '../model';

/** Derive selection, order and lookup tables once per change, never per tile. */
export function createGalleryState(
  assets: () => Asset[],
  expandedStacks: () => ReadonlySet<string>,
  collapse: () => boolean,
) {
  const cards = createMemo(() => buildBurstStacks(assets(), expandedStacks(), collapse()));
  const displayAssets = createMemo(() => cards().map((entry) => entry.asset));
  const order = createMemo(() => displayAssets().map((asset) => asset.id));
  const positions = createMemo(() => new Map(order().map((id, index) => [id, index])));
  const indexOf = (id?: string) => (id ? (positions().get(id) ?? -1) : -1);
  const burstByAssetId = createMemo(() => new Map(cards().map((entry) => [entry.asset.id, entry])));
  const byId = createMemo(() => new Map(assets().map((asset) => [asset.id, asset])));
  const selection = createSelection(order);
  const selectedIds = createMemo(selection.selectedIds);
  const selected = createMemo(() => byId().get(selection.selectedId() ?? ''));
  const sharedSelectionRating = createMemo(() => {
    const ids = selectedIds();
    if (ids.length < 2) return 0;
    const rating = byId().get(ids[0])?.rating;
    if (!rating) return 0;
    return ids.every((id) => byId().get(id)?.rating === rating) ? rating : 0;
  });
  return {
    selection,
    displayAssets,
    burstByAssetId,
    selectedIds,
    selected,
    indexOf,
    byId,
    sharedSelectionRating,
  };
}

/** A delayed asset.ids must never replace a newer click, filter, or workspace. */
export function createSelectAll(options: {
  selection: ReturnType<typeof createSelection>;
  list: () => AssetListOptions;
  assets: () => Asset[];
  active: () => boolean;
  total: () => number;
  fetch: (query: AssetListOptions) => Promise<AssetIdsResult>;
  notice: (message: string) => void;
  error: (message: string) => void;
}) {
  type Attempt = { picked: ReadonlySet<string>; valid: () => boolean; queued: (() => void)[] };
  const [attempt, setAttempt] = createSignal<Attempt>();
  const selection = options.selection;
  const pending = () => !!attempt()?.valid();

  function cancel() {
    if (pending()) selection.clearPicked();
    setAttempt(undefined);
  }
  createEffect(() => {
    const current = attempt();
    if (current && !current.valid()) {
      setAttempt(undefined);
      if (current.picked === selection.picked()) selection.clearPicked();
    }
  });
  onCleanup(() => setAttempt(undefined));

  // Marking shortcuts pressed immediately after Ctrl+A are replayed against the
  // confirmed snapshot. Never apply them to an arbitrary first page.
  function afterSelection(action: () => void) {
    const current = attempt();
    if (current?.valid()) current.queued.push(action);
    else action();
  }

  async function selectAll() {
    if (pending() || !options.active()) return;
    const query = options.list();
    const visible = options.assets();
    const loaded = visible.map((item) => item.id);
    const shown = snapshotCompanions(visible);
    selection.selectAll(loaded, shown);
    if (loaded.length === options.total()) {
      options.notice(`已全选 ${loaded.length.toLocaleString()} 张`);
      return;
    }
    const picked = selection.picked();
    const focus = selection.selectedId();
    const current: Attempt = {
      picked,
      queued: [],
      valid: () =>
        options.active() &&
        picked === selection.picked() &&
        focus === selection.selectedId() &&
        JSON.stringify(options.list()) === JSON.stringify(query),
    };
    setAttempt(current);
    try {
      const complete = await options.fetch(query);
      if (attempt() !== current || !current.valid()) return;
      if (
        !complete?.ids?.length ||
        complete.ids.length !== complete.total ||
        new Set(complete.ids).size !== complete.total
      )
        throw new Error('筛选结果已变化，请刷新后重试。');
      setAttempt(undefined);
      // A fresh index can contain a newly paired RAW that was never shown.
      // Preserve the membership already visible when Ctrl+A was pressed.
      const pairs = new Map(Object.entries(complete.companions ?? {}));
      for (const id of loaded) {
        const other = shown.get(id);
        if (other) pairs.set(id, other);
        else pairs.delete(id);
      }
      selection.selectAll(complete.ids, pairs);
      options.notice(`已全选 ${complete.ids.length.toLocaleString()} 张`);
      for (const action of current.queued) action();
    } catch (error) {
      if (attempt() === current && current.valid()) {
        cancel();
        options.error(`未能全选，没有执行批量操作。${errorMessage(error)}`);
      }
    } finally {
      if (attempt() === current) setAttempt(undefined);
    }
  }

  return { selectAll, pending, cancel, afterSelection };
}
