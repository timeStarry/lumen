import type { Asset } from '../model';

type ReviewPhoto = Pick<Asset, 'id' | 'variants' | 'size'>;

export type TrashScope =
  | { onlyRejected: true; members: ReadonlyMap<string, readonly string[]> }
  | { onlyRejected?: false; companions: ReadonlyMap<string, string> };

/** Only the other available member needs to be stored. An absent entry
 * explicitly means "this ID alone", even after a later scan finds a pair. */
export function snapshotCompanions(photos: readonly Pick<Asset, 'id' | 'variants'>[]) {
  const pairs = new Map<string, string>();
  for (const item of photos) {
    const other = item.variants?.find((variant) => variant.id !== item.id && !variant.missing);
    if (other) pairs.set(item.id, other.id);
  }
  return pairs;
}

export function trashMembers(scope: TrashScope, id: string) {
  if (scope.onlyRejected) return scope.members.get(id) ?? [];
  const companion = scope.companions.get(id);
  return companion ? [id, companion] : [id];
}

/** Freeze the actual file IDs shown by the review. A fresh pair index in
 * another window may contain more files than this window has shown. */
export function trashReview(photos: readonly ReviewPhoto[]) {
  const members = new Map<string, string[]>();
  const sizes = new Map<string, number | undefined>();
  for (const item of photos) {
    const group = new Set([item.id]);
    sizes.set(item.id, item.size);
    for (const other of item.variants ?? []) {
      if (other.id === item.id || other.missing) continue;
      group.add(other.id);
      if (!sizes.has(other.id) || other.size !== undefined) sizes.set(other.id, other.size);
    }
    members.set(item.id, [...group]);
  }
  let bytes = 0;
  let unknown = 0;
  for (const size of sizes.values()) {
    if (size != null && size > 0) bytes += size;
    else unknown++;
  }
  return {
    onlyRejected: true as const,
    ids: [...members.keys()],
    members,
    files: sizes.size,
    paired: [...members.values()].some((group) => group.length > 1),
    bytes,
    unknown,
    key: JSON.stringify([...members]),
  };
}

export type TrashReview = ReturnType<typeof trashReview>;
