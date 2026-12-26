import { beforeEach, expect, it, vi } from 'vitest';
import { execute } from '../src/api';
import { trashReview } from '../src/library/trash-review';
import {
  exportOriginalUnique,
  exportUnique,
  isNameCollision,
  isRemovableTrashError,
  restorePhotos,
  trashPhotos,
  trashSummary,
} from '../src/photo-actions';

vi.mock('../src/api', () => ({ execute: vi.fn() }));
const send = vi.mocked(execute);
beforeEach(() => send.mockReset());

it('a filesystem error stops immediately even if the message also contains the word E_EXISTS', async () => {
  const error = { code: 'E_EXISTS_OR_IO', message: 'E_EXISTS_OR_IO: denied' };
  for (const exportFile of [exportOriginalUnique, exportUnique]) {
    send.mockRejectedValueOnce(error);
    await expect(exportFile('photo', '/exports', 'test.jpg')).rejects.toBe(error);
  }
  expect(send).toHaveBeenCalledTimes(2);
  expect(isNameCollision({ code: 'E_IO', message: 'E_EXISTS: unrelated text' })).toBe(false);
  expect(isNameCollision(new Error('E_EXISTS: taken'))).toBe(true);
  expect(isNameCollision(new Error('路径包含 E_EXISTS: /'))).toBe(false);
});

it('only an actual collision tries the next name', async () => {
  send
    .mockRejectedValueOnce({ code: 'E_EXISTS', message: '文件存在' })
    .mockResolvedValueOnce({ path: 'ok' });
  await exportOriginalUnique('photo', '/exports', 'test.jpg');
  expect(send.mock.calls[1][1]).toMatchObject({ destination: '/exports/test-2.jpg' });
});

it('keeps undo ids if a later trash or restore chunk throws', async () => {
  const ids = Array.from({ length: 1500 }, (_, i) => String(i));
  send
    .mockResolvedValueOnce({ trashed: ids.slice(0, 1000), failed: [] })
    .mockRejectedValueOnce(new Error('offline'));
  const moved = await trashPhotos(ids);
  expect(moved.trashed).toHaveLength(1000);
  expect(moved.failed).toHaveLength(500);
  send
    .mockResolvedValueOnce({ restored: ids.slice(0, 1000), failed: [] })
    .mockRejectedValueOnce(new Error('offline'));
  const result = await restorePhotos(ids);
  expect(result.restored).toHaveLength(1000);
  expect(result.failed[0]).toMatchObject({ id: '1000', message: 'offline' });
});

it('passes the current batch of action tokens when restoring photos, including pair members', async () => {
  const ids = Array.from({ length: 1001 }, (_, i) => String(i));
  const tokens = Object.fromEntries(ids.map((id) => [id, 'operation-' + id]));
  send
    .mockResolvedValueOnce({
      trashed: ids.slice(0, 1000),
      tokens: Object.fromEntries(Object.entries(tokens).slice(0, 1000)),
      failed: [],
    })
    .mockResolvedValueOnce({
      trashed: ['1000', 'pair'],
      tokens: { 1000: tokens['1000'], pair: 'pair-operation' },
      failed: [],
    });
  const result = await trashPhotos(ids);
  send
    .mockResolvedValueOnce({ restored: ids.slice(0, 1000), failed: [] })
    .mockResolvedValueOnce({ restored: ['1000', 'pair'], failed: [] });
  await restorePhotos(result.trashed, result.tokens);
  expect(send).toHaveBeenLastCalledWith('asset.restore', {
    ids: ['1000', 'pair'],
    expected: { 1000: 'operation-1000', pair: 'pair-operation' },
  });
});

it('counts each reviewed physical file once, handles a JPEG representative and excludes a missing companion', () => {
  const jpeg = { id: 'j', filename: 'a.jpg', extension: 'jpg', kind: 'raster' as const, size: 10 };
  const raw = { id: 'r', filename: 'a.nef', extension: 'nef', kind: 'raw' as const, size: 300 };
  const variants = [raw, jpeg];
  const pair = trashReview([{ ...jpeg, variants }]);
  expect(pair).toMatchObject({ bytes: 310, files: 2, unknown: 0, paired: true });
  expect(pair.members.get('j')).toEqual(['j', 'r']);
  expect(
    trashReview([
      { ...jpeg, variants },
      { ...raw, variants },
    ]).bytes,
  ).toBe(310);
  const single = trashReview([{ ...jpeg, variants: [jpeg, { ...raw, missing: true }] }]);
  expect(single).toMatchObject({ bytes: 10, files: 1, unknown: 0, paired: false });
  expect(single.key).not.toBe(pair.key);
  const changed = trashReview([
    { ...jpeg, variants: [jpeg, { ...raw, id: 'other', size: undefined }] },
  ]);
  expect(changed.key).not.toBe(pair.key);
  expect(changed.unknown).toBe(1);
});

it('sends only the reviewed file groups in the current chunk and never drops the condition', async () => {
  const photos = Array.from({ length: 1001 }, (_, index) => ({ id: String(index), size: 12 }));
  const review = trashReview(photos);
  review.members.set('1000', ['1000', 'raw-1000']);
  send.mockResolvedValue({ trashed: [], failed: [] });
  await trashPhotos(review.ids, review);
  expect(Object.keys(send.mock.calls[0][1]?.expected_members as object)).toHaveLength(1000);
  expect(send).toHaveBeenLastCalledWith('asset.trash', {
    ids: ['1000'],
    expected_flag: 'reject',
    expected_members: { 1000: ['1000', 'raw-1000'] },
  });
});

it('forwards permanent delete flag and detects E_REMOVABLE_TRASH cleanly', async () => {
  send.mockResolvedValueOnce({ trashed: ['a', 'b'], tokens: {}, failed: [], permanent: true });
  const perm = await trashPhotos(['a'], { companions: new Map([['a', 'b']]) }, { permanent: true });
  expect(send).toHaveBeenLastCalledWith('asset.trash', {
    ids: ['a'],
    permanent: true,
    expected_members: { a: ['a', 'b'] },
  });
  expect(trashSummary(perm)).toEqual({ notice: '已永久删除 2 个文件（无法恢复）。' });

  const removableErr = {
    trashed: [],
    failed: [{ id: 'a', message: 'E_REMOVABLE_TRASH: 此文件位于移动磁盘（无系统回收站），原片未移动。' }],
  };
  expect(isRemovableTrashError(removableErr)).toBe(true);
  expect(trashSummary(removableErr).error).toContain('移动磁盘');
});
