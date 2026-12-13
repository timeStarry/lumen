import { expect, it, vi } from 'vitest';
import { createLibraryDirectory } from '../src/library/library-directory';
import { createXmpPolicy } from '../src/settings/xmp-policy';
import type { Library, XmpPolicy } from '../src/model';

it('a late startup error cannot replace the directory returned by a newer read', async () => {
  const existing: Library = { id: 'catalog', name: '图库', root: '/photos', created_at: '2026' };
  let reject!: (reason: Error) => void;
  let entries: Library[] = [];
  const read = vi
    .fn<() => Promise<Library[]>>()
    .mockImplementationOnce(
      () =>
        new Promise((_, fail) => {
          reject = fail;
        }),
    )
    .mockResolvedValueOnce([existing])
    .mockRejectedValueOnce(new Error('temporary'));
  const error = vi.fn();
  const directory = createLibraryDirectory({
    read,
    current: () => entries,
    accept: (value) => {
      entries = value;
    },
    error,
  });
  const older = directory.reload();
  await directory.reload();
  reject(new Error('stale'));
  await older;
  expect(directory.failure()).toBe('');
  expect(entries).toEqual([existing]);
  expect(error).not.toHaveBeenCalled();
  await directory.reload();
  expect(error).toHaveBeenCalledWith('temporary');
  expect(entries).toEqual([existing]);
});

it('an older service response or a failed update never enables remote XMP writes', async () => {
  const save = vi
    .fn<(value: XmpPolicy) => Promise<XmpPolicy>>()
    .mockRejectedValueOnce(new Error('read only'))
    .mockResolvedValueOnce({ auto_write: true });
  const state = createXmpPolicy({ read: async () => ({ auto_write: true }), save });
  await state.set('remote_auto_write', true);
  expect(save).not.toHaveBeenCalled();
  await state.load();
  expect(state.policy()?.remote_auto_write).toBe(false);
  const writing = state.set('remote_auto_write', true);
  expect(state.busy()).toBe(true);
  await state.set('auto_write', false);
  await writing;
  expect(save).toHaveBeenCalledTimes(1);
  expect(state.policy()).toEqual({ auto_write: true, remote_auto_write: false });
  expect(state.error()).toContain('read only');
  await state.set('remote_auto_write', true);
  expect(state.policy()?.remote_auto_write).toBe(false);
  expect(state.error()).toContain('应用版本');
});
