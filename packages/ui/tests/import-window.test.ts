import { describe, expect, it } from 'vitest';
import type { ImportItem } from '../src/model';
import {
  groupReviewDays,
  layoutReviewDays,
  visibleDays,
  visibleFiles,
} from '../src/import/review-window';
import { nextReviewFile, reviewMovement, reviewTabStop } from '../src/import/review-navigation';
import { summarizeImportPlan, withSelectedTotals } from '../src/import/import-plan-stats';

const items = Array.from(
  { length: 10000 },
  (_, i): ImportItem => ({
    source: 'CARD/' + i + '.NEF',
    relative_path:
      '2026-12-' + String(10 - Math.floor(i / 1000)).padStart(2, '0') + '/' + i + '.NEF',
    size: 5,
    status: i === 0 ? 'duplicate' : i === 1 ? 'likely_duplicate' : 'pending',
  }),
);
const metrics = { header: 40, row: 60 };
const all = groupReviewDays(items, 'all', false);

describe('windowed import review', () => {
  it('keeps full-day selection separate from visible rows and includes likely matches only by request', () => {
    expect(all).toHaveLength(10);
    expect(all[0].selectable).toHaveLength(998);
    expect(groupReviewDays(items, 'existing', true)[0].selectable).toEqual([]);
    expect(groupReviewDays(items, 'likely', true)[0].selectable).toEqual([items[1]]);
    expect(groupReviewDays(items, 'pending', true)[0].bytes).toBe(4990);
    const summary = summarizeImportPlan(items, true);
    expect(summary.dateRange).toBe('2026-12-01 ~ 2026-12-10');
    expect(
      withSelectedTotals(
        summary,
        all[0].selectable,
        new Set([items[0].source, items[1].source, items[999].source]),
      ),
    ).toMatchObject({
      selectedBytes: 5,
      selectedCount: 1,
      pendingBytes: 49990,
      likelyCount: 1,
    });
    expect(summary.selectedCount).toBe(0);
  });
  it('moves between mounted and unmounted days, skipping duplicates, sidecars and collapsed groups', () => {
    const layout = layoutReviewDays(all, new Set([all[1].day]), metrics);
    const state = {
      layout,
      enabled: (item: ImportItem) => item.status === 'pending' && item !== items[2000],
    };
    const start = { top: -300, bottom: 900 };
    const after = { top: 59900, bottom: 61000 };
    expect(reviewTabStop(state, visibleDays(layout, start), start, 0)).toBe(items[2]);
    expect(reviewTabStop(state, visibleDays(layout, start), start, 0, items[5])).toBe(items[5]);
    expect(reviewTabStop(state, visibleDays(layout, after), after, 60200, items[5])).toBe(
      items[2002],
    );
    expect(reviewMovement('Space')).toBeUndefined();
    expect(reviewMovement('constructor')).toBeUndefined();
    expect(reviewMovement('End')).toBe('last');
    expect(nextReviewFile(state, all[0], 999, 'next', 7)).toEqual({
      item: items[2001],
      top: 60180,
    });
    expect(nextReviewFile(state, all[2], 1, 'previous', 7)?.item).toBe(items[999]);
    expect(nextReviewFile(state, all[2], 1, 'pageUp', 7)?.item).toBe(items[993]);
    expect(nextReviewFile(state, all[0], 999, 'pageDown', 7)?.item).toBe(items[2007]);
    expect(nextReviewFile(state, all[9], 999, 'first', 7)?.item).toBe(items[2]);
    expect(nextReviewFile(state, all[3], 50, 'last', 7)?.item).toBe(items.at(-1));
    expect(nextReviewFile(state, all[0], 3, 'pageUp', 7)?.item).toBe(items[2]);
    expect(nextReviewFile(state, all[0], 2, 'previous', 7)).toBeUndefined();
    expect(
      nextReviewFile({ ...state, enabled: () => false }, all[0], 2, 'next', 7),
    ).toBeUndefined();
  });
  it('keeps half-open day and file boundaries exact during large jumps in both directions', () => {
    const layout = layoutReviewDays(all, new Set(), metrics);
    expect(layout.height).toBe(600400);
    const last = { top: layout.height - 61, bottom: layout.height + 500 };
    expect(visibleDays(layout, last)).toEqual([all[9]]);
    expect(visibleFiles(layout, last, all[9])).toEqual({ from: 998, end: 1000 });
    const crossing = { top: 60039, bottom: 60081 };
    expect(visibleDays(layout, crossing)).toEqual([all[0], all[1]]);
    expect(visibleFiles(layout, crossing, all[0])).toEqual({ from: 999, end: 1000 });
    expect(visibleFiles(layout, crossing, all[1])).toEqual({ from: 0, end: 1 });
    expect(visibleDays(layout, { top: 60040, bottom: 120080 })).toEqual([all[1]]);
    expect(visibleFiles(layout, { top: -500, bottom: 100 }, all[0])).toEqual({ from: 0, end: 1 });
    expect(visibleDays(layout, { top: -500, bottom: 0 })).toEqual([]);
  });
  it('lays out collapsed days without leaving a blank screen, including an empty filter', () => {
    const empty = layoutReviewDays([], new Set(), metrics);
    const viewport = { top: 0, bottom: 800 };
    expect(visibleDays(empty, viewport)).toEqual([]);
    const layout = layoutReviewDays(all, new Set(all.map((g) => g.day)), metrics);
    expect(layout.height).toBe(400);
    expect(visibleDays(layout, viewport)).toHaveLength(10);
    expect(visibleFiles(layout, viewport, all[0])).toEqual({ from: 0, end: 0 });
  });
});
