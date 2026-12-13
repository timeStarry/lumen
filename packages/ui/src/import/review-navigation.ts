import { REVIEW_NAVIGATION } from '../keymap';
import type { ImportItem } from '../model';
import {
  visibleFiles,
  type ReviewDay,
  type ReviewLayout,
  type ReviewViewport,
} from './review-window';

interface Navigation {
  layout: ReviewLayout;
  enabled: (item: ImportItem) => boolean;
}

/** Only examine mounted rows. When a previous stop has scrolled away, prefer
 * a visible row to one in the overscan area above the sticky date header. */
export function reviewTabStop(
  { layout, enabled }: Navigation,
  days: ReviewDay[],
  viewport: ReviewViewport,
  visibleTop: number,
  previous?: ImportItem,
) {
  let first: ImportItem | undefined;
  let visible: ImportItem | undefined;
  for (const group of days) {
    const range = visibleFiles(layout, viewport, group);
    const start = layout.offsets.get(group)!.top;
    for (let index = range.from; index < range.end; index++) {
      const item = group.items[index];
      if (!enabled(item)) continue;
      if (item === previous) return item;
      first ??= item;
      if (start + index * layout.row >= visibleTop) visible ??= item;
    }
  }
  return visible ?? first;
}

export function reviewMovement(key: string) {
  return Object.hasOwn(REVIEW_NAVIGATION, key)
    ? REVIEW_NAVIGATION[key as keyof typeof REVIEW_NAVIGATION]
    : undefined;
}

/** A deliberate jump can cross an unmounted date. Skip folded groups, verified
 * duplicates and mandatory sidecars without allocating a second full list. */
export function nextReviewFile(
  { layout, enabled }: Navigation,
  group: ReviewDay,
  index: number,
  movement: NonNullable<ReturnType<typeof reviewMovement>>,
  page: number,
) {
  const { days, offsets, row, header } = layout;
  const direction =
    movement === 'previous' || movement === 'pageUp' || movement === 'last' ? -1 : 1;
  const edge = movement === 'first' || movement === 'last';
  let remaining = movement === 'pageUp' || movement === 'pageDown' ? Math.max(1, page) : 1;
  let day = edge ? (direction === 1 ? 0 : days.length - 1) : days.indexOf(group);
  let result: { item: ImportItem; top: number } | undefined;
  for (; day >= 0 && day < days.length; day += direction) {
    const current = days[day];
    const bounds = offsets.get(current)!;
    if (!current.selectable.length || bounds.bottom - bounds.top <= header) continue;
    const start =
      !edge && current === group ? index + direction : direction > 0 ? 0 : current.items.length - 1;
    for (let i = start; i >= 0 && i < current.items.length; i += direction) {
      const item = current.items[i];
      if (!enabled(item)) continue;
      result = { item, top: bounds.top + header + i * row };
      if (--remaining === 0) return result;
    }
  }
  return result;
}
