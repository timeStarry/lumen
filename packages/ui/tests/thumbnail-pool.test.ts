import { expect, it, vi } from 'vitest';
import { createPreviewScheduler } from '../src/concurrency';
import {
  createThumbnailPool,
  thumbnailCovers,
  thumbnailIdentity,
  watchThumbnail,
} from '../src/library/thumbnail-pool';
import type { Asset } from '../src/model';

it('reuses a sharper grid tier within a single version and permission only', () => {
  const identity = 'camera:lib:photo:123:cached:4';
  const high = identity + ':t1024';
  const low = identity + ':t256';
  expect(thumbnailCovers(high, low)).toBe(true);
  expect(thumbnailCovers(high, identity + ':t512')).toBe(true);
  expect(thumbnailCovers(low, high)).toBe(false);
  expect(thumbnailCovers(high, low.replace('cached', 'render'))).toBe(false);
  expect(thumbnailCovers(high, low.replace(':4:', ':5:'))).toBe(false);
  expect(thumbnailCovers(identity + ':full', low)).toBe(false);
  const pool = createThumbnailPool();
  const large = flight(high).layer.image;
  pool.release(identity, high, large);
  pool.release(identity, low, flight(low).layer.image);
  expect(pool.take(identity, low)?.image).toBe(large);
  expect(pool.take(identity)).toBeUndefined();
});

function flight(key: string, pixels = 10) {
  const image = {
    isConnected: false,
    complete: true,
    naturalWidth: pixels,
    naturalHeight: 1,
    classList: { remove: vi.fn() },
  } as unknown as HTMLImageElement;
  let complete!: (image: HTMLImageElement) => void;
  let fail!: (reason: Error) => void;
  const request = new Promise<HTMLImageElement>((resolve, reject) => {
    complete = resolve;
    fail = reject;
  });
  return {
    layer: { key, image, request },
    resolve: () => complete(image),
    reject: () => fail(new Error('decode failed')),
  };
}

it('isolates cache-only permissions, libraries, file binding, edits and refresh versions', () => {
  const original = {
    id: 'one',
    library_id: 'A',
    path: 'local/photo.jpg',
    source_key: null,
  } as Asset;
  const base = thumbnailIdentity(original, false);
  expect(thumbnailIdentity({ ...original, rating: 5 }, false)).toEqual(base);
  expect(thumbnailIdentity(original, true).identity).not.toBe(base.identity);
  for (const patch of [
    { id: 'two' },
    { library_id: 'B' },
    { path: 'other/photo.jpg' },
    { source_key: 'photo.jpg' },
    { preview_revision: 1 },
    { source_revision: 2 },
    { crop: { x: 0, y: 0, width: 0.5, height: 1 } },
  ]) {
    expect(thumbnailIdentity({ ...original, ...patch }, false).identity).not.toBe(base.identity);
  }
});

it('never steals a connected layer or hands one pending decode to two owners', async () => {
  const pool = createThumbnailPool();
  const item = flight('photo:512');
  const layer = item.layer;
  pool.park('photo', layer);
  Object.assign(layer.image, { isConnected: true });
  expect(pool.resume(layer.key)).toBeUndefined();
  Object.assign(layer.image, { isConnected: false });
  expect(pool.resume('photo:256')).toBeUndefined();
  expect(pool.resume(layer.key)).toBe(layer);
  expect(pool.resume(layer.key)).toBeUndefined();
  item.resolve();
  await layer.request;
  expect(pool.take('photo')).toBeUndefined();
});

it('reuses the original dispatch through repeated scroll reversals without releasing its lane', async () => {
  const pool = createThumbnailPool();
  const run = createPreviewScheduler({ thumbnail: 1 });
  const item = flight('a:512');
  const oldOwners = vi.fn();
  const next = vi.fn(async () => 'next');
  const started = run(() => item.layer.request, { source: 'remote' });
  const waiting = run(next, { source: 'remote' });
  for (let i = 0; i < 100; i++) {
    watchThumbnail(item.layer, oldOwners);
    pool.park('a', item.layer);
    expect(pool.resume(item.layer.key)).toBe(item.layer);
  }
  pool.park('a', item.layer);
  await Promise.resolve();
  expect(next).not.toHaveBeenCalled();
  item.resolve();
  await started;
  await waiting;
  expect(oldOwners).not.toHaveBeenCalled();
  expect(next).toHaveBeenCalledTimes(1);
  expect(pool.resume(item.layer.key)).toBeUndefined();
  expect(pool.take('a', 'a:256')).toBeUndefined();
  expect(pool.take('a', 'a:512')?.image).toBe(item.layer.image);
  expect(pool.take('a')).toBeUndefined();
});

it('discarded failures cannot poison retries or delete the superseding request', async () => {
  const pool = createThumbnailPool();
  const first = flight('a:512');
  const next = flight(first.layer.key);
  pool.park('a', first.layer);
  pool.park('a', next.layer);
  first.reject();
  await expect(first.layer.request).rejects.toThrow('decode failed');
  expect(pool.resume(next.layer.key)).toBe(next.layer);
  pool.park('a', next.layer);
  next.reject();
  await expect(next.layer.request).rejects.toThrow('decode failed');
  expect(pool.resume(next.layer.key)).toBeUndefined();
  expect(pool.take('a')).toBeUndefined();
});

it('limits detached entries and accounts for late completions in the decoded pixel budget', async () => {
  const pool = createThumbnailPool(15, 2);
  const items = [flight('a'), flight('b'), flight('c')];
  for (const item of items) pool.park(item.layer.key, item.layer);
  expect(pool.resume('a')).toBeUndefined();
  for (const item of items) {
    item.resolve();
    await item.layer.request;
  }
  expect(pool.take('a')).toBeUndefined();
  expect(pool.take('b')).toBeUndefined();
  expect(pool.take('c')?.image).toBe(items[2].layer.image);
  const large = flight('oversized', 20);
  pool.park('large', large.layer);
  large.resolve();
  await large.layer.request;
  expect(pool.take('large')).toBeUndefined();
});
