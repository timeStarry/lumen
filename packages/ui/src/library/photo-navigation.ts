import { createMemo } from 'solid-js';
import type { Asset, AssetListOptions } from '../model';
import type { GridTarget } from './catalog-window';

/** A dock reduces the grid height when mounted. Require a little room for it
 * on entry, then use the actual viewport. A tile at the bottom edge cannot
 * alternate between visible and hidden in successive ResizeObserver frames. */
export function createPhotoActions(port: {
  active: () => boolean;
  pending: () => boolean;
  deliberate: () => boolean;
  inspector: () => boolean;
  ids: () => string[];
  selected: () => Asset | undefined;
  visible: (id: string, bottomInset: number, immediate?: boolean) => boolean;
}) {
  function singleId() {
    if (!port.active() || port.pending()) return;
    const ids = port.ids();
    return ids.length === 1 ? ids[0] : undefined;
  }
  const target = createMemo<Asset | undefined>((previous) => {
    if (!port.deliberate()) return;
    const id = singleId();
    if (!id) return;
    const asset = port.selected();
    if (asset?.id !== id) return;
    const entering = previous?.id !== id;
    return port.visible(id, entering ? 48 : 0) ? asset : undefined;
  }, undefined);
  function offscreen() {
    const id = singleId();
    return !!id && !port.inspector() && !port.visible(id, 0, true);
  }
  return { target, offscreen };
}

/** A resumed result can have unloaded rows at either end. Never expand a
 * Shift selection across IDs that have not been read. */
export function createPhotoNavigation(port: {
  options: () => AssetListOptions;
  first: () => number;
  total: () => number;
  items: () => Asset[];
  visible: () => Asset[];
  active: () => boolean;
  locate: (target: GridTarget) => Promise<void>;
  current: (id: string) => void;
  select: (id: string) => void;
  focus: (id: string) => void;
}) {
  let serial = 0;
  function currentScope() {
    const token = ++serial;
    const key = JSON.stringify(port.options());
    return () => token === serial && port.active() && key === JSON.stringify(port.options());
  }
  async function returned(id: string) {
    const current = currentScope();
    await Promise.resolve();
    if (!current()) return;
    const find = () =>
      port
        .items()
        .find((item) => item.id === id || item.variants?.some((variant) => variant.id === id));
    if (!find() && port.items().length < port.total()) {
      await port.locate({ id, index: port.first() + port.items().length, inset: 0 });
    }
    const item = find();
    if (!item || !current()) return;
    port.current(item.id);
    port.focus(item.id);
  }
  function jump(key: string) {
    const start = key === 'Home' && port.first() > 0;
    const end = key === 'End' && port.first() + port.items().length < port.total();
    if (!start && !end) return false;
    const current = currentScope();
    void port.locate({ edge: end ? 'end' : 'start', total: port.total() }).then(() => {
      if (
        !current() ||
        (start ? port.first() > 0 : port.first() + port.items().length < port.total())
      )
        return;
      const target = end ? port.visible().at(-1) : port.visible()[0];
      if (!target) return;
      port.select(target.id);
      port.focus(target.id);
    });
    return true;
  }
  return { returned, jump };
}
