import { batch, createMemo } from 'solid-js';
import type { Asset } from '../model';
import type { MarkUpdate } from './marks';

/** Keep changes only while older list or detail reads are still in flight.
 * Every reader owns a separate overlay, so a later read never sees pre-read fields. */
export function createCatalogUpdates() {
  type Update = Partial<Asset> & { id: string };
  const readers = new Set<Map<string, Update>>();

  function capture() {
    const changes = new Map<string, Update>();
    readers.add(changes);
    return {
      apply(item: Asset): Asset {
        const update = changes.get(item.id);
        return update ? { ...item, ...update, variants: update.variants ?? item.variants } : item;
      },
      release() {
        readers.delete(changes);
        changes.clear();
      },
    };
  }

  function record(update: Update) {
    for (const reader of readers) reader.set(update.id, { ...reader.get(update.id), ...update });
  }

  return {
    capture,
    record,
    delete: (id: string) => readers.forEach((reader) => reader.delete(id)),
    clear: () => readers.forEach((reader) => reader.clear()),
  };
}

export function createMarkPatcher(options: {
  items: () => Asset[];
  current: () => Asset | null | undefined;
  detail: (asset: Asset) => void;
  row: (index: number, update: MarkUpdate) => void;
  updates: ReturnType<typeof createCatalogUpdates>;
}) {
  const positions = createMemo(
    () => new Map(options.items().map((item, index) => [item.id, index])),
  );
  return (values: MarkUpdate[]) => {
    if (!values.length) return;
    batch(() => {
      const detail = options.current();
      const index = positions();
      for (const value of values) {
        const at = index.get(value.id);
        if (at !== undefined) options.row(at, value);
        if (detail?.id === value.id) options.detail({ ...detail, ...value });
        options.updates.record(value);
      }
    });
  };
}
