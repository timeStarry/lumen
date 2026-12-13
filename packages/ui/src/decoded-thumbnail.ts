import type { Asset } from './model';

interface DecodedPreviewEntry {
  url: string;
  width?: number;
  height?: number;
}

/**
 * URLs and intrinsic aspect ratios of previews this window has already decoded (grid thumbnails,
 * prefetched viewer tiers), by asset and revision.
 */
const decodedThumbnails = new Map<string, DecodedPreviewEntry>();
const thumbnailKey = (asset: Pick<Asset, 'id' | 'preview_revision'>) =>
  `${asset.id}:${asset.preview_revision || 0}`;
export function rememberDecodedPreview(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
  url: string,
  width?: number,
  height?: number,
) {
  const key = thumbnailKey(asset);
  const previous = decodedThumbnails.get(key);
  decodedThumbnails.delete(key);
  decodedThumbnails.set(key, {
    url,
    width: width && width > 0 ? width : previous?.width,
    height: height && height > 0 ? height : previous?.height,
  });
  if (decodedThumbnails.size > 1000)
    decodedThumbnails.delete(decodedThumbnails.keys().next().value!);
}
export function decodedThumbnail(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
): string | undefined {
  return decodedThumbnails.get(thumbnailKey(asset))?.url;
}
export function decodedThumbnailDims(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
): { width: number; height: number } | undefined {
  const entry = decodedThumbnails.get(thumbnailKey(asset));
  return entry?.width && entry?.height ? { width: entry.width, height: entry.height } : undefined;
}
