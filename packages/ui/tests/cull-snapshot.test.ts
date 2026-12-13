import { describe, expect, it, vi } from 'vitest';
import { snapshotQueue } from '../src/culling';
import {
  browserCullMarks,
  readCullPages,
  validateCullPage,
  type CullResponse,
} from '../src/library/cull-snapshot';
import type { Asset, AssetListResult } from '../src/model';

const item = (id: string, flag: Asset['flag']): Asset => ({
  id,
  flag,
  filename: id + '.jpg',
  size: 123,
  path: '/fixture/' + id + '.jpg',
  extension: 'jpg',
  library_id: 'lib',
  kind: 'raster',
  modified_at: '',
  rating: 0,
  metadata: {},
  availability: 'offline',
});
const rows = new Map<string, Asset>([
  ['a', item('a', 'reject')],
  ['b', item('b', 'none')],
  ['c', item('c', 'pick')],
]);

describe('frozen queue verification', () => {
  it('checks all ten thousand IDs using only sparse flags before review', async () => {
    const ids = Array.from({ length: 10000 }, (_, i) => 'p-' + i);
    const progress: number[] = [];
    const read = vi.fn(async (chunk: string[], details: boolean): Promise<CullResponse> => {
      expect(details).toBe(false);
      expect(chunk).toHaveLength(1000);
      return {
        checked: chunk.length,
        missing: [],
        marks: chunk.includes('p-9999') ? [{ id: 'p-9999', flag: 'pick' }] : [],
      };
    });
    const pass = await readCullPages(
      ids,
      false,
      read,
      () => true,
      (n) => progress.push(n),
    );
    expect(read).toHaveBeenCalledTimes(10);
    expect(read.mock.calls.flatMap(([part]) => part)).toEqual(ids);
    expect(progress.at(-1)).toEqual(10000);
    expect(pass?.items.size).toBe(0);
    expect([...pass!.flags]).toEqual([['p-9999', 'pick']]);
  });

  it('does not continue or publish an outdated page after a queue change', async () => {
    let active = true;
    const progress = vi.fn();
    const read = vi.fn(async (ids: string[]) => {
      active = false;
      return { checked: ids.length, missing: [], marks: [] };
    });
    const pass = await readCullPages(
      Array.from({ length: 1001 }, (_, i) => String(i)),
      true,
      read,
      () => active,
      progress,
    );
    expect(read).toHaveBeenCalledTimes(1);
    expect(pass).toBeUndefined();
    expect(progress).not.toHaveBeenCalled();
  });

  it('keeps offline metadata and respects the order of explicitly selected IDs', () => {
    const ids = ['c', 'b', 'a'];
    const summary = browserCullMarks(rows, { ids });
    expect(summary.items).toBeUndefined();
    const res = browserCullMarks(rows, { ids, include_items: true });
    const pass = validateCullPage(ids, res, true);
    expect([...pass.items.keys()]).toEqual(['c', 'a']);
    expect([...pass.flags]).toEqual([
      ['c', 'pick'],
      ['a', 'reject'],
    ]);
    expect(pass.items.get('c')?.availability).toBe('offline');
    expect(() => validateCullPage(ids, res, false)).toThrow(/不完整/);
  });

  it('rejects partial, stale, mismatched, duplicate and unrequested rows', () => {
    const ids = ['c', 'b', 'a'];
    const res = browserCullMarks(rows, { ids, include_items: true });
    const bad: Partial<CullResponse>[] = [
      { checked: 2 },
      { marks: [res.marks[0], res.marks[0]] },
      { marks: [{ id: 'a', flag: 'pick' }, res.marks[0]] },
      { marks: [{ id: 'outside', flag: 'pick' }] },
      { missing: ['c'] },
      { items: [rows.get('a')!, rows.get('a')!] },
      { items: [rows.get('a')!, { ...rows.get('c')!, size: -1 }] },
      { items: [rows.get('a')!, { ...rows.get('c')!, filename: '' }] },
      { items: undefined },
      { items: [] },
    ];
    for (const patch of bad) {
      expect(() => validateCullPage(ids, { ...res, ...patch }, true)).toThrow(/不完整/);
    }
    const changed = ['b', 'outside'];
    expect(() =>
      validateCullPage(changed, browserCullMarks(rows, { ids: changed }), false),
    ).toThrow(/移出图库/);
  });

  it('does not add a seed outside a frozen filter or accept gaps in the paged fallback', async () => {
    const list =
      (ids: string[], total = ids.length) =>
      async () =>
        ({
          items: ids.map((id) => rows.get(id)!),
          total,
          file_total: total,
        }) as AssetListResult;
    const strict = (source: ReturnType<typeof list>) =>
      snapshotQueue(source, 'lib', {}, 'a', undefined, undefined, undefined, true);
    expect(await strict(list(['b', 'c']))).toEqual(['b', 'c']);
    expect(await strict(list([]))).toEqual([]);
    await expect(strict(list(['b', 'b']))).rejects.toThrow();
    await expect(strict(list([], 1))).rejects.toThrow();
    await expect(strict(list(['c'], 100001))).rejects.toThrow();
  });
});
