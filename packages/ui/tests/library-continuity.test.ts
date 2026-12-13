import { createRoot } from 'solid-js';
import { describe, expect, it, vi } from 'vitest';
import type {
  Asset,
  AssetListOptions,
  FolderNode,
  ImportBatch,
  ImportResult,
  Library,
  LibraryFolders,
} from '../src/model';
import { createLastPlace, placeOrder, readPlace, savePlace } from '../src/library/last-place';
import { resumePage } from '../src/library/catalog-window';
import { createBatchNavigation, receiptBatch } from '../src/library/batch-navigation';
import { seedIdsAround } from '../src/library/viewer-opening';
import {
  overviewAction,
  overviewBatches,
  overviewQuery,
  contactSheet,
  shootingPeriods,
} from '../src/library/overview-actions';
import { networkLibrary } from '../src/network-path';
import { needsNetworkApproval } from '../src/import/scan-session';
import { buildTimelineBuckets, librarySourceBadge } from '../src/overview-model';

function localStore() {
  let value = '';
  return {
    getItem: () => value,
    setItem: (_k: string, v: string) => {
      value = v;
    },
  };
}
const node = (path: string, children: FolderNode[] = []) => ({ path, children }) as FolderNode;
const tree = (id: string, folders: FolderNode[]) => ({ library_id: id, folders }) as LibraryFolders;
const query: AssetListOptions = {
  library_id: 'l',
  folder: '2026/12',
  sort_by: 'captured_at',
  format: 'all',
};
const mark = { id: 'p9219', index: 9219, inset: 19 };
const page = (offset: number, total = 10000) => ({
  total,
  items: Array.from(
    { length: Math.min(200, Math.max(0, total - offset)) },
    (_, n) => ({ id: 'p' + (n + offset) }) as Asset,
  ),
});

describe('library position', () => {
  it('retains a separate folder and photo for each library and rejects unsafe paths', () => {
    const store = localStore();
    const photo = { ...mark, order: placeOrder(query)! };
    savePlace('l', { folder: query.folder!, photo }, store);
    for (const folder of ['../old', 'X:/Photos', '//nas', 'x//y', 'x\\y', '/test', 'x/./y']) {
      savePlace('l', { folder }, store);
      expect(readPlace('l', store)).toEqual({ folder: query.folder, photo });
    }
    savePlace('other', { folder: 'winter' }, store);
    expect(readPlace('other', store).folder).toBe('winter');
    expect(readPlace('l', store).photo).toEqual(photo);
    savePlace('l', undefined, store);
    expect(readPlace('l', store)).toEqual({ folder: '' });
    expect(readPlace('other', store).folder).toBe('winter');
    store.setItem('', 'bad-json');
    expect(readPlace('other', store)).toEqual({ folder: '' });
  });

  it('keeps a place when transient scopes, IO errors and old responses arrive', async () => {
    const storage = localStore();
    savePlace('l', { folder: '2026/12', photo: { ...mark, order: placeOrder(query)! } }, storage);
    savePlace('other', { folder: 'old' }, storage);
    let current = 'other';
    const notice = vi.fn();
    let end!: (value: LibraryFolders) => void;
    const read = vi.fn(
      () =>
        new Promise<LibraryFolders>((resolve) => {
          end = resolve;
        }),
    );
    const [place, dispose] = createRoot(
      (dispose) =>
        [createLastPlace({ current: () => current, storage, read, notice }), dispose] as const,
    );
    try {
      place.enter('other');
      const stale = place.refresh();
      current = 'l';
      place.enter(current);
      end(tree('other', []));
      await stale;
      expect(place.folder()).toBe('2026/12');
      expect(place.folders()).toBeUndefined();
      expect(place.bookmark(query)?.id).toBe(mark.id);
      expect(place.bookmark(query)).toBeUndefined();
      place.record({ ...query, query: 'bird' }, undefined);
      place.record({ ...query, import_batch_id: 'x' }, undefined);
      place.record({ ...query, rating: 4 }, undefined);
      expect(readPlace(current, storage).photo?.id).toBe(mark.id);
      place.enter(current, true);
      expect(place.folder()).toBe('');
      place.record({ library_id: current });
      place.scopeRoot('2026/消失的目录');
      read.mockResolvedValueOnce(tree('l', [node('2026')]));
      await place.refresh();
      expect(place.folder()).toBe('2026/消失的目录');
      expect(readPlace(current, storage).photo?.id).toBe(mark.id);
      expect(notice).not.toHaveBeenCalled();
      place.enter(current);
      expect(place.bookmark({ ...query, sort_direction: 'asc' })).toBeUndefined();
      read.mockRejectedValueOnce(new Error('busy'));
      await place.refresh();
      expect(place.folder()).toBe('2026/12');
      expect(notice).not.toHaveBeenCalled();
      read.mockResolvedValueOnce(tree('l', [node('2026', [node('2026/11')])]));
      await place.refresh();
      expect(readPlace(current, storage)).toEqual({ folder: '2026' });
      expect(notice).toHaveBeenCalledOnce();
      read.mockResolvedValueOnce(tree('l', []));
      await place.refresh();
      expect(place.folder()).toBe('');
      expect(readPlace('other', storage).folder).toBe('old');
    } finally {
      dispose();
    }
  });

  it('reads one local page in ten thousand and does not request IDs on a hit', async () => {
    const read = vi.fn(async (options: AssetListOptions) => page(options.offset!));
    const ids = vi.fn();
    const result = await resumePage(query, mark, read, ids, () => true);
    expect(read).toHaveBeenCalledExactlyOnceWith({ ...query, offset: 9119, limit: 200 });
    expect(result?.anchor).toEqual(mark);
    expect(result?.page.items[100].id).toBe(mark.id);
    expect(ids).not.toHaveBeenCalled();
  });

  it('recovers a moved photo by ID, ignores stale results and falls back when removed', async () => {
    const read = vi.fn(async (options: AssetListOptions) => page(options.offset!));
    const ids = vi.fn(async () => ({
      ids: Array.from({ length: 10000 }, (_, i) => 'p' + i),
      total: 10000,
      file_total: 10000,
    }));
    const result = await resumePage(query, { ...mark, index: 33 }, read, ids, () => true);
    expect(read).toHaveBeenCalledTimes(2);
    expect(result?.offset).toBe(9119);
    expect(result?.anchor?.id).toBe(mark.id);
    expect(await resumePage(query, mark, read, ids, () => false)).toBeUndefined();
    const gone = await resumePage(query, { ...mark, id: 'gone' }, read, ids, () => true);
    expect(gone?.anchor).toBeUndefined();
    expect(gone?.offset).toBe(0);
  });
});

describe('working with a batch, not receipt rows', () => {
  const library = { id: 'l' } as Library;
  const batch = { id: 'b', library_id: 'l', asset_count: 12 } as ImportBatch;
  const job = { id: 'b', library_id: 'l', batch, copied: 22 } as ImportResult;
  it('respects a network drive hint before device enumeration', () => {
    const mapped: Library = {
      ...library,
      root: 'Z:\\Archive',
      source_kind: 'local',
      network_path: true,
    };
    expect(networkLibrary(mapped)).toBe(true);
    expect(needsNetworkApproval(mapped, [])).toBe(true);
    expect(librarySourceBadge(mapped).label).toBe('网络文件夹');
    expect(networkLibrary({ ...mapped, network_path: undefined })).toBe(false);
  });
  it('never infers a history target from the path or copied count', () => {
    expect(receiptBatch(job, [library])?.item).toBe(batch);
    for (const patch of [
      { id: 'x' },
      { library_id: 'foreign' },
      { library_id: undefined },
      { batch: undefined },
      { batch_error: 'unlinked' },
      { batch: { ...batch, asset_count: 0 } },
    ])
      expect(receiptBatch({ ...job, ...patch }, [library])).toBeUndefined();
    expect(receiptBatch(job, [{ ...library, hidden: true }])).toBeUndefined();
    expect(overviewBatches(query, [batch])).toEqual([]);
    expect(overviewBatches({ library_id: 'l', format: 'all' }, [batch])).toEqual([batch]);
    expect(overviewBatches({ library_id: 'l', rating: 1 }, [batch])).toEqual([]);
    expect(overviewBatches({ library_id: 'l', query: 'test' }, [batch])).toEqual([]);
    expect(overviewBatches({ library_id: 'other' }, [batch])).toEqual([]);
  });
  it('keeps an old, selected batch outside recent imports and discards a later stale list', async () => {
    const read = vi.fn(async () => [batch]);
    const overview = vi.fn();
    const cull = vi.fn();
    const [nav, dispose] = createRoot(
      (dispose) =>
        [
          createBatchNavigation({
            library: () => 'l',
            options: () => ({ library_id: 'l', import_batch_id: 'old', flag: 'pick' }),
            read,
            overview,
            cull,
            enter: vi.fn(),
            unfiltered: vi.fn(),
            imported: vi.fn(),
          }),
          dispose,
        ] as const,
    );
    const old = { ...batch, id: 'old' };
    nav.open(library, old, 'overview');
    await nav.refresh('l');
    expect(nav.active()).toEqual(old);
    expect(overview).toHaveBeenCalledOnce();
    expect(nav.subset()).toBe(true);
    nav.resume();
    expect(nav.id()).toBe('old');
    expect(overview).toHaveBeenCalledTimes(2);
    const inFlight = nav.refresh('l');
    nav.reset();
    await inFlight;
    expect(nav.list()).toEqual([]);
    nav.open(library, { ...batch, library_id: 'other' }, 'cull');
    expect(cull).not.toHaveBeenCalled();
    dispose();
  });
  it('offers only actions that have matching photos and keeps the grid scope', () => {
    const stats = { photos: 5, picks: 1, rejects: 1, rated: 1, unprocessed: 2 };
    const next = (patch: Partial<typeof stats>) =>
      overviewAction({ ...stats, ...patch } as Parameters<typeof overviewAction>[0]).action;
    expect(next({})?.group.pick.options).toEqual({ review_state: 'unmarked' });
    expect(next({ unprocessed: 0 })?.group.pick.options).toEqual({ review_state: 'pick' });
    expect(next({ unprocessed: 0, picks: 0 })?.group.pick.options).toEqual({
      review_state: 'rated',
    });
    expect(next({ unprocessed: 0, picks: 0, rated: 0 })?.group.pick.options).toEqual({
      review_state: 'reject',
    });
    expect(JSON.parse(overviewQuery({ ...query, offset: 900, import_batch_id: 'b' }))).toEqual({
      library_id: 'l',
      folder: '2026/12',
      format: 'all',
      import_batch_id: 'b',
    });
    expect(new Set(contactSheet(page(0).items)).size).toBe(5);
    expect(contactSheet([])).toEqual([]);
    const outliers = buildTimelineBuckets([
      { day: '1970-01-01', count: 1 },
      { day: '9999-12-31', count: 1 },
    ]);
    expect(outliers.buckets.length).toBeLessThanOrEqual(2);
  });
  it('lists only populated periods, labels sparse years and keeps the full month filter', () => {
    const timeline = buildTimelineBuckets([
      { day: '2022-01-15', count: 6 },
      { day: '2026-09-01', count: 1954 },
      { day: '2026-10-01', count: 3719 },
      { day: '2026-11-03', count: 2759 },
      { day: '2026-12-06', count: 604 },
    ]);
    const { rows, last } = shootingPeriods(timeline, 0);
    expect(last).toBe(0);
    expect(rows.map((p) => p.tick)).toEqual([
      '2022-01',
      '2026-09',
      '2026-10',
      '2026-11',
      '2026-12',
    ]);
    expect(rows.at(-1)?.pick.options).toEqual({
      captured_from: '2026-12-01',
      captured_to: '2026-12-31',
    });
    const full = buildTimelineBuckets(
      Array.from({ length: 51 }, (_, i) => ({
        day: new Date(Date.UTC(2026, 0, i + 1)).toISOString().slice(0, 10),
        count: i + 1,
      })),
    );
    const pages = [0, 1, 2].map((p) => shootingPeriods(full, p));
    expect(pages.map((p) => p.rows.length)).toEqual([24, 24, 3]);
    expect(new Set(pages.flatMap((p) => p.rows.map((row) => row.key))).size).toBe(51);
    expect(shootingPeriods(full, 12).page).toBe(2);
    expect(shootingPeriods(buildTimelineBuckets([]), 0).rows).toEqual([]);
  });
  it('seeds a separate viewer near the current photo without reordering or omitting it', () => {
    const ids = Array.from({ length: 10000 }, (_, i) => 'p' + i);
    expect(seedIdsAround('p9555', ids)).toEqual(ids.slice(9455, 9655));
    expect(seedIdsAround('p9999', ids)).toEqual(ids.slice(-200));
    expect(seedIdsAround('new', ['a', 'b'])).toEqual(['new', 'a', 'b']);
  });
});
