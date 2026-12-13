import { createRoot } from 'solid-js';
import { describe, expect, it, vi } from 'vitest';
import type { Asset, AssetListOptions } from '../src/model';
import { createViewerOpening, type ViewerOpen } from '../src/library/viewer-opening';
import { afterManualFilter, addOverviewFilter } from '../src/overview-selection';
import { browserAssetList } from '../src/workspace';
import { needsCatalogReconcile } from '../src/management-sync';
import { describeScan } from '../src/import/scan-presentation';
import {
  emptyPhotos,
  narrowedBatch,
  rejectVisibility,
  reviewScope,
} from '../src/library/photo-scope';

function row(id: string, patch: Partial<Asset> = {}) {
  return {
    id,
    library_id: 'library',
    filename: id + '.jpg',
    path: id + '.jpg',
    kind: 'raster',
    extension: 'jpg',
    rating: 0,
    flag: 'none',
    metadata: {},
    ...patch,
  } as Asset;
}

describe('photo review continuity', () => {
  it('reflects a constrained range without letting a view toggle silently widen it', () => {
    for (const review_state of ['unmarked', 'rated', 'pick'] as const) {
      expect(rejectVisibility({ review_state })).toMatchObject({ hidden: true, locked: true });
    }
    for (const flag of ['none', 'pick'] as const) {
      expect(rejectVisibility({ flag })).toMatchObject({ hidden: true, locked: true });
    }
    expect(rejectVisibility({ review_state: 'reject' })).toMatchObject({
      hidden: false,
      locked: true,
    });
    expect(rejectVisibility({ flag: 'reject' })).toMatchObject({ hidden: false, locked: true });
    expect(rejectVisibility({ flag: 'not_reject' })).toMatchObject({ hidden: true, locked: false });
    expect(rejectVisibility({})).toMatchObject({ hidden: false, locked: false });
    expect(reviewScope(4, { flag: 'none' })).toBe('本轮 4 张 · 开始时为“未打旗”');
    expect(reviewScope(3, { import_batch_id: 'b', review_state: 'unmarked' })).toBe(
      '本次导入 · 本轮 3 张 · 开始时为“未标记”',
    );
  });

  it('returns to an exact import after clearing a subset, with no extra route just for sorting', () => {
    const batch: AssetListOptions = {
      library_id: 'l',
      import_batch_id: 'b',
      sort_by: 'rating',
      offset: 2,
      limit: 5,
      format: 'all',
    };
    expect(narrowedBatch(batch)).toBe(false);
    expect(narrowedBatch({ query: 'A' })).toBe(false);
    for (const extra of [
      { query: 'a' },
      { folder: 'A' },
      { review_state: 'unmarked' },
      { format: 'raw' },
      { rating_max: 0 },
    ] as const) {
      expect(narrowedBatch({ ...batch, ...extra })).toBe(true);
    }
    const onReturn = vi.fn(),
      onClear = vi.fn(),
      onDefault = vi.fn();
    for (const overview of [true, false]) {
      const props = { overview, onDefault, onClear, batch: true };
      const subset = emptyPhotos({ ...props, onReturn });
      expect(subset.label).toBe('回到本次导入');
      subset.run();
      expect(emptyPhotos(props).label).toBe('查看整库照片');
    }
    expect(onReturn).toHaveBeenCalledTimes(2);
    expect(onDefault).not.toHaveBeenCalled();
    expect(onClear).not.toHaveBeenCalled();
  });

  it('counts the marked representative after matching RAW + JPEG, including a format constraint', () => {
    const raw = row('raw', { path: 'a.nef', kind: 'raw', extension: 'nef' });
    const jpg = row('jpg', { path: 'a.jpg', flag: 'pick' });
    const other = row('other');
    const files = [raw, jpg, other];
    const query = { review_state: 'unmarked' } as const;
    const next = browserAssetList(files, query, true);
    expect(next.items.map((a) => a.id)).toEqual(['other']);
    expect(next.file_total).toBe(1);
    expect(browserAssetList(files, { review_state: 'pick' }, true)).toMatchObject({
      total: 1,
      file_total: 2,
    });
    expect(browserAssetList(files, { ...query, format: 'raw' }, true).items[0].id).toBe('raw');
    expect(needsCatalogReconcile(query, 'rating', other, { ...other, rating: 1 })).toBe(true);
    expect(needsCatalogReconcile(query, 'flag', other, { ...other, flag: 'reject' })).toBe(true);
  });

  it('manual flags and stars replace only conflicting review filters', () => {
    const iso = { label: 'ISO', options: { iso_min: 800 } };
    const unmarked = addOverviewFilter(iso, {
      label: '未标记',
      options: { review_state: 'unmarked' },
    });
    expect(afterManualFilter(unmarked, 'rating')).toEqual(iso);
    expect(afterManualFilter(unmarked, 'flag')).toEqual(iso);
    const picks = addOverviewFilter(iso, { label: '留用', options: { review_state: 'pick' } });
    expect(afterManualFilter(picks, 'rating')).toEqual(picks);
    expect(afterManualFilter(picks, 'flag')).toEqual(iso);
  });

  it('keeps an oversized explicit selection intact but seeds an unlimited library query', async () => {
    const rows = Array.from({ length: 10_002 }, (_, i) => row('p' + i));
    const options: AssetListOptions = { library_id: 'library', import_batch_id: 'batch' };
    const native = vi.fn(async (_request: ViewerOpen) => {});
    const inline = vi.fn();
    const inlineLimit = vi.fn();
    const { viewer, dispose } = createRoot((dispose) => ({
      dispose,
      viewer: createViewerOpening({
        desktop: true,
        list: () => options,
        items: () => rows,
        total: () => rows.length,
        selected: () => rows[0],
        inline,
        native,
        active: () => true,
        view: () => 'photos',
        pending: () => false,
        failed: () => false,
        empty: vi.fn(),
        inlineLimit,
      }),
    }));
    try {
      const start = rows[10_000];
      await viewer.open(start, undefined, { separate: true });
      expect(native).toHaveBeenCalledTimes(1);
      const request = native.mock.calls[0][0];
      expect(request.ids).toHaveLength(200);
      expect(request.ids).toContain(start.id);
      expect(request.queue?.options).toEqual(options);
      const picked = rows.slice(1).map((a) => a.id);
      await viewer.open(start, picked, { separate: true });
      expect(inlineLimit).toHaveBeenCalledTimes(1);
      expect(inline).toHaveBeenCalledWith(
        expect.objectContaining({ ids: picked, queue: undefined }),
      );
      expect(native).toHaveBeenCalledTimes(1);
      const manual = [rows[2].id, start.id];
      await viewer.open(start, manual, { mode: 'cull', separate: true });
      expect(native).toHaveBeenLastCalledWith({
        id: start.id,
        mode: 'cull',
        ids: manual,
        queue: undefined,
      });
    } finally {
      dispose();
    }
  });

  it('does not report path confirmation as another round of content reads', () => {
    const result = describeScan({
      stage: 'confirm',
      done: 12,
      total: 41,
      source_files: 166,
      source_bytes: 3000000,
      sample_files: [],
      current_file: null,
    });
    expect(result.label).toBe('12 / 41 个文件');
    expect(result.catalog).toBe('');
    expect(result.title).toContain('原位置');
  });
});
