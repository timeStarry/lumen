import { batch, createSignal, onCleanup } from 'solid-js';
import { chooseSave, desktop, execute } from './api';
import type { StorageConfig, StorageCheck, StorageEntry, WriteCheck } from './model';
import { safeStorageMessage } from './storage-error';
import { checkedConnection } from './workspace';

type Operation = { source: StorageConfig; kind: 'check' | 'write' | 'browse' | 'download' };
type Feedback = { source: StorageConfig; error?: string; notice?: string };
type DirectoryPage = { entries: StorageEntry[]; next_cursor: string | null };

/** Only event handlers start I/O. An operation belongs to the exact connection
 * snapshot that started it, including when a settings edit preserves its id. */
export function createStorageOperations(props: {
  sources: StorageConfig[];
  checkingIds?: ReadonlySet<string>;
  onUpdated: (source: StorageConfig) => void;
}) {
  const [operation, setOperation] = createSignal<Operation>();
  const [selected, setSelected] = createSignal<StorageConfig>();
  const [prefix, setPrefix] = createSignal('');
  const [entries, setEntries] = createSignal<StorageEntry[]>([]);
  const [cursor, setCursor] = createSignal<string | null>(null);
  const [listed, setListed] = createSignal(false);
  const [message, setMessage] = createSignal<Feedback>();
  const [leftovers, setLeftovers] = createSignal<{ name: string; path: string }[]>([]);
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });

  const live = (item: StorageConfig | undefined) =>
    item && props.sources.includes(item) ? item : undefined;
  const source = () => live(selected());
  const feedback = () => (live(message()?.source) ? message() : undefined);
  const pending = () => (live(operation()?.source) ? operation() : undefined);
  const busy = () => pending()?.kind;
  const current = (op: Operation) => !disposed && pending() === op;
  function start(item: StorageConfig, kind: Operation['kind']) {
    if (!desktop || disposed || !live(item) || busy() || props.checkingIds?.has(item.id)) return;
    const op: Operation = { source: item, kind };
    setOperation(op);
    setMessage(undefined);
    return op;
  }
  function finish(op: Operation) {
    if (!disposed && operation() === op) setOperation(undefined);
  }
  function update(op: Operation, patch: Partial<StorageConfig>) {
    if (!current(op)) return;
    const previous = op.source;
    op.source = { ...previous, ...patch };
    batch(() => {
      if (selected() === previous) setSelected(op.source);
      props.onUpdated(op.source);
    });
  }
  function closeDirectory() {
    if (busy() === 'browse' || busy() === 'download') setOperation(undefined);
    setSelected(undefined);
    setEntries([]);
    setCursor(null);
    setListed(false);
  }
  function notify(op: Operation, details: Omit<Feedback, 'source'>) {
    if (current(op)) setMessage({ source: op.source, ...details });
  }

  async function check(item: StorageConfig) {
    const op = start(item, 'check');
    if (!op) return;
    try {
      const result = await execute<StorageCheck>('storage.check', {
        id: item.id,
        expected_revision: item.revision,
      });
      if (!current(op)) return;
      if (result.id !== item.id) throw new Error('连接测试结果与当前设置不匹配，请重新测试。');
      const status = checkedConnection(result);
      update(op, {
        connected: result.connected,
        availability: result.availability ?? (result.connected ? 'online' : 'error'),
        credential_status: result.credential_status,
      });
      notify(
        op,
        status.ok
          ? { notice: `已连接「${item.name}」，可读取目录。未测试写入。` }
          : { error: safeStorageMessage(status.message) },
      );
    } catch (error) {
      update(op, { connected: false, availability: 'error' });
      notify(op, { error: safeStorageMessage(error) });
    } finally {
      finish(op);
    }
  }

  async function verifyWrite(item: StorageConfig) {
    const op = start(item, 'write');
    if (!op) return;
    try {
      // The explicit empty prefix scopes the test to this configured root.
      // Omitting it can let older services fall back to a linked library.
      const result = await execute<WriteCheck>('storage.write_check', {
        id: item.id,
        prefix: '',
        expected_revision: item.revision,
      });
      if (disposed) return;
      if (result.id !== item.id) throw new Error('写入验证结果与当前设置不匹配，请重新验证。');
      if (result.leftover) {
        const path = result.leftover;
        setLeftovers((old) => [...old, { name: item.name, path }]);
      }
      if (!current(op)) return;
      if (result.prefix) throw new Error('验证结果属于另一个目录，请重新验证根目录。');
      update(op, { write_capability: result.write_capability });
      if (result.write_capability === 'verified') {
        notify(op, { notice: `「${item.name}」根目录支持安全写入和同名保护。` });
      } else if (result.write_capability === 'unsupported') {
        notify(op, { error: '服务器无法保证同名保护，无法安全导入。请检查存储端设置后重新验证。' });
      } else {
        notify(op, {
          error: safeStorageMessage(
            result.error || '未能验证根目录写入。请检查连接和写入权限后重试。',
          ),
        });
      }
    } catch (error) {
      update(op, { write_capability: 'unverified' });
      notify(op, { error: safeStorageMessage(error) });
    } finally {
      finish(op);
    }
  }

  async function browse(item: StorageConfig, nextPrefix = '', append = false) {
    const op = start(item, 'browse');
    if (!op) return;
    setSelected(item);
    if (!append) {
      setEntries([]);
      setCursor(null);
      setPrefix(nextPrefix);
      setListed(false);
    }
    try {
      const page = await execute<DirectoryPage>('storage.browse', {
        id: item.id,
        expected_revision: item.revision,
        prefix: nextPrefix,
        limit: 200,
        cursor: append ? cursor() : undefined,
      });
      if (!current(op)) return;
      setEntries((previous) => (append ? [...previous, ...page.entries] : page.entries));
      setCursor(page.next_cursor);
      setListed(true);
      update(op, { connected: true, availability: 'online' });
    } catch (error) {
      if (!current(op)) return;
      const detail = { error: safeStorageMessage(error) };
      update(op, { connected: false, availability: 'error' });
      notify(op, detail);
      try {
        const latest = await execute<StorageConfig[]>('storage.list');
        const config = latest.find((candidate) => candidate.id === item.id);
        if (config && current(op)) {
          update(op, {
            credential_status: config.credential_status,
            availability:
              config.availability && !['unchecked', 'online'].includes(config.availability)
                ? config.availability
                : 'error',
          });
          notify(op, detail);
        }
      } catch {
        // Keep the original browse error if the local status refresh also failed.
      }
    } finally {
      finish(op);
    }
  }

  async function download(entry: StorageEntry) {
    const item = source();
    if (!item) return;
    const op = start(item, 'download');
    if (!op) return;
    try {
      const destination = await chooseSave(entry.key.split('/').pop() || 'image');
      if (!destination || !current(op)) return;
      const result = await execute<{ path: string }>('storage.fetch', {
        id: item.id,
        expected_revision: item.revision,
        key: entry.key,
        destination,
      });
      notify(op, { notice: `已下载至 ${result.path}` });
    } catch (error) {
      notify(op, { error: safeStorageMessage(error) });
    } finally {
      finish(op);
    }
  }

  return {
    source,
    feedback,
    pending,
    busy,
    prefix,
    entries,
    cursor,
    listed,
    leftovers,
    check,
    verifyWrite,
    browse,
    download,
    closeDirectory,
    dismiss: () => setMessage(undefined),
    dismissLeftover: (path: string) =>
      setLeftovers((old) => old.filter((item) => item.path !== path)),
  };
}
