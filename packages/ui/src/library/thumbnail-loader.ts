import { createEffect, createSignal, onCleanup, onMount } from 'solid-js';
import { schedulePreview } from '../api';
import { abortError, isQueueAbort, untilAborted } from '../concurrency';
import type { Asset } from '../model';
import { networkAsset } from '../network-path';
import { loadImage, thumbnailUrl, type PreviewTier } from '../preview-url';
import { rememberDecodedPreview } from '../decoded-thumbnail';
import {
  thumbnailCovers,
  thumbnailIdentity,
  thumbnailPool,
  watchThumbnail,
  type LoadingThumbnail,
} from './thumbnail-pool';

const visibilityTargets = new Map<Element, (visible: boolean) => void>();
let visibilityObserver: IntersectionObserver | undefined;
/**
 * One observer for every grid cell: all entries of a scroll arrive in a single callback, so
 * every cell that left the viewport cancels its queued or in-flight load before a freed lane
 * slot can be handed to another stale cell.
 */
function observeVisibility(element: Element, onChange: (visible: boolean) => void) {
  visibilityObserver ??= new IntersectionObserver(
    (entries) => {
      for (const entry of entries) visibilityTargets.get(entry.target)?.(entry.isIntersecting);
    },
    { rootMargin: '200px' },
  );
  const observer = visibilityObserver;
  visibilityTargets.set(element, onChange);
  observer.observe(element);
  return () => {
    visibilityTargets.delete(element);
    observer.unobserve(element);
  };
}

export function createThumbnailLoader(
  props: { asset: Asset; tier: PreviewTier; tile?: boolean; cachedOnly?: boolean },
  element: () => HTMLButtonElement,
) {
  const [visible, setVisible] = createSignal(false);
  /**
   * Each layer's <img> is its own loader: it joins the DOM hidden (still fetching and decoding)
   * when the scheduler grants a slot and is revealed in place, so every image is requested once.
   */
  type Layer = Pick<LoadingThumbnail, 'key' | 'image'>;
  const [layers, setLayers] = createSignal<Layer[]>([]);
  const [shown, setShown] = createSignal(false);
  const [previewLoading, setPreviewLoading] = createSignal(false);
  const [failedPreview, setFailedPreview] = createSignal(false);
  // Requests that were detached by an abort but have not settled yet, so re-entering the
  // viewport adopts them instead of issuing the same URL again.
  const inflight = new Map<string, LoadingThumbnail>();
  let loadedKey = '';
  let displayedKey = '';
  let displayedOrigin = '';
  let displayedCachedOnly = false;
  let disposed = false;
  let pending: { key: string; controller: AbortController } | undefined;
  const dropLayer = (layer: Layer) => setLayers((list) => list.filter((item) => item !== layer));
  function attach(identity: string, layer: LoadingThumbnail) {
    const { key } = layer;
    inflight.set(key, layer);
    setLayers((list) => [...list, layer]);
    const settled = (decoded?: HTMLImageElement) => {
      if (inflight.get(key) !== layer) return;
      inflight.delete(key);
      if (loadedKey === key || (pending?.key === key && !pending.controller.signal.aborted)) return;
      dropLayer(layer);
      // The cell may still be mounted in the grid's overscan area after an abort.
      if (decoded && props.tile && displayedKey === identity)
        thumbnailPool.release(identity, key, decoded);
    };
    watchThumbnail(layer, settled);
  }
  function startLayer(identity: string, key: string, url: string) {
    const image = document.createElement('img');
    image.alt = '';
    image.style.visibility = 'hidden';
    const request = loadImage(url, image);
    attach(identity, { key, image, request });
    return request;
  }
  function reveal(image: HTMLImageElement) {
    image.style.visibility = '';
    rememberDecodedPreview(props.asset, image.src, image.naturalWidth, image.naturalHeight);
  }
  function syncPreview() {
    if (disposed) return;
    const cachedOnly = !!props.cachedOnly;
    const { origin, identity: assetKey } = thumbnailIdentity(props.asset, cachedOnly);
    // Keep the last decoded revision until its replacement is ready. Never carry
    // a preview across photo identities or claim a stale revision in the pool.
    const key = `${assetKey}:${props.tier}`;
    if (displayedKey !== assetKey) {
      displayedKey = assetKey;
      setFailedPreview(false);
      // Expanding permissions may keep the existing local placeholder. Revoking
      // permission or rebinding a file cannot adopt a live render or its result.
      if (displayedOrigin !== origin || (cachedOnly && !displayedCachedOnly)) {
        displayedOrigin = origin;
        loadedKey = '';
        inflight.clear();
        setLayers([]);
        setShown(false);
      }
      displayedCachedOnly = cachedOnly;
    }
    if (!visible()) {
      pending?.controller.abort();
      return;
    }
    if (props.tile && !thumbnailCovers(loadedKey, key)) {
      const cached = thumbnailPool.take(assetKey, loadedKey ? key : undefined);
      if (cached) {
        loadedKey = cached.key;
        reveal(cached.image);
        setLayers([cached]);
        setShown(true);
      }
    }
    if (thumbnailCovers(loadedKey, key)) {
      pending?.controller.abort();
      setFailedPreview(false);
      return;
    }
    if (pending?.key === key) return;
    pending?.controller.abort();
    const current = { key, controller: new AbortController() };
    pending = current;
    setPreviewLoading(true);
    setFailedPreview(false);
    let cancelled = false;
    const asset = {
      id: props.asset.id,
      preview_revision: props.asset.preview_revision,
      source_revision: props.asset.source_revision,
    };
    const tier = props.tier;
    const adopted = inflight.get(key) ?? (props.tile ? thumbnailPool.resume(key) : undefined);
    if (adopted) {
      if (!inflight.has(key)) attach(assetKey, adopted);
      else setLayers((list) => (list.includes(adopted) ? list : [...list, adopted]));
    }
    const request = adopted
      ? untilAborted(adopted.request, current.controller.signal)
      : schedulePreview(
          async () => {
            const url = await thumbnailUrl(asset, tier, cachedOnly);
            if (current.controller.signal.aborted || disposed) throw abortError();
            return startLayer(assetKey, key, url);
          },
          {
            source: networkAsset(props.asset) ? 'remote' : 'local',
            priority: 'thumbnail',
            signal: current.controller.signal,
            rejectInFlightOnAbort: true,
          },
        );
    void request
      .then((image) => {
        if (
          disposed ||
          pending !== current ||
          current.controller.signal.aborted ||
          displayedKey !== assetKey ||
          props.tier !== tier
        )
          return;
        const layer = layers().find((item) => item.image === image);
        if (!layer) return;
        loadedKey = key;
        reveal(image);
        // First reveal of this photo fades in; a sharper tier replacing it does not.
        if (!shown()) image.classList.add('nl-reveal');
        setLayers([layer]);
        setShown(true);
      })
      .catch((error) => {
        cancelled = isQueueAbort(error);
        if (!cancelled && !disposed && pending === current) setFailedPreview(true);
      })
      .finally(() => {
        if (disposed || pending !== current) return;
        pending = undefined;
        setPreviewLoading(false);
        // Drop a failed or detached-and-settled layer that will not be shown.
        if (loadedKey !== key)
          for (const layer of layers())
            if (layer.key === key && inflight.get(key) !== layer) dropLayer(layer);
        // An item can re-enter the viewport before cancellation has settled.
        if ((cancelled || current.controller.signal.aborted) && visible()) syncPreview();
      });
  }
  createEffect(syncPreview);
  onCleanup(() => {
    disposed = true;
    pending?.controller.abort();
    if (props.tile) {
      for (const layer of inflight.values())
        if (layer.key.startsWith(`${displayedKey}:`)) thumbnailPool.park(displayedKey, layer);
    }
    inflight.clear();
    if (props.tile && loadedKey.startsWith(`${displayedKey}:`)) {
      const layer = layers().find((candidate) => candidate.key === loadedKey);
      if (layer) thumbnailPool.release(displayedKey, loadedKey, layer.image);
    }
  });
  onMount(() => {
    onCleanup(observeVisibility(element(), setVisible));
  });
  return { layers, shown, previewLoading, failedPreview };
}
