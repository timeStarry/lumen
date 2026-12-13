import { createEffect, createSignal, untrack } from 'solid-js';
import type { Asset, AssetListOptions } from '../model';

const MAX_WINDOW_IDS = 10_000;
const WINDOW_KEY = 'nebulume.viewer.separate-window';
let sessionChoice: boolean | undefined;

export function separateViewer(): boolean {
  if (sessionChoice !== undefined) return sessionChoice;
  try {
    return localStorage.getItem(WINDOW_KEY) === '1';
  } catch {
    return false;
  }
}

export function setSeparateViewer(value: boolean) {
  try {
    localStorage.setItem(WINDOW_KEY, value ? '1' : '0');
    sessionChoice = undefined;
  } catch {
    sessionChoice = value;
  }
}

export interface ViewerQueue {
  library_id: string;
  options: AssetListOptions;
  replace_representative_id?: string;
}

export interface ViewerOpen {
  id: string;
  ids: string[];
  queue?: ViewerQueue;
  mode?: 'view' | 'cull';
}
/** A work cover must pass membership validation before it participates in focus or a transition. */
export function initialViewerId(request: ViewerOpen) {
  return request.queue?.options.workflow_id ? undefined : request.id;
}

type OpenOptions = {
  useLibraryQueue?: boolean;
  replaceRepresentativeId?: string;
  separate?: boolean;
  mode?: 'view' | 'cull';
};

export function seedIdsAround(id: string, ids: string[], limit = 200) {
  const index = ids.indexOf(id);
  if (index < 0) return [id, ...ids.slice(0, limit - 1)];
  if (ids.length <= limit) return ids;
  const start = Math.max(0, Math.min(index - Math.floor(limit / 2), ids.length - limit));
  return ids.slice(start, start + limit);
}

/** One route for keyboard, pointer, import, folder and overview. Explicit selections stay bounded
 * to those photos. A paged result carries its query so either viewer can snapshot every ID. */
export function createViewerOpening(port: {
  desktop: boolean;
  list: () => AssetListOptions;
  items: () => Asset[];
  total: () => number;
  selected: () => Asset | undefined;
  inline: (request: ViewerOpen) => void;
  native: (request: ViewerOpen) => Promise<void>;
  active: () => boolean;
  view: () => 'photos' | 'overview';
  pending: () => boolean;
  failed: () => boolean;
  empty: () => void;
  inlineLimit: () => void;
}) {
  const [intent, setIntent] = createSignal<string>();
  const useWindow = () => port.desktop && separateViewer();
  let opening = false;

  function open(asset: Pick<Asset, 'id'>, explicitIds?: string[], options?: OpenOptions) {
    const id = asset.id;
    const query = port.list();
    const loaded = explicitIds ?? port.items().map((item) => item.id);
    const useLibrary = !explicitIds || options?.useLibraryQueue;
    const needsQueue =
      useLibrary &&
      (options?.mode === 'cull' ||
        !!query.workflow_id ||
        port.total() > port.items().length ||
        loaded.length > MAX_WINDOW_IDS);
    const queue =
      needsQueue && query.library_id
        ? {
            library_id: query.library_id,
            options: query,
            ...(options?.replaceRepresentativeId
              ? { replace_representative_id: options.replaceRepresentativeId }
              : {}),
          }
        : undefined;
    const request = { id, ids: loaded, mode: options?.mode, queue };
    if (!port.desktop || !(options?.separate ?? useWindow())) return port.inline(request);
    // A hand-picked selection is never interchangeable with the whole query.
    // Keep all of it in the current webview if it cannot fit the window payload.
    if (!queue && loaded.length + Number(!loaded.includes(id)) > MAX_WINDOW_IDS) {
      port.inlineLimit();
      return port.inline(request);
    }
    if (opening) return;
    opening = true;
    return port
      .native({ ...request, ids: queue ? seedIdsAround(id, loaded) : loaded })
      .finally(() => {
        opening = false;
      });
  }

  function cull(first = false) {
    if (!port.active() || port.pending() || port.failed()) return;
    const start = (!first && port.selected()) || port.items()[0];
    if (start) return open(start, undefined, { mode: 'cull' });
    port.empty();
  }

  const scope = () => JSON.stringify([port.view(), port.list()]);
  // A deferred action must never migrate to a later query or survive navigation.
  createEffect(() => {
    const key = intent();
    if (!key) return;
    if (!port.active() || scope() !== key || port.failed()) {
      setIntent(undefined);
      return;
    }
    if (port.pending()) return;
    setIntent(undefined);
    void untrack(() => cull(true));
  });

  return {
    open,
    useWindow,
    start: () => (port.pending() ? setIntent(scope()) : cull()),
    afterLoad: () => {
      setIntent(scope());
    },
    cancel: () => setIntent(undefined),
  };
}
