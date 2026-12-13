import { onCleanup, onMount } from 'solid-js';
import type { Asset, AssetListOptions } from '../model';
import type { createLastPlace } from './last-place';

/** Stable photo position within a virtual row, relative to the scroller's visible top. */
export type GridAnchor = { index: number; inset: number };

export function createGridMemory(port: {
  grid: () => { anchor(): GridAnchor | undefined; place(anchor: GridAnchor): void } | undefined;
  visible: () => Asset[];
  all: () => Asset[];
  place: ReturnType<typeof createLastPlace>;
  query: () => AssetListOptions;
  active: () => boolean;
}) {
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let pending: (() => void) | undefined;
  function capture(offset: number) {
    const anchor = port.grid()?.anchor();
    if (!anchor) return;
    const id = port.visible()[anchor.index]?.id;
    if (!id) return;
    const index = port.all().findIndex((asset) => asset.id === id);
    if (index < 0) return;
    return { id, inset: anchor.inset, index: index + offset };
  }

  function flush() {
    clearTimeout(timeout);
    pending?.();
    pending = undefined;
  }

  function changed(top: number, offset: number) {
    if (!port.active()) return;
    const options = port.query();
    pending = () => {
      if (!port.active() || JSON.stringify(port.query()) !== JSON.stringify(options)) return;
      const anchor = capture(offset);
      if (anchor) port.place.record(options, top <= 0 && !offset ? undefined : anchor);
    };
    clearTimeout(timeout);
    timeout = setTimeout(flush, 160);
  }

  function restore(anchor: { id: string; inset: number }) {
    const index = port
      .visible()
      .findIndex(
        (item) =>
          item.id === anchor.id || item.variants?.some((variant) => variant.id === anchor.id),
      );
    if (index >= 0) port.grid()?.place({ index, inset: anchor.inset });
  }

  onMount(() => {
    window.addEventListener('pagehide', flush);
    window.addEventListener('beforeunload', flush);
    onCleanup(() => {
      window.removeEventListener('pagehide', flush);
      window.removeEventListener('beforeunload', flush);
      clearTimeout(timeout);
    });
  });
  return { bookmark: port.place.bookmark, capture, changed, restore, flush };
}
