import { createSignal } from 'solid-js';
import type { AssetChange } from '../management-sync';
import type { Asset, Collection } from '../model';
import type { MarkRequest } from './marks';

export interface CollectionReader {
  library: () => string | undefined;
  execute: <T>(command: string, params: Record<string, unknown>) => Promise<T>;
}

type Keyword = { path: string; count: number };

/** Each list owns a generation. A read for A is stale even after A → B → A,
 * and a list started before a local receipt must never overwrite it. */
function createList<T>(port: CollectionReader, command: string) {
  const [items, setItems] = createSignal<T[]>([]);
  let serial = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let loading = false;

  function invalidate() {
    serial++;
    clearTimeout(timer);
    timer = undefined;
    loading = false;
  }

  async function refresh(id = port.library()) {
    if (!id) return;
    invalidate();
    const version = serial;
    loading = true;
    try {
      const result = await port.execute<T[]>(command, { library_id: id });
      if (version === serial && id === port.library() && Array.isArray(result)) setItems(result);
    } catch {
      // A missing optional list in an older service must not clear a known
      // collection or prevent the grid from opening.
    } finally {
      if (version === serial) loading = false;
    }
  }

  function schedule() {
    invalidate();
    timer = setTimeout(() => void refresh(), 180);
  }

  function reset() {
    invalidate();
    setItems([]);
  }

  return { items, setItems, refresh, schedule, reset, invalidate, loading: () => loading };
}

export function createCollectionLists(port: CollectionReader) {
  const collections = createList<Collection>(port, 'collection.list');
  const keywords = createList<Keyword>(port, 'library.keywords');

  function markChanged(request: MarkRequest, keyword = false) {
    if (keyword) keywords.schedule();
    const affected = collections.items().some((item) => {
      if (item.kind !== 'smart' || item.rule_error || !item.rules) return false;
      const rules = item.rules;
      return (
        (keyword && !!(rules.keyword || rules.query)) ||
        ((request.rating !== undefined || request.rating_delta !== undefined) &&
          (rules.rating !== undefined || rules.rating_max !== undefined)) ||
        (!!request.flag && !!rules.flag && rules.flag !== 'any') ||
        (!!request.color_label && !!rules.color_label && rules.color_label !== 'any')
      );
    });
    if (affected || collections.loading()) collections.schedule();
  }

  function assetChanged(previous: Asset | undefined, asset: Asset, change?: AssetChange) {
    if (!change || asset.library_id !== port.library()) return;
    const keyword =
      change === 'keywords' ||
      (previous
        ? JSON.stringify(previous.keywords ?? []) !== JSON.stringify(asset.keywords ?? [])
        : change === 'refresh' && !!asset.keywords);
    const fields: MarkRequest = {};
    if (change === 'rating' || (previous && previous.rating !== asset.rating))
      fields.rating = asset.rating;
    if (change === 'flag' || (previous && previous.flag !== asset.flag))
      fields.flag = asset.flag ?? 'none';
    if (change === 'color_label' || (previous && previous.color_label !== asset.color_label))
      fields.color_label = asset.color_label ?? 'none';
    if (keyword || Object.keys(fields).length) markChanged(fields, keyword);
  }

  function upsert(item: Collection) {
    collections.invalidate();
    collections.setItems((list) =>
      list.some((each) => each.id === item.id)
        ? list.map((each) => (each.id === item.id ? item : each))
        : [...list, item],
    );
    // Reconcile other rows too, including any earlier edit that completed late.
    collections.schedule();
  }

  function drop(id: string) {
    collections.invalidate();
    collections.setItems((list) => list.filter((each) => each.id !== id));
    collections.schedule();
  }

  return {
    collections: collections.items,
    keywords: keywords.items,
    refreshCollections: collections.refresh,
    refreshKeywords: keywords.refresh,
    markChanged,
    assetChanged,
    upsert,
    drop,
    membershipChanged() {
      if (collections.items().length || collections.loading()) collections.schedule();
      keywords.schedule();
    },
    reset() {
      collections.reset();
      keywords.reset();
    },
  };
}
