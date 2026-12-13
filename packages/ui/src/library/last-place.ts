import { batch, createSignal, onCleanup } from 'solid-js';
import type { AssetListOptions, FolderNode, LibraryFolders } from '../model';
import type { GridAnchor } from './grid-anchor';

const KEY = 'nebulume.library.last-place.v1';
const MAX_ENTRIES = 64;
type Store = Pick<Storage, 'getItem' | 'setItem'>;
export type Bookmark = GridAnchor & { id: string; order: string };
type Place = { folder: string; photo?: Bookmark };

function validFolder(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length < 8192 &&
    !/^(?:[a-z]:|\/)|[\\\0]/i.test(value) &&
    (!value || value.split('/').every((part) => !!part && part !== '.' && part !== '..'))
  );
}

function load(store?: Store): Map<string, Place> {
  try {
    return new Map(JSON.parse((store ?? localStorage).getItem(KEY) || '[]'));
  } catch {
    return new Map();
  }
}

export function readPlace(id: string, store?: Store): Place {
  const entry = load(store).get(id);
  if (!validFolder(entry?.folder)) return { folder: '' };
  const p = entry?.photo;
  if (
    !p ||
    typeof p.id !== 'string' ||
    !p.id ||
    p.id.length > 256 ||
    !Number.isSafeInteger(p.index) ||
    p.index < 0 ||
    !Number.isFinite(p.inset) ||
    Math.abs(p.inset) > 2048 ||
    typeof p.order !== 'string'
  )
    return { folder: entry!.folder };
  return { folder: entry!.folder, photo: p };
}

export function savePlace(id: string, place?: Place, store?: Store) {
  if (!id || (place && !validFolder(place.folder))) return;
  try {
    const map = load(store);
    map.delete(id);
    if (place && (place.folder || place.photo)) map.set(id, place);
    (store ?? localStorage).setItem(KEY, JSON.stringify(Array.from(map).slice(-MAX_ENTRIES)));
  } catch {
    // Navigation remains functional in an ephemeral or read-only profile.
  }
}

export function nearestFolder(nodes: FolderNode[], path: string) {
  const parts = path.split('/');
  let parent = '';
  for (const part of parts) {
    const expected = parent ? parent + '/' + part : part;
    const next = nodes.find((item) => item.path === expected);
    if (!next) break;
    parent = next.path;
    nodes = next.children;
  }
  return parent;
}

/** Never replay temporary search text or a batch selection on a later launch. */
export function placeOrder(options: AssetListOptions) {
  const { library_id, folder, flag, format, sort_by, sort_direction, ...transient } = options;
  if (
    !library_id ||
    (flag && flag !== 'not_reject') ||
    (format && format !== 'all') ||
    Object.values(transient).some((v) => v !== undefined)
  )
    return;
  return JSON.stringify([sort_by, sort_direction, flag]);
}

export function createLastPlace(port: {
  current: () => string | undefined;
  read: (id: string) => Promise<LibraryFolders>;
  notice: (text: string) => void;
  storage?: Store;
}) {
  const [folder, setFolder] = createSignal('');
  const [folders, setFolders] = createSignal<LibraryFolders>();
  let version = 0;
  let pending: Bookmark | undefined;
  let saved: Place = { folder: '' };
  let temporary = false;

  function enter(id: string, rootOnly = false) {
    ++version;
    saved = readPlace(id, port.storage);
    temporary = rootOnly;
    pending = rootOnly ? undefined : saved.photo;
    setFolder(rootOnly ? '' : saved.folder);
    setFolders(undefined);
  }

  function scopeRoot(path = '') {
    temporary = true;
    pending = undefined;
    setFolder(path);
  }

  function select(path: string) {
    const id = port.current();
    pending = undefined;
    temporary = false;
    saved = { folder: path };
    setFolder(path);
    if (id) savePlace(id, saved, port.storage);
  }

  function bookmark(options: AssetListOptions) {
    const photo = pending;
    pending = undefined;
    if (
      photo &&
      !temporary &&
      port.current() === options.library_id &&
      saved.folder === (options.folder ?? '') &&
      photo.order === placeOrder(options)
    )
      return photo;
  }

  function record(options: AssetListOptions, position?: GridAnchor & { id: string }) {
    const id = port.current();
    const order = placeOrder(options);
    if (
      !order ||
      !id ||
      temporary ||
      options.library_id !== id ||
      saved.folder !== (options.folder ?? '')
    )
      return;
    saved = { folder: saved.folder, photo: position && { ...position, order } };
    savePlace(id, saved, port.storage);
  }

  async function refresh() {
    const id = port.current();
    const token = ++version;
    if (!id) return setFolders(undefined);
    try {
      const tree = await port.read(id);
      if (
        token !== version ||
        port.current() !== id ||
        tree?.library_id !== id ||
        !Array.isArray(tree.folders)
      )
        return;
      batch(() => {
        setFolders(tree);
        const current = folder();
        // A work references an exact directory, even when every photo in it is gone.
        if (!current || temporary) return;
        const nearest = nearestFolder(tree.folders, current);
        if (nearest === current) return;
        select(nearest);
        port.notice(
          nearest
            ? '原文件夹已不在索引中，已打开上级文件夹。'
            : '原文件夹已不在索引中，已返回图片库。',
        );
      });
    } catch {
      // A failed refresh cannot prove that a previously indexed folder disappeared.
    }
  }
  onCleanup(() => {
    ++version;
  });
  return { enter, select, scopeRoot, folder, folders, refresh, bookmark, record };
}
