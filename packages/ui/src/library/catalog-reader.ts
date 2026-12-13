import { batch, createEffect, createMemo, createSignal, on, onCleanup } from 'solid-js';
import {
  errorMessage,
  type Asset,
  type AssetIdsResult,
  type AssetListOptions,
  type AssetListResult,
} from '../model';
import type { createSelection } from '../selection';
import {
  PAGE,
  remapSelection,
  resumePage,
  type LocatedPhoto,
  type GridTarget,
} from './catalog-window';
import type { createGridMemory } from './grid-anchor';
import type { createCatalogUpdates } from './catalog-updates';

type Selection = ReturnType<typeof createSelection>;

interface ReaderOptions {
  active: () => boolean;
  list: () => AssetListOptions;
  items: () => Asset[];
  setItems: (items: Asset[]) => void;
  setTotal: (value: number) => void;
  setFileTotal: (value: number | undefined) => void;
  read: (params: AssetListOptions) => Promise<AssetListResult>;
  ids: (params: AssetListOptions) => Promise<AssetIdsResult>;
  selection: Selection;
  loading: (value: boolean) => void;
  stopPaging: (value: boolean) => void;
  updates: ReturnType<typeof createCatalogUpdates>;
  overlay: (asset: Asset) => Asset;
  scroller: () => HTMLElement | undefined;
  error: (message: string) => void;
  dirty: Set<string>;
  memory?: ReturnType<typeof createGridMemory>;
  busy?: () => boolean;
}

/** One query, one current reader. Delayed results never change a newer query's
 * selection, counts, scroll position or error. Background updates keep their window. */
export function createCatalogReader(port: ReaderOptions) {
  const [failure, setFailure] = createSignal('');
  const [epoch, invalidate] = createSignal(0);
  const [first, setFirst] = createSignal(0);
  const [loaded, setLoaded] = createSignal('');
  const query = createMemo(() => JSON.stringify(port.list()));
  const changing = () => loaded() !== query() && !failure();
  let serial = 0;
  let position = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  let queuedRefresh = false;
  const selection = port.selection;

  function stopTimer() {
    if (timer) clearTimeout(timer);
    timer = undefined;
  }
  function cancel() {
    stopTimer();
    serial++;
    queuedRefresh = false;
    port.loading(false);
  }

  function reset() {
    cancel();
    setLoaded('');
    setFailure('');
    position = 0;
    setFirst(0);
    invalidate((v) => v + 1);
  }

  function onScroll(top: number) {
    if (changing() || !port.active() || failure()) return;
    const earlier = top < position && top < 360 && first() > 0;
    position = top;
    port.memory?.changed(top, first());
    if (earlier && !port.busy?.()) void previous();
  }

  function restore(element: HTMLElement) {
    if (!position || changing()) return;
    const target = position;
    const key = query();
    requestAnimationFrame(() => {
      if (element.isConnected && key === query()) element.scrollTop = target;
    });
  }

  const previous = () => (first() && !port.busy?.() ? load(true, false, true) : undefined);
  async function load(append = false, preserve = false, prepend = false, seek?: GridTarget) {
    const options = port.list();
    const id = options.library_id;
    if (!id || disposed) return;
    const key = query();
    if (append && loaded() !== key) return;
    if (loaded() !== key) preserve = false;
    stopTimer();
    const token = ++serial;
    const current = () => token === serial && key === query() && !disposed;
    const updates = port.updates.capture();
    const offset = first();
    const length = port.items().length;
    let start = prepend
      ? Math.max(0, offset - PAGE)
      : append
        ? offset + length
        : preserve
          ? offset
          : 0;
    const wanted = prepend ? offset - start : preserve ? Math.max(PAGE, length) : PAGE;
    const target = seek ?? (!append && !preserve ? port.memory?.bookmark(options) : undefined);
    setFailure('');
    if (!preserve) port.loading(true);
    try {
      const items: Asset[] = [];
      let page: AssetListResult;
      let focus: LocatedPhoto | undefined;
      if (target) {
        const recovered = await resumePage(options, target, port.read, port.ids, current);
        if (!recovered || !current()) return;
        page = recovered.page;
        start = recovered.offset;
        focus = recovered.anchor;
        items.push(...page.items);
      } else {
        do {
          page = await port.read({
            ...options,
            limit: Math.min(1000, wanted - items.length),
            offset: start + items.length,
          });
          if (!current()) return;
          if (start > 0 && preserve && !page.items.length && !items.length) {
            start = Math.max(0, page.total - wanted);
            page = await port.read({ ...options, limit: Math.min(1000, wanted), offset: start });
            if (!current()) return;
          }
          if (!page.items.length && page.total > start + items.length)
            throw new Error('照片列表已变化，请重新读取索引。');
          items.push(...page.items);
        } while (preserve && items.length < Math.min(wanted, page.total - start));
      }

      // Full-filter selections can include thousands of unloaded photos. Compare
      // identities even when one file left and another arrived at the same time.
      let membership: Set<string> | undefined;
      if (preserve && selection.hasFullOrder() && items.length < page.total) {
        const full = await port.ids(options);
        if (!current()) return;
        if (!full?.ids || full.ids.length !== full.total)
          throw new Error('未能核对完整选区，请重新载入图库。');
        membership = new Set(full.ids);
      }
      const revised = items.map((item) => ({
        ...port.overlay(updates.apply(item)),
        variants: item.variants,
      }));
      const next = prepend
        ? [...revised, ...port.items()]
        : append
          ? [...port.items(), ...revised]
          : revised;
      if (
        append &&
        (length !== port.items().length ||
          (prepend && items.length !== wanted) ||
          new Set(next.map((item) => item.id)).size !== next.length)
      ) {
        await load(false, true);
        return;
      }
      const node = port.scroller();
      const top = preserve ? node?.scrollTop : 0;
      const anchor = focus ?? ((prepend || preserve) && port.memory?.capture(offset));
      batch(() => {
        if (!append || prepend) setFirst(start);
        port.setItems(next);
        port.setTotal(page.total);
        port.setFileTotal(page.file_total);
        port.dirty.delete(id);
        if (!append && !preserve) selection.clearPicked();
        else if (preserve) remapSelection(selection, next, membership);
        if (focus) {
          selection.reset(
            next.find(
              (item) => item.id === focus!.id || item.variants?.some((v) => v.id === focus!.id),
            )?.id,
          );
        }
        if (!selection.hasFullOrder() && !next.some((item) => item.id === selection.selectedId()))
          selection.reset(next[0]?.id);
        setLoaded(key);
      });
      if ((!append || prepend) && node) {
        queueMicrotask(() => {
          if (!current() || !node.isConnected) return;
          if (anchor) port.memory?.restore(anchor);
          else if (top !== undefined) node.scrollTop = top;
          position = node.scrollTop;
        });
      }
    } catch (error) {
      if (!current()) return;
      if (seek && port.items().length) {
        port.error(errorMessage(error));
      } else if (append) {
        port.stopPaging(true);
        port.error(errorMessage(error));
      } else if (preserve) {
        port.dirty.add(id);
        throw error;
      } else {
        batch(() => {
          port.setItems([]);
          port.setTotal(0);
          port.setFileTotal(undefined);
          setLoaded('');
          selection.reset();
          setFailure(errorMessage(error));
        });
      }
    } finally {
      updates.release();
      if (current()) {
        port.loading(false);
        if (queuedRefresh && current()) {
          queuedRefresh = false;
          if (!failure()) refresh();
        }
      }
    }
  }

  function refresh() {
    void load(false, true).catch((error) => port.error(`图库未能刷新。${errorMessage(error)}`));
  }
  function changed(loading: boolean) {
    if (loading) queuedRefresh = true;
    else refresh();
  }

  createEffect(
    on([port.active, query, epoch], ([active, key]) => {
      if (!active || !port.list().library_id) return;
      if (loaded() === key) {
        if (timer) cancel();
        if (port.dirty.has(port.list().library_id!)) refresh();
        return;
      }
      cancel();
      setLoaded('');
      position = 0;
      setFirst(0);
      port.stopPaging(false);
      port.loading(true);
      setFailure('');
      selection.reset();
      timer = setTimeout(() => void load(), port.list().query ? 120 : 0);
    }),
  );
  onCleanup(() => {
    disposed = true;
    cancel();
  });

  async function whileScanning(task: () => Promise<void>) {
    cancel();
    const token = serial;
    port.loading(true);
    try {
      await task();
    } finally {
      if (serial === token) port.loading(false);
    }
  }

  return {
    load,
    refresh,
    changed,
    reset,
    cancel,
    whileScanning,
    changing,
    failure,
    onScroll,
    restore,
    first,
    previous,
    locate: (target: GridTarget) => load(false, false, false, target),
  };
}
