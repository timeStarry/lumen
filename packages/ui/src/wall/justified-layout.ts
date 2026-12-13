export interface JustifiedItem {
  /** Width / height of what the tile shows (after crop and orientation). */
  ratio: number;
  /** Section the item belongs to, such as its capture day; consecutive items share one. */
  group?: string;
}

type Tile = { index: number; left: number; width: number };
export type Row = { order: number; header: number; top: number; height: number; tiles: Tile[] };
type Section = {
  key: string;
  label: string;
  detail: string;
  top: number;
  bottom: number;
  rows: Row[];
};
type CachedSection = {
  rawKey: string;
  start: number;
  count: number;
  top: number;
  nextTop: number;
  label: string;
  detail: string;
  ratiosKey: string;
  section: Section;
};

export const GAP = 4;
export const HEADER = 46;
const SECTION_GAP = 18;

export function createGridLayout<T>() {
  let prevWidth = 0;
  let prevTarget = 0;
  let prevSections: CachedSection[] = [];

  return (
    available: number,
    target: number,
    items: T[],
    props: {
      measure: (item: T) => JustifiedItem;
      section?: (key: string, items: T[]) => { label: string; detail: string } | undefined;
    },
  ) => {
    const rows: Row[] = [];
    const sections: Section[] = [];
    if (available <= 0) {
      prevSections = [];
      return { sections, rows, height: 0, rowOf: [] as { row: Row; tile: Tile }[] };
    }
    const canReuse = available === prevWidth && target === prevTarget;
    const nextCache: CachedSection[] = [];
    const rowOf: { row: Row; tile: Tile }[] = [];
    const firstKey = items.length ? (props.measure(items[0]).group ?? '') : '';
    const firstHasHeader = Boolean(firstKey && props.section?.(firstKey, items.slice(0, 1)));
    let top = firstHasHeader ? 0 : 16;
    let start = 0;
    let sectionIndex = 0;
    while (start < items.length) {
      const key = props.measure(items[start]).group ?? '';
      let end = start;
      const groupRatios: number[] = [];
      while (end < items.length) {
        const measured = props.measure(items[end]);
        if ((measured.group ?? '') !== key) break;
        groupRatios.push(Math.min(4, Math.max(0.25, measured.ratio || 1.5)));
        end++;
      }
      const header = key && props.section ? props.section(key, items.slice(start, end)) : undefined;
      const label = header?.label ?? '';
      const detail = header?.detail ?? '';
      const count = end - start;
      const ratiosKey = groupRatios.join(',');
      const cached = canReuse ? prevSections[sectionIndex] : undefined;
      if (
        cached &&
        cached.rawKey === key &&
        cached.start === start &&
        cached.count === count &&
        cached.top === top &&
        cached.section.rows[0]?.order === rows.length &&
        cached.label === label &&
        cached.detail === detail &&
        cached.ratiosKey === ratiosKey
      ) {
        for (const finished of cached.section.rows) {
          rows.push(finished);
          for (const tile of finished.tiles) rowOf[tile.index] = { row: finished, tile };
        }
        sections.push(cached.section);
        nextCache.push(cached);
        top = cached.nextTop;
        start = end;
        sectionIndex++;
        continue;
      }
      const section: Section = {
        key: `${key}:${start}`,
        label,
        detail,
        top,
        bottom: top,
        rows: [],
      };
      let y = top + (header ? HEADER : 0);
      let row: { index: number; ratio: number }[] = [];
      let ratios = 0;
      const close = (height: number) => {
        let x = 0;
        const placed = row.map((tile) => {
          const w = Math.max(24, tile.ratio * height);
          const result = { index: tile.index, left: x, width: w };
          x += w + GAP;
          return result;
        });
        // Absorb rounding so a full row ends exactly at the right edge.
        if (height < target * 1.6 && placed.length) {
          const extra = available - (x - GAP);
          if (Math.abs(extra) < 8) placed[placed.length - 1].width += extra;
        }
        const finished = {
          top: y,
          height,
          tiles: placed,
          order: rows.length,
          header: header ? HEADER : 0,
        };
        rows.push(finished);
        for (const tile of placed) rowOf[tile.index] = { row: finished, tile };
        section.rows.push(finished);
        y += height + GAP;
        row = [];
        ratios = 0;
      };
      for (let offsetIndex = 0; offsetIndex < count; offsetIndex++) {
        const index = start + offsetIndex;
        const ratio = groupRatios[offsetIndex];
        row.push({ index, ratio });
        ratios += ratio;
        const height = (available - GAP * (row.length - 1)) / ratios;
        if (height <= target) close(height);
      }
      // A short last row keeps the target height instead of stretching.
      if (row.length) close(target);
      section.bottom = Math.max(top, y - GAP);
      const nextTop = section.bottom + SECTION_GAP;
      sections.push(section);
      nextCache.push({
        rawKey: key,
        start,
        count,
        top,
        nextTop,
        label,
        detail,
        ratiosKey,
        section,
      });
      top = nextTop;
      start = end;
      sectionIndex++;
    }
    prevWidth = available;
    prevTarget = target;
    prevSections = nextCache;
    return { sections, rows, height: Math.max(0, top - SECTION_GAP), rowOf };
  };
}

/** Sorted, non-overlapping rows/sections. Skip the entire off-screen prefix. */
export function firstEndingAt<T>(items: readonly T[], top: number, end: (item: T) => number) {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (end(items[middle]) < top) low = middle + 1;
    else high = middle;
  }
  return low;
}

export function inView<T extends { top: number }>(
  items: readonly T[],
  { top, height }: { top: number; height: number },
  end: (item: T) => number,
  margin = Math.max(600, height),
) {
  const first = firstEndingAt(items, top - margin, end);
  let after = first;
  while (after < items.length && items[after].top <= top + height + margin) after++;
  return items.slice(first, after);
}

export const rowEnd = (row: Row) => row.top + row.height;
export const sectionEnd = (section: Section) => section.bottom;

export function sameRange<T>(a: T[], b: T[]) {
  return a === b || (!!a && a.length === b.length && a.every((item, i) => item === b[i]));
}
