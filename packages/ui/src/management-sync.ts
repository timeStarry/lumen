import type { Asset, AssetListOptions } from './model';

export type AssetChange = 'rating' | 'flag' | 'color_label' | 'keywords' | 'crop' | 'edit' | 'metadata' | 'refresh';
export interface AssetUpdated {
  id: string;
  revision?: number;
  change?: AssetChange;
  asset?: Asset;
}

/** Older viewers and browser callbacks can be classified without reloading the library. */
export function changedAssetFields(
  previous: Asset | undefined,
  next: Asset,
): AssetChange | undefined {
  if (!previous) return undefined;
  if (
    previous.preview_revision !== next.preview_revision ||
    previous.path !== next.path ||
    previous.size !== next.size ||
    previous.modified_at !== next.modified_at ||
    previous.width !== next.width ||
    previous.height !== next.height ||
    previous.availability !== next.availability
  )
    return 'refresh';
  if (JSON.stringify(previous.edit || null) !== JSON.stringify(next.edit || null)) return 'edit';
  if (JSON.stringify(previous.crop || null) !== JSON.stringify(next.crop || null)) return 'crop';
  if (
    previous.created_at !== next.created_at ||
    previous.captured_at !== next.captured_at ||
    previous.capture_status !== next.capture_status ||
    JSON.stringify(previous.metadata) !== JSON.stringify(next.metadata)
  )
    return 'metadata';
  if (JSON.stringify(previous.keywords || []) !== JSON.stringify(next.keywords || []))
    return 'keywords';
  if (previous.rating !== next.rating) return 'rating';
  if ((previous.flag || 'none') !== (next.flag || 'none')) return 'flag';
  if ((previous.color_label || 'none') !== (next.color_label || 'none')) return 'color_label';
  return undefined;
}

/** Only changes that can affect membership, representation or ordering need an index query. */
export function needsCatalogReconcile(
  options: AssetListOptions,
  change: AssetChange | undefined,
  previous: Asset | undefined,
  next: Asset,
): boolean {
  if (!change || (options.library_id && next.library_id !== options.library_id)) return false;
  // Several notifications for one asset may collapse to a single full row.
  // A later flag change must not hide an earlier sort or filter change.
  const rating = change === 'rating' || (previous && previous.rating !== next.rating);
  const flag = change === 'flag' || (previous && (previous.flag ?? 'none') !== (next.flag ?? 'none'));
  const label = change === 'color_label' ||
    (previous && (previous.color_label ?? 'none') !== (next.color_label ?? 'none'));
  const keywords = change === 'keywords' ||
    (previous && JSON.stringify(previous.keywords || []) !== JSON.stringify(next.keywords || []));
  if (options.review_state && (rating || flag)) return true;
  if (options.collection_id && (rating || flag || label || keywords)) return true;
  if (rating && (options.rating || options.rating_max !== undefined || options.sort_by === 'rating')) return true;
  if (flag && options.flag && options.flag !== 'any') return true;
  if (label && options.color_label && options.color_label !== 'any') return true;
  if (keywords && (options.keyword || options.query)) return true;
  if (!previous) return !['rating', 'flag', 'color_label', 'keywords'].includes(change);
  if (previous.variants?.length || next.variants?.length) {
    const before = Boolean(previous.has_edits || previous.edit || previous.crop);
    const after = Boolean(next.has_edits || next.edit || next.crop);
    if (before !== after) return true;
  }
  if ((options.captured_from || options.captured_to) && previous.captured_at !== next.captured_at)
    return true;
  if ((options.camera || options.lens) && JSON.stringify(previous.metadata) !== JSON.stringify(next.metadata))
    return true;
  if (options.query && JSON.stringify(previous.metadata) !== JSON.stringify(next.metadata))
    return true;
  if (
    previous.filename !== next.filename ||
    previous.kind !== next.kind ||
    previous.extension !== next.extension
  )
    return true;
  const field = options.sort_by || 'captured_at';
  return previous[field] !== next[field];
}

/** Coalesce bursts while retaining a pixel change followed by a rating change. */
export function mergePendingUpdate(
  previous: AssetUpdated | undefined,
  next: AssetUpdated,
): AssetUpdated {
  if (!previous) return next;
  const priority = (change?: AssetChange) =>
    change === 'refresh'
      ? 4
      : change === 'crop' || change === 'edit'
        ? 3
        : change === 'metadata' || change === 'keywords'
          ? 2
          : change === 'rating' || change === 'flag' || change === 'color_label'
            ? 1
            : 0;
  return {
    ...next,
    // A bare event requires a fresh read; an older attached object must not hide it.
    asset: next.asset,
    revision: next.revision ?? previous.revision,
    change: priority(previous.change) > priority(next.change) ? previous.change : next.change,
  };
}
