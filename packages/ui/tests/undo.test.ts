import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createUndoHistory, groupMarks, markHudText, UNDO_TOAST_MS } from '../src/undo';

describe('undo history', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('undoes the latest action first', async () => {
    const history = createUndoHistory();
    const order: string[] = [];
    history.push({ label: 'a', revert: async () => void order.push('a') });
    history.push({ label: 'b', revert: async () => void order.push('b') });
    await history.undo();
    await history.undo();
    expect(order).toEqual(['b', 'a']);
    expect(await history.undo()).toBeUndefined();
  });

  it('offers a toast for ten seconds, and undoing that entry closes it', async () => {
    const history = createUndoHistory();
    const trash = { label: 'trash', revert: async () => undefined, toast: true };
    history.push(trash);
    expect(history.offer()).toBe(trash);
    vi.advanceTimersByTime(UNDO_TOAST_MS - 1);
    expect(history.offer()).toBe(trash);
    vi.advanceTimersByTime(1);
    expect(history.offer()).toBeUndefined();
    // Ctrl+Z still works after the toast has gone.
    expect(await history.undo()).toBe(trash);
  });

  it('the toast button undoes its own entry even when a later mark exists', async () => {
    const history = createUndoHistory();
    const order: string[] = [];
    const trash = { label: 'trash', revert: async () => void order.push('trash'), toast: true };
    history.push(trash);
    history.push({ label: 'rate', revert: async () => void order.push('rate') });
    await history.undo(trash);
    expect(order).toEqual(['trash']);
    expect(history.offer()).toBeUndefined();
    await history.undo();
    expect(order).toEqual(['trash', 'rate']);
  });

  it('keeps only the most recent entries within its limit', async () => {
    const history = createUndoHistory(2);
    const order: string[] = [];
    for (const label of ['a', 'b', 'c'])
      history.push({ label, revert: async () => void order.push(label) });
    expect(history.size).toBe(2);
    await history.undo();
    await history.undo();
    expect(await history.undo()).toBeUndefined();
    expect(order).toEqual(['c', 'b']);
  });

  it('bounds retained members, preserves an oversized last action and expires an evicted toast', async () => {
    const history = createUndoHistory(10, 4);
    const revert = vi.fn(async () => {});
    history.push({ label: 'a', toast: true, ids: ['1', '2'], revert });
    history.push({ label: 'b', weight: 3, revert });
    expect(history.size).toBe(1);
    expect(history.offer()).toBeUndefined();
    history.push({ label: 'c', weight: 9, revert });
    expect(history.size).toBe(1);
    expect((await history.undo())?.label).toBe('c');
  });

  it('remove drops a failed action without reverting it', async () => {
    const history = createUndoHistory();
    let reverted = false;
    const entry = { label: 'x', toast: true, revert: async () => void (reverted = true) };
    history.push(entry);
    history.remove(entry);
    expect(history.size).toBe(0);
    expect(history.offer()).toBeUndefined();
    expect(reverted).toBe(false);
  });

  it('retries in the library when the viewer closes during an undo', async () => {
    const history = createUndoHistory();
    let fail!: () => void;
    const viewer = vi.fn(
      () =>
        new Promise<void>((_, reject) => {
          fail = () => reject(new Error('offline'));
        }),
    );
    const library = vi.fn(async () => {});
    const entry = { label: 'viewer mark', revert: viewer };
    history.push(entry);
    const pending = history.undo();
    history.transfer(new WeakMap([[entry, library]]));
    fail();
    await expect(pending).rejects.toThrow('offline');
    await history.undo();
    expect(viewer).toHaveBeenCalledOnce();
    expect(library).toHaveBeenCalledOnce();
    expect(history.size).toBe(0);
  });

  it('a rejected write never blocks the next accepted action in the same window', async () => {
    const history = createUndoHistory();
    const order: string[] = [];
    const first = history.ordered(async () => {
      order.push('grid');
      await Promise.resolve();
      order.push('failure');
      throw new Error('readonly');
    });
    const second = history.ordered(async () => {
      order.push('viewer');
    });
    await expect(first).rejects.toThrow('readonly');
    await second;
    expect(order).toEqual(['grid', 'failure', 'viewer']);
  });

  it('a failed revert stays available to retry', async () => {
    const history = createUndoHistory();
    let fail = true;
    history.push({
      label: 'x',
      revert: async () => {
        if (fail) throw new Error('offline');
      },
    });
    await expect(history.undo()).rejects.toThrow('offline');
    expect(history.size).toBe(1);
    fail = false;
    await history.undo();
    expect(history.size).toBe(0);
  });
});

describe('undo history housekeeping', () => {
  it('forgets marks of trashed photos but keeps the Trash entry itself', async () => {
    const history = createUndoHistory();
    const trash = { label: 'trash', revert: async () => undefined, toast: true, ids: ['a'] };
    history.push({ label: 'mark a', ids: ['a'], revert: async () => undefined });
    history.push({ label: 'mark b', ids: ['b'], revert: async () => undefined });
    history.push(trash);
    history.forget(new Set(['a']));
    expect(history.size).toBe(2);
    expect(history.peek()).toBe(trash);
  });
});

describe('mark helpers', () => {
  it('groups previous marks into batch calls of identical values', () => {
    const groups = groupMarks([
      { id: 'a', rating: 3, flag: 'none' },
      { id: 'b', rating: 0, flag: 'pick' },
      { id: 'c', rating: 3, flag: 'none' },
    ]);
    expect(groups).toEqual([
      { ids: ['a', 'c'], rating: 3, flag: 'none' },
      { ids: ['b'], rating: 0, flag: 'pick' },
    ]);
    expect(
      groupMarks(
        Array.from({ length: 2500 }, (_, i) => ({ id: `${i}`, rating: 1, flag: 'none' })),
      ).map((g) => g.ids.length),
    ).toEqual([1000, 1000, 500]);
  });
  it('describes marks for the HUD', () => {
    expect(markHudText({ rating: 3 })).toBe('★★★  3');
    expect(markHudText({ rating: 0 })).toBe('清除星级');
    expect(markHudText({ flag: 'reject' })).toBe('淘汰');
  });
});

it('deferring one conflicted mark preserves an expired trash receipt and the retry', async () => {
  vi.useFakeTimers();
  try {
    const history = createUndoHistory();
    const restore = vi.fn(async () => {});
    const conflict = new Error('conflict');
    const trash = { label: 'trash', toast: true, revert: restore };
    const mark = {
      label: 'stars',
      revert: vi.fn().mockRejectedValueOnce(conflict).mockResolvedValueOnce(undefined),
    };
    history.push(trash);
    vi.advanceTimersByTime(UNDO_TOAST_MS);
    history.push(mark);
    expect(history.offer()).toBeUndefined();
    expect(history.deferFailed(mark)).toBe(false);
    await expect(history.undo()).rejects.toBe(conflict);
    expect(history.failure()?.canDefer).toBe(true);
    expect(history.deferFailed(trash)).toBe(false);
    expect(history.deferFailed(mark)).toBe(true);
    expect(history.peek()).toBe(trash);
    expect(history.size).toBe(2);
    expect(restore).not.toHaveBeenCalled();
    expect(await history.undo()).toBe(trash);
    expect(restore).toHaveBeenCalledOnce();
    expect(await history.undo()).toBe(mark);
    expect(mark.revert).toHaveBeenCalledTimes(2);
    expect(history.failure()).toBeUndefined();
  } finally {
    vi.useRealTimers();
  }
});

it('an expired failure notice cannot change a replacement entry or a new window history', async () => {
  const history = createUndoHistory(1);
  const entry = { label: 'mark', revert: vi.fn().mockRejectedValue(new Error('offline')) };
  history.push(entry);
  await expect(history.undo()).rejects.toThrow('offline');
  expect(history.failure()?.canDefer).toBe(false);
  history.dismissFailure();
  expect(history.size).toBe(1);
  await expect(history.undo()).rejects.toThrow('offline');
  const newer = { label: 'flag', revert: vi.fn() };
  history.push(newer);
  expect(history.failure()).toBeUndefined();
  expect(history.deferFailed(entry)).toBe(false);
  expect(history.peek()).toBe(newer);
  history.clear();
  expect(history.peek()).toBeUndefined();
  expect(history.pending()).toBe(false);
});

it('rapid undo pins distinct entries while a restore waits and never takes a newer edit', async () => {
  const history = createUndoHistory();
  const order: string[] = [];
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  for (const label of ['first', 'second', 'restore']) {
    history.push({
      label,
      revert: async () => {
        order.push(label);
        if (label === 'restore') await held;
      },
    });
  }
  const jobs = [history.undo(), history.undo(), history.undo()];
  expect(history.peek()).toBeUndefined();
  expect(history.undoing()).toBe(true);
  history.push({ label: 'later', revert: async () => void order.push('later') });
  expect(order).toEqual(['restore']);
  release();
  await Promise.all(jobs);
  expect(order).toEqual(['restore', 'second', 'first']);
  expect(history.peek()?.label).toBe('later');
  expect(history.undoing()).toBe(false);
});

it('a failed restore pauses a rapid undo sequence before any earlier write', async () => {
  const history = createUndoHistory();
  const earlier = { label: 'trash', toast: true, revert: vi.fn(async () => {}) };
  const failing = { label: 'restore', revert: vi.fn().mockRejectedValue(new Error('occupied')) };
  history.push(earlier);
  history.push(failing);
  const first = history.undo();
  const next = history.undo();
  await expect(first).rejects.toThrow('occupied');
  expect(await next).toBeUndefined();
  expect(history.size).toBe(2);
  expect(history.peek()).toBe(failing);
  expect(earlier.revert).not.toHaveBeenCalled();
  expect(history.failure()?.entry).toBe(failing);
  expect(history.offer()).toBe(earlier);
  expect(history.deferFailed(failing)).toBe(true);
  expect(await history.undo()).toBe(earlier);
  expect(history.offer()).toBeUndefined();
});
