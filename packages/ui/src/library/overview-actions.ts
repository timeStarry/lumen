import type { Asset, AssetListOptions, ImportBatch, LibraryStats } from '../model';
import { wholeLibrary } from './photo-scope';
export { overviewQuery, wholeLibrary } from './photo-scope';
import {
  cullFunnelSegments,
  type OverviewPick,
  type TimelineBucket,
  type TimelineGranularity,
} from '../overview-model';

export function overviewAction(stats: LibraryStats) {
  const groups = cullFunnelSegments(stats);
  const next = (key: string) => groups.find((group) => group.key === key)!;
  const descriptors = [
    {
      key: 'unprocessed',
      title: '未标记',
      button: stats.unprocessed === stats.photos ? '开始选片' : '继续选片',
      note: '只看没有旗标也没有星级的照片。',
    },
    { key: 'pick', title: '留用', button: '复看留用', note: '可继续打星，缩小精修范围。' },
    { key: 'rated', title: '已评星', button: '复看已评星', note: '查看已评星、还没有打旗的照片。' },
    { key: 'reject', title: '淘汰', button: '复核淘汰', note: '可以重新留用，原片仍在图库中。' },
  ];
  const actions = descriptors.map((entry) => ({ ...entry, group: next(entry.key) }));
  return {
    groups: actions.map((entry) => entry.group),
    action: actions.find((a) => a.group.count > 0),
  };
}

export function overviewBatches(options: AssetListOptions, batches: ImportBatch[]) {
  if (!wholeLibrary(options)) return [];
  return batches
    .filter((item) => item.library_id === options.library_id && item.asset_count > 0)
    .slice(0, 4);
}

// Fixed histograms include empty bins so their ranges stay comparable.
export function equipmentPanels(stats: LibraryStats) {
  const camera = stats.cameras.some((row) => row.count > 0);
  const lens = stats.lenses.some((row) => row.count > 0);
  const focal = stats.focal.some((bin) => bin.count > 0);
  const iso = stats.iso.some((bin) => bin.count > 0);
  return { camera, lens, focal, iso, visible: camera || lens || focal || iso };
}

export function overviewDays(days: LibraryStats['days']) {
  return days
    .filter((row) => row.count > 0 && /^\d{4}-\d\d-\d\d$/.test(row.day))
    .sort((a, b) => b.day.localeCompare(a.day))
    .slice(0, 4)
    .map(({ day, count }) => ({
      day,
      count,
      pick: {
        label: day,
        options: { captured_from: day, captured_to: day },
      } satisfies OverviewPick,
    }));
}

const PERIODS_PER_PAGE = 24;

/** A shoot may be separated from the previous one by years. Treat periods as
 * categories, with explicit date labels, so no page is just empty intervals. */
export function shootingPeriods(
  timeline: { granularity: TimelineGranularity; buckets: TimelineBucket[] },
  pageIndex: number,
) {
  const active = timeline.buckets.filter((bucket) => bucket.count > 0);
  const last = Math.max(0, Math.ceil(active.length / PERIODS_PER_PAGE) - 1);
  const page = Math.max(0, Math.min(pageIndex, last));
  const end = active.length - page * PERIODS_PER_PAGE;
  const slice = active.slice(Math.max(0, end - PERIODS_PER_PAGE), end);
  const month = timeline.granularity === 'month';
  const week = timeline.granularity === 'week';
  const spansYears = slice[0]?.from.slice(0, 4) !== slice.at(-1)?.from.slice(0, 4);
  const step = Math.max(1, Math.ceil((slice.length - 1) / 5));
  const rows = slice.map((bucket, i) => {
    const edge = i === 0 || i === slice.length - 1;
    const label = month ? bucket.from.slice(0, 7) : bucket.from.slice(spansYears ? 0 : 5);
    const tick = edge || (i % step === 0 && i + step <= slice.length - 1) ? label : '';
    return {
      key: bucket.key,
      tick,
      title: bucket.title,
      count: bucket.count,
      pick: {
        label: bucket.title,
        options: { captured_from: bucket.from, captured_to: bucket.to },
      },
    };
  });
  const unit = month ? '个月' : week ? '周' : '天';
  const description = `有拍摄记录的 ${active.length} ${unit}${week ? '，按每周首日显示' : ''}`;
  return { rows, page, last, description };
}

/** No new catalog query. Show up to five distinct photos already returned in this exact scope. */
export function contactSheet(items: Asset[], max = 5) {
  const count = Math.min(max, items.length);
  return Array.from(
    { length: count },
    (_, index) => items[Math.round((index * (items.length - 1)) / Math.max(1, count - 1))],
  );
}
