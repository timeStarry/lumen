import { convertFileSrc, invoke, isTauri } from '@tauri-apps/api/core';
import { TIER_PIXELS, type Asset, type PreviewTier } from './model';

export { TIER_PIXELS, type PreviewTier };
const autoTiers: PreviewTier[] = ['t256', 't512', 't1024', 'p2560'];

/** Smallest automatic tier whose long side covers the displayed device pixels (`full` is explicit 1:1 only). */
export function previewTier(cssPixels: number, devicePixelRatio: number): PreviewTier {
  const needed = Math.ceil(cssPixels * (devicePixelRatio || 1));
  return autoTiers.find((tier) => TIER_PIXELS[tier] >= needed) ?? 'p2560';
}
/** Grid cells never ask for the viewer tier, even at the largest slider size on high-DPI screens. */
export function gridTier(thumbSize: number, devicePixelRatio: number): PreviewTier {
  const tier = previewTier(thumbSize, devicePixelRatio);
  return tier === 'p2560' ? 't1024' : tier;
}
/**
 * Desktop: a `neb` protocol URL carrying everything in the path (`convertFileSrc` encodes `?`).
 * Browser demo: a cached `blob:` URL, produced asynchronously.
 */
export function previewUrl(
  asset: Pick<Asset, 'id' | 'preview_revision' | 'source_revision'>,
  tier: PreviewTier,
  uncropped = false,
  preferRaw = false,
  superResScale: 1 | 2 | 4 = 1,
  maxEdge?: number,
): string | Promise<string> {
  const revision = uncropped ? asset.source_revision || 0 : asset.preview_revision || 0;
  if (!isTauri())
    return import('./demo').then(({ demoPreviewUrl }) =>
      demoPreviewUrl(asset.id, tier, uncropped, revision, preferRaw, superResScale));
  const rawSeg = preferRaw ? '/raw' : '';
  const srSeg = uncropped && (superResScale === 2 || superResScale === 4) ? `/sr${superResScale}` : '';
  const maxSeg =
    uncropped && srSeg && maxEdge && maxEdge >= 256
      ? `/max${Math.min(16384, Math.round(maxEdge))}`
      : '';
  return convertFileSrc(
    `${asset.id}/${tier}/${uncropped ? 1 : 0}/${revision}${rawSeg}${srSeg}${maxSeg}`,
    'neb',
  );
}
/** A separate native route has no path to remote reads or original decoding. */
export function thumbnailUrl(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
  tier: PreviewTier,
  cachedOnly: boolean,
): string | Promise<string> {
  if (!cachedOnly || !isTauri()) return previewUrl(asset, tier);
  return convertFileSrc(`${asset.id}/${tier}/0/${asset.preview_revision || 0}/cached`, 'neb');
}

let cachedMediaBase: Promise<string | null> | undefined;

function resolveDesktopMediaBase(): Promise<string | null> {
  if (!cachedMediaBase) {
    cachedMediaBase = invoke<string | null>('media_stream_base').catch(() => null);
  }
  return cachedMediaBase;
}

/** Reset cached loopback media server base (for unit tests). */
export function resetMediaBaseCache(): void {
  cachedMediaBase = undefined;
}

/**
 * Desktop: capability-protected loopback HTTP byte-range stream (`http://127.0.0.1:<port>/media/<token>/<id>/<rev>`)
 * so macOS `AVPlayer` and Windows `WebView2` seek trailing `moov` atoms and stream in 64 KiB chunks natively,
 * falling back to `neb://localhost/media/<id>/<rev>` if the loopback server is unavailable.
 * Browser demo: object URL for the local File blob.
 */
export function mediaUrl(asset: Pick<Asset, 'id' | 'preview_revision'>): string | Promise<string> {
  const revision = asset.preview_revision || 0;
  if (!isTauri()) return import('./demo').then(({ demoMediaUrl }) => demoMediaUrl(asset.id));
  return resolveDesktopMediaBase().then((base) =>
    base
      ? `${base}/${encodeURIComponent(asset.id)}/${revision}`
      : convertFileSrc(`media/${asset.id}/${revision}`, 'neb'),
  );
}
/**
 * Desktop `neb://` / `http://neb.localhost` previews live on a distinct origin from `http://tauri.localhost`.
 * Requesting them with `crossOrigin="anonymous"` everywhere ensures one consistent HTTP cache partition
 * and prevents WebGL2 (`texImage2D`) and Canvas2D (`getImageData`) security tainting.
 */
export function previewCrossOrigin(url: string | undefined): 'anonymous' | undefined {
  return url && /^(https?:\/\/neb\.localhost\b|neb:\/\/)/i.test(url) ? 'anonymous' : undefined;
}
/**
 * Fetches and decodes an image into the element that will be displayed, so each image costs
 * one request and one decode. Settles only when the request does (load+decode or error):
 * `src` is never cleared, because that would hide a backend render that keeps running.
 * Callers that stop caring detach through the scheduler's `rejectInFlightOnAbort`.
 */
export function loadImage(
  url: string,
  image: HTMLImageElement = new Image(),
): Promise<HTMLImageElement> {
  const cors = previewCrossOrigin(url);
  if (cors) image.crossOrigin = cors;
  image.decoding = 'async';
  image.src = url;
  return image.decode().then(
    () => image,
    () => {
      throw new Error('E_PREVIEW_LOAD: 预览图像载入失败');
    },
  );
}
/**
 * Calls `onChange` whenever the device pixel ratio changes (zoom, moving between monitors).
 * A `resolution` query matches one ratio only, so it is re-registered after every change.
 */
export function watchDevicePixelRatio(
  onChange: (devicePixelRatio: number) => void,
  win: Pick<Window, 'devicePixelRatio' | 'matchMedia'> = window,
): () => void {
  let query: MediaQueryList | undefined;
  const listen = () => {
    query?.removeEventListener('change', update);
    query = win.matchMedia(`(resolution: ${win.devicePixelRatio || 1}dppx)`);
    query.addEventListener('change', update);
  };
  function update() {
    onChange(win.devicePixelRatio || 1);
    listen();
  }
  listen();
  return () => query?.removeEventListener('change', update);
}
