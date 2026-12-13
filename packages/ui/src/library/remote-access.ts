import { createSignal, onCleanup } from 'solid-js';
import { errorMessage, type Library, type StorageCheck, type StorageConfig } from '../model';
import { networkLibrary } from '../network-path';

/** Restoring the last view is allowed to read SQLite and on-disk thumbnails.
 * Only opening a library deliberately should begin network preview requests. */
export function createRemoteAccess(
  current: () => Library | undefined,
  check: (id: string, revision?: string) => Promise<StorageCheck>,
  apply: (source: StorageConfig) => void,
  error: (message: string) => void,
) {
  const [allowed, setAllowed] = createSignal('');
  const [checking, setChecking] = createSignal<ReadonlySet<string>>(new Set());
  const pending = new Map<string, object>();
  const key = (library?: Library) =>
    library &&
    JSON.stringify([
      library.id,
      library.storage_id,
      library.root,
      library.network_path,
      library.source_endpoint,
      library.source_revision,
      library.source_prefix,
    ]);
  const cachedOnly = () => networkLibrary(current()) && key(current()) !== allowed();
  function allow(library = current()) {
    setAllowed(key(library) ?? '');
  }
  function invalidate(id: string) {
    pending.delete(id);
    setChecking(new Set(pending.keys()));
    if (current()?.storage_id === id) setAllowed('');
  }
  async function verify(source: StorageConfig) {
    const id = source.id;
    if (pending.has(id)) return;
    const token = {};
    pending.set(id, token);
    setChecking(new Set(pending.keys()));
    try {
      const result = await check(id, source.revision);
      if (pending.get(id) !== token) return;
      apply({
        ...source,
        availability: result.availability ?? (result.connected ? 'online' : 'error'),
        connected: result.connected,
        credential_status: result.credential_status,
      });
      if (!result.connected && result.error) error(`未能连接 ${source.name}。${result.error}`);
    } catch (cause) {
      if (pending.get(id) === token) error(`未能连接 ${source.name}。${errorMessage(cause)}`);
    } finally {
      if (pending.get(id) === token) {
        pending.delete(id);
        setChecking(new Set(pending.keys()));
      }
    }
  }
  onCleanup(() => pending.clear());
  return { cachedOnly, allow, verify, invalidate, checking };
}
