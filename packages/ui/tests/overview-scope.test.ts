import { describe, expect, it } from 'vitest';
import {
  buildTimelineBuckets,
  resolveOverviewPick,
  type OverviewPick,
} from '../src/overview-model';
import { afterManualFilter, overviewFilterChips } from '../src/overview-selection';

const iso = { label: 'ISO 400', options: { iso_min: 201, iso_max: 400 } };
const focal = { label: '焦距 36–50 mm', options: { focal_min: 36, focal_max: 50 } };
const rated: OverviewPick = { label: '已评星，未打旗', options: { flag: 'none', rating: 1 } };

describe('overview scope', () => {
  it('preserves other dimensions and supports clearing a single chip', () => {
    const combined = resolveOverviewPick(iso, focal).extra!;
    expect(combined.options).toEqual({ ...iso.options, ...focal.options });
    const stage = resolveOverviewPick(rated, combined, { rating: 4 }).extra!;
    expect(stage.options).toEqual({ flag: 'none', rating: 4, ...combined.options });
    expect(afterManualFilter(stage, 'flag')).toEqual(combined);
    expect(afterManualFilter(stage, 'rating')).toEqual(combined);
    expect(resolveOverviewPick({ label: '留用', options: { flag: 'pick' } }, stage).extra).toEqual(
      combined,
    );
    let next: OverviewPick | undefined;
    const chips = overviewFilterChips(stage, (value) => (next = value));
    expect(chips.map((chip) => chip.label)).toEqual([focal.label, iso.label, '4 星及以上，未打旗']);
    chips[1].clear();
    expect(next?.options).toEqual({ ...focal.options, flag: 'none', rating: 4 });
    const changed = resolveOverviewPick({ label: 'ISO 200', options: { iso_max: 200 } }, combined);
    expect(changed.extra?.options).toEqual({ ...focal.options, iso_max: 200 });
  });

  it('clips the first and last timeline buckets to the original search dates', () => {
    const pick = {
      label: '一周',
      options: { captured_from: '2026-12-07', captured_to: '2026-12-13' },
    };
    const scope = { captured_from: '2026-12-09', captured_to: '2026-12-11' };
    expect(resolveOverviewPick(pick, undefined, scope)).toEqual({
      capturedFrom: '2026-12-09',
      capturedTo: '2026-12-11',
    });
  });

  it('counts the two days of a pair separately but the same week or month once', () => {
    const days = [
      { day: '2024-01-01', count: 2 },
      { day: '2024-01-02', count: 2 },
    ];
    const correction = { week: { '2024-01-01': 1 }, month: { '2024-01': 1 } };
    expect(buildTimelineBuckets(days, correction).buckets.map((b) => b.count)).toEqual([2, 2]);
    const weekly = buildTimelineBuckets([...days, { day: '2024-06-02', count: 2 }], correction);
    expect(weekly.granularity).toBe('week');
    expect(weekly.buckets[0].count).toBe(3);
    expect(weekly.buckets.at(-1)?.count).toBe(2);
    const monthly = buildTimelineBuckets([...days, { day: '2026-11-11', count: 2 }], correction);
    expect(monthly.granularity).toBe('month');
    expect(monthly.buckets[0].count).toBe(3);
    expect(monthly.buckets.at(-1)?.count).toBe(2);
  });
});
