import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onMount,
  type JSX,
} from 'solid-js';

import {
  createGridLayout,
  firstEndingAt,
  GAP,
  inView,
  rowEnd,
  sameRange,
  sectionEnd,
  type JustifiedItem,
  type Row,
} from './wall/justified-layout';
export type { JustifiedItem } from './wall/justified-layout';

import type { GridAnchor } from './library/grid-anchor';
export interface JustifiedGridApi {
  anchor(): GridAnchor | undefined;
  place(anchor: GridAnchor): void;
  visible(index: number, bottomInset?: number, immediate?: boolean): boolean;
  /** Index reached by an arrow, Home/End or Page key from `index`, following the real rows. */
  step(index: number, key: string): number | undefined;
  /** Scrolls the minimum distance that brings the item fully into view. */
  scrollToIndex(index: number): void;
  /** Photos per row on average, for callers that only need an estimate. */
  columns(): number;
  rowsPerPage(): number;
}

/**
 * Photos in justified rows: each row fills the width and every photo keeps its
 * aspect ratio, so nothing is letterboxed or cropped. Rows are grouped into
 * sections (capture days) with a header, and only rows near the viewport are
 * mounted; a spacer keeps the full height so paging and scroll restore still work.
 */
export default function JustifiedGrid<T>(props: {
  items: T[];
  measure: (item: T) => JustifiedItem;
  /** Header text for a group key; omitted groups render without a header. */
  section?: (key: string, items: T[]) => { label: string; detail: string } | undefined;
  rowHeight: number;
  scroller: () => HTMLElement | undefined;
  ref?: (api: JustifiedGridApi) => void;
  isCurrent?: (item: T) => boolean;
  children: (item: T, size: { width: number; height: number; tabbable: boolean }) => JSX.Element;
}) {
  let root!: HTMLDivElement;
  const [width, setWidth] = createSignal(0);
  const [viewport, setViewport] = createSignal({ top: 0, height: 0 });

  const arrange = createGridLayout<T>();
  const layout = createMemo(() => arrange(width(), props.rowHeight, props.items, props));
  const visibleRows = createMemo<Row[]>(() => inView(layout().rows, viewport(), rowEnd), [], {
    equals: sameRange,
  });
  // Overscan is not a keyboard destination. If the active photo scrolled
  // away, Tab re-enters at the first visible row without changing selection.
  const tabStop = createMemo(() => {
    const { top, height } = viewport();
    const rows = visibleRows();
    const visible = rows.filter((row) => rowEnd(row) > top + row.header && row.top < top + height);
    const items = props.items;
    for (const row of visible)
      for (const tile of row.tiles)
        if (props.isCurrent?.(items[tile.index])) return items[tile.index];
    const first = visible.find((row) => row.top >= top + row.header) ?? visible[0] ?? rows[0];
    return first && items[first.tiles[0].index];
  });
  // Keyed by the item itself for visible rows only: a re-layout moves tiles instead of
  // remounting them, while avoiding an O(N) map rebuild across off-screen rows.
  const placements = createMemo(() => {
    const map = new Map<T, { left: number; top: number; width: number; height: number }>();
    const items = props.items;
    for (const row of visibleRows())
      for (const tile of row.tiles)
        map.set(items[tile.index], {
          left: tile.left,
          top: row.top,
          width: tile.width,
          height: row.height,
        });
    return map;
  });
  const visibleItems = createMemo(() =>
    visibleRows().flatMap((row) => row.tiles.map((tile) => props.items[tile.index])),
  );
  const visibleSections = createMemo(() =>
    inView(layout().sections, viewport(), sectionEnd).filter((section) => section.label),
  );

  function offset(scroller: HTMLElement) {
    return (
      root.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop
    );
  }
  function measure() {
    const scroller = props.scroller();
    if (!scroller || !root.isConnected) return;
    setViewport({
      top: scroller.scrollTop - offset(scroller),
      height: scroller.clientHeight,
    });
  }
  createEffect(() => {
    layout();
    queueMicrotask(measure);
  });
  onMount(() => {
    setWidth(root.clientWidth);
    const resize = new ResizeObserver(() => {
      setWidth(root.clientWidth);
      measure();
    });
    resize.observe(root);
    const scroller = props.scroller();
    let frame = 0;
    const onScroll = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        measure();
      });
    };
    scroller?.addEventListener('scroll', onScroll, { passive: true });
    if (scroller) resize.observe(scroller);
    measure();
    onCleanup(() => {
      resize.disconnect();
      scroller?.removeEventListener('scroll', onScroll);
      if (frame) cancelAnimationFrame(frame);
    });
  });

  const allRows = () => layout().rows;
  function nearestIn(row: Row, center: number) {
    let best = row.tiles[0];
    for (const tile of row.tiles)
      if (
        Math.abs(tile.left + tile.width / 2 - center) <
        Math.abs(best.left + best.width / 2 - center)
      )
        best = tile;
    return best.index;
  }
  props.ref?.({
    anchor() {
      const scroller = props.scroller();
      if (!scroller || !root.isConnected || !scroller.clientHeight) return;
      const top = scroller.scrollTop - offset(scroller);
      const row = allRows()[firstEndingAt(allRows(), top, rowEnd)];
      if (!row) return;
      return { index: row.tiles[0].index, inset: row.top - top };
    },
    place(anchor) {
      const scroller = props.scroller();
      const at = layout().rowOf[anchor.index];
      if (!scroller || !at || !root.isConnected) return;
      scroller.scrollTop = offset(scroller) + at.row.top - anchor.inset;
      measure();
    },
    visible(index, bottomInset = 0, immediate = false) {
      // A command can arrive between a wheel event and its next animation frame.
      if (immediate) measure();
      const row = layout().rowOf[index]?.row;
      const view = viewport();
      return !!row && rowEnd(row) > view.top + row.header && row.top < view.top + view.height - bottomInset;
    },
    step(index, key) {
      const last = props.items.length - 1;
      if (last < 0) return undefined;
      if (index < 0)
        return ['ArrowRight', 'ArrowDown', 'Home', 'PageDown'].includes(key) ? 0 : undefined;
      if (key === 'ArrowRight') return Math.min(last, index + 1);
      if (key === 'ArrowLeft') return Math.max(0, index - 1);
      if (key === 'Home') return 0;
      if (key === 'End') return last;
      const place = layout().rowOf[index];
      const rows = allRows();
      if (!place) return undefined;
      const center = place.tile.left + place.tile.width / 2;
      const at = place.row.order;
      const pageRows = Math.max(1, Math.floor(viewport().height / (props.rowHeight + GAP)));
      const offsetRows = { ArrowDown: 1, ArrowUp: -1, PageDown: pageRows, PageUp: -pageRows }[key];
      if (offsetRows === undefined) return undefined;
      const target = rows[Math.min(rows.length - 1, Math.max(0, at + offsetRows))];
      // Past the first or last row: go to the very first or last photo.
      if (target === place.row) return offsetRows > 0 ? last : 0;
      return nearestIn(target, center);
    },
    scrollToIndex(index) {
      const scroller = props.scroller();
      const place = layout().rowOf[index];
      if (!scroller || !place) return;
      const pinnedHeader = place.row.header;
      const top = offset(scroller) + place.row.top;
      const bottom = top + place.row.height;
      if (top - pinnedHeader < scroller.scrollTop) scroller.scrollTop = top - pinnedHeader;
      else if (bottom > scroller.scrollTop + scroller.clientHeight)
        scroller.scrollTop = bottom - scroller.clientHeight;
      measure();
    },
    columns: () => {
      const rows = allRows();
      return rows.length ? Math.max(1, Math.round(props.items.length / rows.length)) : 1;
    },
    rowsPerPage: () => Math.max(1, Math.floor(viewport().height / (props.rowHeight + GAP))),
  });

  return (
    <div ref={root} class="justified-grid photo-grid" style={{ height: `${layout().height}px` }}>
      <For each={visibleSections()}>
        {(section, index) => {
          const marginTop = () => {
            const idx = index();
            const prev = idx > 0 ? visibleSections()[idx - 1] : undefined;
            return prev ? section.top - prev.bottom : section.top;
          };
          return (
            <div
              class="day-section"
              style={{
                'margin-top': `${marginTop()}px`,
                height: `${section.bottom - section.top}px`,
              }}
            >
              <div class="day-head">
                <h2>{section.label}</h2>
                <span>{section.detail}</span>
              </div>
            </div>
          );
        }}
      </For>
      <For each={visibleItems()}>
        {(item) => {
          const place = () => placements().get(item);
          const size = {
            get tabbable() {
              return tabStop() === item;
            },
            get width() {
              return place()?.width ?? 0;
            },
            get height() {
              return place()?.height ?? 0;
            },
          };
          return (
            <div
              class="justified-tile"
              style={{
                left: `${place()?.left ?? 0}px`,
                top: `${place()?.top ?? 0}px`,
                width: `${size.width}px`,
                height: `${size.height}px`,
              }}
            >
              {props.children(item, size)}
            </div>
          );
        }}
      </For>
    </div>
  );
}
