import { createRoot } from 'solid-js';
import { describe, expect, it, vi } from 'vitest';
import type { ImportBatch, Library } from '../src/model';
import { createUndoHistory } from '../src/undo';
import { groupOf, inWork, workLibrary, workList, workScope } from '../src/workflow/model';
import { createWorkStore } from '../src/workflow/store';
import type { Workflow } from '../src/workflow/types';

const library = { id: 'a', name: '照片', root: 'C:/photos', created_at: '' } satisfies Library;
const one: Workflow = {
  id: '1',
  name: '交片',
  library_id: 'a',
  library_name: '照片',
  folder: '旅行/海边',
  stages: ['选片', '精修', '交付'],
  completed: 0,
  archived: false,
  revision: 1,
  source_unavailable: false,
  created_at: '',
  updated_at: '',
};
const two = { ...one, id: '2', name: '个人作品集', stages: ['挑选', '打印'] };

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((ok, no) => {
    resolve = ok;
    reject = no;
  });
  return { promise, resolve, reject };
}

function catalog() {
  const rows = new Map([one, two].map((item) => [item.id, item]));
  const history = createUndoHistory();
  const execute = vi.fn(async (command: string, params: Record<string, unknown>) => {
    if (command === 'workflow.list') return { items: [...rows.values()] };
    const { id, expected_revision, ...patch } = params;
    const fresh = command === 'workflow.create';
    const old = rows.get(String(id)) ?? one;
    if (!fresh && expected_revision !== old.revision) throw Error('版本冲突');
    const work = {
      ...old,
      ...patch,
      id: fresh ? '3' : old.id,
      revision: fresh ? 1 : old.revision + 1,
    };
    rows.set(work.id, work);
    return work;
  });
  const error = vi.fn();
  const store = createWorkStore({
    history,
    execute: (cmd, args) => execute(cmd, args) as never,
    active: () => true,
    beforeRead: () => Promise.resolve(),
    error,
  });
  return { rows, store, history, execute, error };
}

describe('work sources and manual progress', () => {
  it('keeps the stage of each work independent of the same photo marks', async () => {
    const { rows, store, history } = createRoot(catalog);
    await store.reload();
    await store.update(one, { completed: 1 });
    expect(rows.get('2')?.completed).toBe(0);
    await store.update(rows.get('1')!, { completed: 2 });
    await store.update(two, { completed: 1 });
    await history.undo();
    expect(rows.get('2')?.completed).toBe(0);
    await history.undo();
    await history.undo();
    expect(rows.get('1')).toMatchObject({ completed: 0, revision: 5 });
  });

  it('allows undo before a pending write resolves and rolls failures back', async () => {
    const { store, history, execute, rows, error } = createRoot(catalog);
    await store.reload();
    const job = deferred<Workflow>();
    execute.mockImplementationOnce(() => job.promise);
    const save = store.update(one, { completed: 1 });
    expect(store.items()[0].completed).toBe(1);
    const undo = history.undo();
    rows.set('1', { ...one, completed: 1, revision: 2 });
    job.resolve(rows.get('1')!);
    await Promise.all([save, undo]);
    expect(rows.get('1')?.completed).toBe(0);
    execute.mockRejectedValueOnce(new Error('无法保存'));
    await store.update(two, { completed: 1 });
    expect(error).toHaveBeenCalledWith('无法保存');
    expect(store.items().find((w) => w.id === two.id)?.completed).toBe(0);
    expect(history.size).toBe(0);
  });

  it('undo cannot cross another writer’s revision, even after new local edits', async () => {
    const { rows, store, history } = createRoot(catalog);
    await store.reload();
    await store.update(one, { completed: 1 });
    rows.set('1', { ...one, revision: 3, name: 'changed', completed: 1 });
    await store.reload();
    await store.update(rows.get('1')!, { completed: 2 });
    await history.undo();
    await expect(history.undo()).rejects.toThrow(/其他位置/);
    expect(rows.get('1')).toMatchObject({ revision: 5, name: 'changed', completed: 1 });
  });

  it('archives on undo of creation and preserves the work, with no file operations', async () => {
    const { store, history, rows, execute } = createRoot(catalog);
    await store.reload();
    const values = { name: '第三项', library_id: 'a', stages: ['选片'] };
    const work = await store.save({ mode: 'create' }, values);
    await store.save({ mode: 'edit', work }, { ...values, name: '改名' });
    await history.undo();
    await history.undo();
    expect(rows.get(work.id)).toMatchObject({ archived: true, name: values.name });
    expect(execute.mock.calls.every(([cmd]) => cmd.startsWith('workflow.'))).toBe(true);
  });

  it('ignores superseded list reads and does not restore a suspended workspace', async () => {
    const { store, execute } = createRoot(catalog);
    const job = deferred<{ items: Workflow[] }>();
    execute.mockImplementationOnce(() => job.promise);
    const stale = store.reload();
    await store.reload();
    job.resolve({ items: [] });
    await stale;
    expect(store.items()).toHaveLength(2);
    const leaving = store.reload();
    store.suspend();
    await leaving;
    expect(store.ready()).toBe(false);
  });

  it.each([true, false])(
    'preserves a newer selection when a late write settles (saved=%s)',
    async (ok) => {
      const { store, execute, rows } = createRoot(catalog);
      await store.reload();
      const job = deferred<Workflow>();
      execute.mockImplementationOnce(() => job.promise);
      const writing = store.update(one, { completed: 1 });
      store.choose(two.id);
      store.setQuery('个人');
      if (ok) {
        rows.set(one.id, { ...one, completed: 1, revision: 2 });
        job.resolve(rows.get(one.id)!);
      } else job.reject(new Error('未保存'));
      await writing;
      expect(store.query()).toBe('个人');
      expect(store.current()?.id).toBe(two.id);
      expect(store.items().find((w) => w.id === one.id)?.completed).toBe(ok ? 1 : 0);
    },
  );

  it('keeps an open intent across a focus check, while selecting another work cancels it', async () => {
    const { store, execute } = createRoot(catalog);
    await store.reload();
    const enter = vi.fn();
    for (const switchWork of [false, true]) {
      store.choose(one.id);
      const job = deferred<Workflow>();
      execute.mockImplementationOnce(() => job.promise);
      const reading = store.open(one, enter);
      await store.reload(false);
      if (switchWork) store.choose(two.id);
      job.resolve(one);
      await reading;
      expect(store.opening()).toBe(false);
      expect(enter).toHaveBeenCalledExactlyOnceWith(one);
    }
  });

  it('carries a pending photo refresh into the succeeding lightweight focus read', async () => {
    const { store, execute } = createRoot(catalog);
    await store.reload();
    const initial = store.version();
    const job = deferred<{ items: Workflow[] }>();
    execute.mockImplementationOnce(() => job.promise);
    const stale = store.reload();
    await store.reload(false);
    job.resolve({ items: [] });
    await stale;
    expect(store.version()).toBe(initial + 1);
    await store.reload(false);
    expect(store.version()).toBe(initial + 1);
  });

  it('filters ten thousand jobs with no query or photo enumeration per row', () => {
    const many = Array.from({ length: 10000 }, (_, n) => ({ ...one, name: 'Event ' + n }));
    const result = workList(many, 'pending', ' EVENT 9999 ');
    expect(result.counts.pending).toBe(10000);
    expect(result.rows).toHaveLength(1);
    expect(workList([one, two], 'pending', '海边').rows).toHaveLength(2);
    const batch = { id: 'job', started_at: '2026-12-13T12:30:00' } as ImportBatch;
    const linked = { ...one, folder: undefined, import_batch_id: 'job', batch };
    expect(workList([one, linked], 'pending', '2026/12/13').rows).toEqual([linked]);
    expect(workList([one, linked], 'pending', '12:30').rows).toEqual([linked]);
    expect(groupOf({ ...one, completed: 3 })).toBe('done');
    expect(groupOf({ ...one, completed: 3, archived: true })).toBe('archived');
  });

  it('fails closed for stale, hidden, mismatched and ambiguous sources', () => {
    expect(workLibrary({ ...one, source_unavailable: true }, [library])).toBeUndefined();
    expect(workLibrary(one, [{ ...library, hidden: true }])).toBeUndefined();
    const batch = { id: 'old', library_id: library.id } as ImportBatch;
    const linked = { ...one, folder: undefined, import_batch_id: batch.id, batch };
    expect(workLibrary(linked, [library])).toBe(library);
    expect(workLibrary({ ...linked, batch: undefined }, [library])).toBeUndefined();
    expect(workLibrary({ ...linked, folder: '旅行' }, [library])).toBeUndefined();
    expect(
      workLibrary({ ...linked, batch: { ...batch, library_id: 'b' } }, [library]),
    ).toBeUndefined();
    expect(workScope(linked)).toEqual({ library_id: 'a', import_batch_id: 'old' });
    expect(inWork(one, { library_id: 'a', folder: '旅行' })).toBe(false);
    expect(inWork(one, { ...workScope(one), review_state: 'pick' })).toBe(true);
  });
});
