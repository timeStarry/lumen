import type { createSelection } from '../selection';
import type { Asset, AssetIdsResult, AssetListOptions, AssetListResult } from '../model';
import type { GridAnchor } from './grid-anchor';

type Selection = ReturnType<typeof createSelection>;

/** A different member can represent a RAW + JPEG pair after editing or resetting it. */
export function remapSelection(selection: Selection, items: Asset[], valid?: Set<string>) {
  const present = valid ?? new Set(items.map((item) => item.id));
  const reps = new Map<string, string>();
  for (const item of items) {
    for (const variant of item.variants ?? [])
      if (variant.id !== item.id) reps.set(variant.id, item.id);
  }
  const nextId = (id: string) => (present.has(id) ? id : (reps.get(id) ?? id));
  if (reps.size) {
    const picked = selection.picked();
    if ([...picked].some((id) => nextId(id) !== id))
      selection.setPicked(new Set([...picked].map(nextId)));
    const focus = selection.selectedId();
    if (focus) selection.setSelectedId(nextId(focus));
    const anchor = selection.getAnchor();
    if (anchor) selection.setAnchor(nextId(anchor));
  }
  selection.pruneTo(present);
}

export type LocatedPhoto = GridAnchor & { id: string };

export type GridTarget = LocatedPhoto | { edge: 'start' | 'end'; total: number };

export const PAGE = 200;

/** Center a page on the resumed row without reading the whole prefix.
 * Try the saved offset first. Only a changed index needs an ID lookup. */
export async function resumePage(
  query: AssetListOptions,
  target: GridTarget,
  read: (options: AssetListOptions) => Promise<AssetListResult>,
  ids: (options: AssetListOptions) => Promise<AssetIdsResult>,
  current: () => boolean,
) {
  const fetch = (offset: number) => read({ ...query, offset, limit: PAGE });
  if ('edge' in target) {
    const end = target.edge === 'end';
    let offset = end ? Math.max(0, target.total - PAGE) : 0;
    let page = await fetch(offset);
    if (!current()) return;
    if (end && page.total !== target.total) {
      offset = Math.max(0, page.total - PAGE);
      page = await fetch(offset);
      if (!current()) return;
    }
    const i = end ? page.items.length - 1 : 0;
    const item = page.items[i];
    const anchor = item && { id: item.id, index: offset + i, inset: 0 };
    return { offset, page, anchor };
  }
  const has = (page: AssetListResult) =>
    page.items.some(
      (item) => item.id === target.id || item.variants?.some((other) => other.id === target.id),
    );
  const before = (index: number) => Math.max(0, index - PAGE / 2);
  let offset = before(target.index);
  let page = await fetch(offset);
  if (!current()) return;
  if (!has(page) && page.total > page.items.length) {
    let index = -1;
    try {
      const order = await ids(query);
      if (!current()) return;
      index = order.ids.findIndex((id) => id === target.id || order.companions?.[id] === target.id);
    } catch {
      // Optional recovery. The ordinary first page is usable even if lookup failed.
    }
    if (!current()) return;
    if (index >= 0 && before(index) !== offset) {
      offset = before(index);
      page = await fetch(offset);
      if (!current()) return;
    }
  }
  if (!has(page) && offset) {
    offset = 0;
    page = await fetch(0);
    if (!current()) return;
  }
  return { offset, page, anchor: has(page) ? target : undefined };
}
