import type { Asset, Library, Volume } from './model';
import { isRemoteLibrary, volumeForPath } from './workspace';

/** SMB can use local filesystem semantics. Its scheduling and consent are still networked. */
export function isSharePath(path?: string): boolean {
  const normalized = path?.trim().replace(/\\/g, '/') ?? '';
  return normalized.startsWith('//') && !/^\/\/\?\/[a-z]:\//i.test(normalized);
}

export function networkPath(path?: string, volumes: readonly Volume[] = []): boolean {
  if (!path) return false;
  if (isSharePath(path)) return true;
  const normalized = path
    .trim()
    .replace(/\\/g, '/')
    .replace(/^\/\/\?\//, '');
  // Don't arm an automatic import through a possible mount boundary.
  if (normalized.split('/').includes('..')) return true;
  return volumeForPath(volumes, normalized)?.kind === 'network';
}

export function networkLibrary(
  library?: Pick<Library, 'source_kind' | 'root' | 'network_path'>,
): boolean {
  return !!library?.network_path || isRemoteLibrary(library) || isSharePath(library?.root);
}

/** File-backed shares use local codecs but need remote scheduling and cannot be trashed.
 * Native code always rechecks before any filesystem mutation. */
export function networkAsset(asset: Pick<Asset, 'source_key' | 'path' | 'network_path'>): boolean {
  return !!asset.network_path || !!asset.source_key || isSharePath(asset.path);
}
