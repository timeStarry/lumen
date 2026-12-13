import { imageRequestKey, type Asset } from '../model';

/** The same file ID may be rebound or switched to cache-only access. Neither
 * its detached pixels nor an active protocol request may cross those boundaries. */
export function thumbnailIdentity(asset: Asset, cachedOnly: boolean) {
  const origin = JSON.stringify([asset.library_id, asset.id, asset.path, asset.source_key]);
  const revision = asset.source_revision || 0;
  const identity = `${origin}:${revision}:${cachedOnly ? 'cached' : 'render'}:${imageRequestKey(asset)}`;
  return { origin, identity };
}

/** A decoded larger grid thumbnail can serve a smaller cell or overview. The
 * identity prefix includes the binding, revision and cache-only permission. */
export function thumbnailCovers(loaded: string, requested: string) {
  if (loaded === requested) return true;
  const split = requested.lastIndexOf(':');
  if (
    split < 0 ||
    split !== loaded.lastIndexOf(':') ||
    !loaded.startsWith(requested.slice(0, split + 1))
  )
    return false;
  const have = loaded.slice(split + 1);
  const need = requested.slice(split + 1);
  return (
    (need === 't256' && (have === 't512' || have === 't1024')) ||
    (need === 't512' && have === 't1024')
  );
}

export type LoadingThumbnail = {
  key: string;
  image: HTMLImageElement;
  request: Promise<HTMLImageElement>;
  owner?: (decoded?: HTMLImageElement) => void;
};

/** A slow decode can outlive many virtual rows. Retain only the current owner
 * instead of appending another closure over a now off-screen cell every time. */
export function watchThumbnail(
  layer: LoadingThumbnail,
  owner: NonNullable<LoadingThumbnail['owner']>,
) {
  if (!layer.owner) {
    const settle = (decoded?: HTMLImageElement) => {
      const current = layer.owner;
      layer.owner = undefined;
      current?.(decoded);
    };
    void layer.request.then(settle, () => settle());
  }
  layer.owner = owner;
}

/**
 * Recently unmounted thumbnails can be shown again without a second decode or an IPC.
 * A cell can take ownership of a detached node once. Never move a live image between
 * two views or use a cached crop for a different edit revision.
 */
type SavedThumbnail = { key: string; image: HTMLImageElement; pixels: number };
export function createThumbnailPool(maxPixels = 8 * 1024 * 1024, maxImages = 96) {
  let pixels = 0;
  const cache = new Map<string, SavedThumbnail>();
  const detached = new Map<string, LoadingThumbnail>();

  function remove(identity: string) {
    const entry = cache.get(identity);
    if (entry) {
      pixels -= entry.pixels;
      cache.delete(identity);
    }
    return entry;
  }

  function release(identity: string, key: string, image: HTMLImageElement) {
    const size = image.naturalWidth * image.naturalHeight;
    if (!image.complete || !size || size > maxPixels || maxImages < 1) return;
    const previous = cache.get(identity);
    if (
      previous &&
      !previous.image.isConnected &&
      previous.key !== key &&
      thumbnailCovers(previous.key, key)
    )
      return;
    remove(identity);
    while (cache.size && (pixels + size > maxPixels || cache.size >= maxImages)) {
      remove(cache.keys().next().value!);
    }
    pixels += size;
    cache.set(identity, { key, image, pixels: size });
  }

  function take(identity: string, requiredKey?: string) {
    const candidate = cache.get(identity);
    if (!candidate || (requiredKey && !thumbnailCovers(candidate.key, requiredKey))) return;
    remove(identity);
    if (
      !candidate.image.isConnected &&
      candidate.image.complete &&
      candidate.image.naturalWidth > 0
    ) {
      candidate.image.classList.remove('nl-reveal');
      return candidate;
    }
  }

  /** A virtualized row went away after dispatch. Its original scheduler slot
   * remains occupied until decode settles, even when a new row adopts it. */
  function park(identity: string, layer: LoadingThumbnail) {
    if (maxImages < 1 || maxPixels < 1) return;
    detached.delete(layer.key);
    if (detached.size >= maxImages) detached.delete(detached.keys().next().value!);
    detached.set(layer.key, layer);
    watchThumbnail(layer, (decoded) => {
      if (detached.get(layer.key) !== layer) return;
      detached.delete(layer.key);
      if (decoded && !decoded.isConnected) release(identity, layer.key, decoded);
    });
  }

  function resume(key: string) {
    const layer = detached.get(key);
    if (!layer || layer.image.isConnected) return;
    detached.delete(key);
    return layer;
  }

  return { take, release, park, resume };
}

export const thumbnailPool = createThumbnailPool();
