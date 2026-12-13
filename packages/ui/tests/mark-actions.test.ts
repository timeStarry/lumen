import { describe, expect, it, vi } from 'vitest';
import { createMarkActions } from '../src/library/mark-actions';
import { createCatalogUpdates } from '../src/library/catalog-updates';
import { applyBrowserMarks } from '../src/library/marks';
import type { Asset } from '../src/model';
import { createUndoHistory } from '../src/undo';

function setup(count = 1) {
  const ids = Array.from({ length: count }, (_, i) => 'a' + i);
  const stored = new Map(ids.map((id, i) => [id, { id, rating: i % 6, flag: 'none' } as Asset]));
  const loaded = new Map(ids.slice(0, 200).map((id) => [id, { ...stored.get(id)! }]));
  const calls: { command: string; params: Record<string, unknown> }[] = [];
  const intercept = vi.fn(async (_params: Record<string, unknown>) => {});
  async function execute<T>(command: string, params: Record<string, unknown>) {
    calls.push({ command, params });
    await intercept(params);
    if (command === 'asset.mark_batch') {
      const selected = (params.ids as string[]).map((id) => stored.get(id)!);
      if (selected.length > 1000) throw new Error('too many');
      return applyBrowserMarks(selected, params) as T;
    }
    const item = stored.get(String(params.id))!;
    Object.assign(item, params);
    return { ...item } as T;
  }
  const error = vi.fn(),
    reload = vi.fn(async () => {}),
    history = createUndoHistory();
  const ctl = createMarkActions({
    ids: () => ids,
    get: (id) => loaded.get(id),
    execute,
    list: () => ({ library_id: 'library' }),
    patch: (changes) =>
      changes.forEach(({ id, ...fields }) => Object.assign(loaded.get(id)!, fields)),
    history,
    hud: vi.fn(),
    notice: vi.fn(),
    error,
    reload,
    refreshCounts: vi.fn(),
  });
  return { ctl, stored, loaded, intercept, calls, error, history, reload };
}

describe('catalog mark writes', () => {
  it('can undo every changed item over 10,000 even with only 200 rows loaded', async () => {
    const { ctl, stored, history, calls } = setup(10005);
    await ctl.stepSelectionRating(1);
    expect(calls).toHaveLength(11);
    expect(stored.get('a10004')?.rating).toBe(3);
    expect(stored.get('a5')?.rating).toBe(5);
    stored.get('a10004')!.flag = 'pick';
    await history.undo();
    expect(history.size).toBe(0);
    expect(stored.get('a10004')?.flag).toBe('pick');
    for (const [id, item] of stored) expect(item.rating).toBe(Number(id.slice(1)) % 6);
  });
  it('serializes quick ratings, keeps the later pending value visible and rebases on failure', async () => {
    const { ctl, stored, loaded, intercept, history, error } = setup();
    let fail!: () => void;
    intercept.mockImplementationOnce(
      () =>
        new Promise<void>((_, reject) => {
          fail = () => reject(new Error('只读'));
        }),
    );
    const first = ctl.rate(4);
    const second = ctl.rate(2);
    expect(loaded.get('a0')?.rating).toBe(2);
    await Promise.resolve();
    fail();
    await Promise.all([first, second]);
    expect(error).toHaveBeenCalledWith(expect.stringContaining('只读'));
    expect(loaded.get('a0')?.rating).toBe(2);
    expect(history.size).toBe(1);
    await history.undo();
    expect(stored.get('a0')?.rating).toBe(0);
  });
  it('backs out only committed chunks after an IO error', async () => {
    const { ctl, stored, loaded, intercept, history, error } = setup(2035);
    intercept.mockResolvedValueOnce().mockRejectedValueOnce(new Error('磁盘满'));
    await ctl.markSelection({ flag: 'reject' });
    expect(history.size).toBe(0);
    expect(error).toHaveBeenCalledWith(expect.stringContaining('磁盘满'));
    expect([...stored.values(), ...loaded.values()].every((item) => item.flag === 'none')).toBe(
      true,
    );
  });
  it('allows retry of a conflicted chunk without replaying undo for the other chunks', async () => {
    const { ctl, stored, calls, history } = setup(2050);
    await ctl.markSelection({ flag: 'pick' });
    stored.get('a1002')!.flag = 'reject';
    await expect(history.undo()).rejects.toThrow('E_CONFLICT');
    expect(history.size).toBe(1);
    expect(stored.get('a1')!.flag).toBe('none');
    expect(stored.get('a1002')!.flag).toBe('reject');
    stored.get('a1002')!.flag = 'pick';
    await history.undo();
    expect(calls).toHaveLength(7);
    expect(stored.get('a1002')!.flag).toBe('none');
  });
  it('undo of a single flag preserves a newer rating and rejects a newer flag', async () => {
    const { ctl, stored, history } = setup();
    await ctl.markSelection({ flag: 'pick' });
    Object.assign(stored.get('a0')!, { rating: 5, flag: 'reject' });
    await expect(history.undo()).rejects.toThrow('E_CONFLICT');
    expect(stored.get('a0')).toMatchObject({ rating: 5, flag: 'reject' });
    stored.get('a0')!.flag = 'pick';
    await history.undo();
    expect(stored.get('a0')).toMatchObject({ rating: 5, flag: 'none' });
  });
  it('uses the stored value for a single step even when another window changed the rating', async () => {
    const { ctl, loaded, stored, history, calls } = setup();
    stored.get('a0')!.rating = 3;
    await ctl.stepSelectionRating(1);
    expect(calls[0]).toEqual({
      command: 'asset.mark_batch',
      params: { ids: ['a0'], rating_delta: 1, return_changes: true },
    });
    expect(loaded.get('a0')?.rating).toBe(4);
    await history.undo();
    expect(stored.get('a0')?.rating).toBe(3);
    expect(loaded.get('a0')?.rating).toBe(3);
    stored.get('a0')!.rating = 5;
    await ctl.stepSelectionRating(1);
    expect(loaded.get('a0')?.rating).toBe(5);
    expect(history.size).toBe(0);
    stored.get('a0')!.rating = 1;
    await ctl.rate(5);
    await history.undo();
    expect(stored.get('a0')!.rating).toBe(1);
  });

  it('a slow list receives only newer fields, dropped when its reader settles', () => {
    const state = createCatalogUpdates();
    const row = { id: 'a', rating: 1, flag: 'none' } as Asset;
    const list = state.capture();
    state.record({ id: 'a', rating: 2 });
    const detail = state.capture();
    state.record({ id: 'a', flag: 'pick' });
    expect(list.apply(row)).toMatchObject({ rating: 2, flag: 'pick' });
    expect(detail.apply(row)).toMatchObject({ rating: 1, flag: 'pick' });
    list.release();
    detail.release();
    expect(list.apply(row)).toBe(row);
    expect(state.capture().apply(row)).toBe(row);
  });
});
