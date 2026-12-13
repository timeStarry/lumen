import type { ImportItem } from '../model';
import {
  extractImportItemDay,
  isSelectableImportStatus,
  type ReviewFilter,
} from './import-plan-stats';

export interface ReviewDay {
  day: string;
  items: ImportItem[];
  bytes: number;
  selectable: ImportItem[];
}

export function groupReviewDays(
  items: readonly ImportItem[],
  filter: ReviewFilter,
  includeLikely: boolean,
) {
  const groups = new Map<string, ReviewDay>();
  const status = { all: '', pending: 'pending', existing: 'duplicate', likely: 'likely_duplicate' }[
    filter
  ];
  for (const item of items) {
    if (status && item.status !== status) continue;
    const day = extractImportItemDay(item);
    let group = groups.get(day);
    if (!group) {
      group = { day, items: [], bytes: 0, selectable: [] };
      groups.set(day, group);
    }
    group.items.push(item);
    group.bytes += item.size;
    if (isSelectableImportStatus(item, includeLikely)) group.selectable.push(item);
  }
  return [...groups.values()].sort((a, b) => b.day.localeCompare(a.day));
}

export interface ReviewMetrics {
  header: number;
  row: number;
}

export interface ReviewViewport {
  top: number;
  bottom: number;
}

/** Keep one offset per day. Scrolling does not traverse the files or rebuild the day index. */
export function layoutReviewDays(
  days: ReviewDay[],
  collapsed: ReadonlySet<string>,
  metrics: ReviewMetrics,
) {
  let height = 0;
  const offsets = new Map<ReviewDay, { top: number; bottom: number }>();
  for (const group of days) {
    const top = height;
    height += metrics.header + (collapsed.has(group.day) ? 0 : group.items.length * metrics.row);
    offsets.set(group, { top, bottom: height });
  }
  return { days, height, offsets, ...metrics };
}

export type ReviewLayout = ReturnType<typeof layoutReviewDays>;

export function visibleDays(layout: ReviewLayout, viewport: ReviewViewport) {
  const { days, offsets } = layout;
  let from = 0;
  let end = days.length;
  while (from < end) {
    const mid = Math.floor((from + end) / 2);
    if (offsets.get(days[mid])!.bottom <= viewport.top) from = mid + 1;
    else end = mid;
  }
  while (end < days.length && offsets.get(days[end])!.top < viewport.bottom) end++;
  return days.slice(from, end);
}

export function visibleFiles(layout: ReviewLayout, viewport: ReviewViewport, group: ReviewDay) {
  const { top, bottom } = layout.offsets.get(group)!;
  const start = top + layout.header;
  const from = Math.max(0, Math.floor((viewport.top - start) / layout.row));
  const end = Math.max(0, Math.ceil((Math.min(bottom, viewport.bottom) - start) / layout.row));
  return { from, end };
}
