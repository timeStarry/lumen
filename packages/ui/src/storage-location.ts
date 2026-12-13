import type { StorageConfig } from './model';

type StorageLocation = Pick<StorageConfig, 'kind' | 'endpoint' | 'root' | 'bucket'>;

function normalizedEndpoint(value: string) {
  try {
    return new URL(value.trim()).href.replace(/\/+$/, '');
  } catch {
    return '';
  }
}

/** Match the server's location identity for immediate feedback. The server
 * enforces create_only / expected_id again under the registry lock. */
export function sameStorageLocation(a: StorageLocation, b: StorageLocation) {
  if (a.kind !== b.kind) return false;
  if (a.kind === 'local') return a.endpoint.trim() === b.endpoint;
  const endpoint = normalizedEndpoint(a.endpoint);
  if (!endpoint || endpoint !== normalizedEndpoint(b.endpoint)) return false;
  const root = (source: StorageLocation) => (source.root || '').trim().replace(/^\/+|\/+$/g, '');
  return root(a) === root(b) && (a.kind !== 's3' || a.bucket?.trim() === b.bucket);
}
