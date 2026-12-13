import { describe, expect, it, vi } from 'vitest';
import { applyBrowserMarks } from '../src/library/marks';
import type { Asset } from '../src/model';
import { createUndoHistory } from '../src/undo';
import { createViewerMarks } from '../src/viewer-marks';

const photo = (id: string, rating = 1): Asset => ({
  id,
  rating,
  flag: 'none',
  color_label: 'none',
  metadata: {},
  library_id: 'local',
  filename: id,
  path: '/' + id,
  extension: 'jpg',
  availability: 'available',
  kind: 'raster',
  size: 100,
  modified_at: '',
});

function gate() {
  let release!: () => void;
  const promise = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { promise, release };
}

type Params = Record<string, unknown>;
function setup(
  options: {
    paired?: boolean;
    beforeWrite?: (params: Params) => Promise<void>;
    beforeRead?: (command: string) => Promise<void>;
    publish?: () => Promise<void>;
  } = {},
) {
  const originals = [photo('jpeg'), photo('raw', 3)];
  if (options.paired) {
    originals[1].kind = 'raw';
    for (const item of originals)
      item.variants = originals.map(({ id, kind, extension, filename }) => ({
        id,
        kind,
        extension,
        filename,
      }));
  }
  const library = new Map(originals.map((asset) => [asset.id, asset]));
  const viewer = new Map(originals.map((asset) => [asset.id, { ...asset }]));
  const writes: Params[] = [];
  const history = createUndoHistory();
  const events: Asset[] = [];
  const errors: string[] = [];
  const revisit = vi.fn();
  const marks = createViewerMarks({
    history,
    get: (id) => viewer.get(id),
    currentId: () => 'jpeg',
    revisit,
    error: (message) => errors.push(message),
    patch: (updates) => {
      for (const update of updates) Object.assign(viewer.get(update.id)!, update);
    },
    publish: async (saved) => {
      events.push(saved);
      await options.publish?.();
    },
    async execute<T>(command: string, params: Params): Promise<T> {
      if (command === 'asset.mark_batch') {
        writes.push(params);
        await options.beforeWrite?.(params);
        const targets = options.paired
          ? originals
          : (params.ids as string[]).map((id) => library.get(id)!);
        return applyBrowserMarks(targets, params) as T;
      }
      if (command === 'asset.get' || command === 'asset.list') {
        const snapshot =
          command === 'asset.get'
            ? { ...library.get(String(params.id)) }
            : { items: originals.map((item) => ({ ...item })), total: originals.length };
        await options.beforeRead?.(command);
        return snapshot as T;
      }
      throw new Error('Unexpected command ' + command);
    },
  });
  return { library, viewer, marks, history, events, errors, writes, revisit };
}

describe('ordered viewer marks', () => {
  it('refreshes the file group after a review conflict without replacing unrelated local changes', async () => {
    const { library, viewer, marks } = setup({ paired: true });
    const shown = viewer.get('jpeg')!;
    shown.rating = 5;
    Object.assign(library.get('jpeg')!, { flag: 'pick', variants: undefined, size: 120 });
    expect(await marks.refreshFlags(['jpeg'])).toBe(true);
    expect(shown).toMatchObject({ flag: 'pick', size: 120, rating: 5 });
    expect(shown.variants).toBeUndefined();
  });

  it('uses the transactional rating delta and restores each paired member without touching other fields', async () => {
    const { library, viewer, marks, history, events, writes } = setup({ paired: true });
    library.get('jpeg')!.rating = 4; // An edit in a second window has not reached the viewer.
    await marks.submit('jpeg', { rating_delta: 1 }).done;
    expect(writes[0]).toEqual({ ids: ['jpeg'], rating_delta: 1, return_changes: true });
    expect(viewer.get('jpeg')!.rating).toBe(5);
    expect(viewer.get('raw')!.rating).toBe(4);
    library.get('raw')!.flag = 'reject';
    library.get('jpeg')!.color_label = 'blue';
    await history.undo();
    expect(writes[1]).toEqual({
      ids: ['jpeg'],
      restore: [
        { id: 'jpeg', before: { rating: 4 }, after: { rating: 5 } },
        { id: 'raw', before: { rating: 3 }, after: { rating: 4 } },
      ],
    });
    expect(viewer.get('jpeg')).toMatchObject({ rating: 4, color_label: 'blue' });
    expect(viewer.get('raw')).toMatchObject({ rating: 3, flag: 'reject' });
    expect(events.map(({ id }) => id)).toEqual(['jpeg', 'raw', 'jpeg', 'raw']);
  });

  it('does not partially undo a pair on conflict and leaves the receipt retryable', async () => {
    const { library, viewer, marks, history } = setup({ paired: true });
    await marks.submit('jpeg', { rating: 5 }).done;
    library.get('raw')!.rating = 2;
    await expect(history.undo()).rejects.toThrow('E_CONFLICT');
    expect(history.size).toBe(1);
    expect(library.get('jpeg')!.rating).toBe(5);
    expect(viewer.get('raw')!.rating).toBe(2);
    library.get('raw')!.rating = 5;
    await history.undo();
    expect(library.get('jpeg')!.rating).toBe(1);
    expect(library.get('raw')!.rating).toBe(3);
  });

  it('reserves an undo slot before I/O and waits for later keys on close', async () => {
    const hold = gate();
    const { library, viewer, marks, history, writes, revisit } = setup({
      beforeWrite: async (params) => {
        if (params.rating) await hold.promise;
      },
    });
    const first = marks.submit('jpeg', { rating: 5 }, { revisit: true });
    expect(viewer.get('jpeg')!.rating).toBe(5);
    const undo = history.undo();
    const closing = marks.flush();
    const last = marks.submit('raw', { flag: 'pick' });
    expect(viewer.get('raw')!.flag).toBe('pick');
    await Promise.resolve();
    expect(writes).toHaveLength(1);
    hold.release();
    expect(await closing).toBe(true);
    await Promise.all([first.done, undo, last.done]);
    expect(writes[1]).toHaveProperty('restore');
    expect(writes[2]).toMatchObject({ ids: ['raw'], flag: 'pick' });
    expect(library.get('jpeg')!.rating).toBe(1);
    expect(library.get('raw')!.flag).toBe('pick');
    expect(revisit).not.toHaveBeenCalled();
    expect(marks.pending()).toBe(false);
  });

  it('drops a failed write and its immediate undo without undoing the previous key', async () => {
    const { marks, viewer, history, errors, writes } = setup({
      beforeWrite: async (params) => {
        if (params.flag) throw new Error('read-only');
      },
    });
    await marks.submit('jpeg', { rating: 3 }).done;
    const flag = marks.submit('jpeg', { flag: 'pick' });
    const undo = history.undo();
    expect(await marks.flush()).toBe(false);
    expect(await flag.done).toBe(false);
    expect(await undo).toBeUndefined();
    expect(history.size).toBe(1);
    expect(writes).toHaveLength(2);
    expect(viewer.get('jpeg')).toMatchObject({ rating: 3, flag: 'none' });
    expect(errors[0]).toContain('read-only');
    await history.undo();
    expect(viewer.get('jpeg')!.rating).toBe(1);
  });

  it('replays subsequent deltas over the last saved rating after a failure', async () => {
    const { viewer, marks, history, events } = setup({
      beforeWrite: async (params) => {
        if (params.rating === 4) throw new Error('busy');
      },
    });
    const failed = marks.submit('jpeg', { rating: 4 });
    const next = marks.submit('jpeg', { rating_delta: 1 });
    expect(viewer.get('jpeg')!.rating).toBe(5);
    expect(await failed.done).toBe(false);
    await next.done;
    expect(viewer.get('jpeg')!.rating).toBe(2);
    expect(events.map(({ rating }) => rating)).toEqual([2]);
    expect(history.size).toBe(1);
  });

  it('drops empty receipts while refreshing stale UI and disambiguates a keyboard toggle', async () => {
    const { library, marks, viewer, history } = setup();
    library.get('jpeg')!.color_label = 'red';
    await marks.submit('jpeg', { color_label: 'red' }).done;
    expect(history.size).toBe(0);
    expect(viewer.get('jpeg')!.color_label).toBe('red');
    await marks.submit('jpeg', { color_label: 'red' }, { toggleColor: true }).done;
    expect(viewer.get('jpeg')!.color_label).toBe('none');
    await history.undo();
    expect(library.get('jpeg')!.color_label).toBe('red');
  });

  it('does not let stale strip and detail reads erase a later committed mark', async () => {
    const hold = gate();
    let reads = 0;
    const { marks } = setup({
      beforeRead: async () => {
        if (reads++ < 2) await hold.promise;
      },
    });
    const detail = marks.readAsset('jpeg');
    const strip = marks.readPage({});
    await marks.submit('jpeg', { color_label: 'yellow' }).done;
    hold.release();
    expect((await detail).color_label).toBe('yellow');
    expect((await strip).items[0].color_label).toBe('yellow');
  });

  it('keeps a committed change undoable when post-write reads or notifications fail', async () => {
    let failRead = true;
    const { marks, library, viewer, history, errors } = setup({
      beforeRead: async () => {
        if (failRead) throw new Error('refresh');
      },
      publish: async () => {
        throw new Error('offline');
      },
    });
    expect(await marks.submit('jpeg', { rating: 3 }).done).toBe(true);
    expect(viewer.get('jpeg')!.rating).toBe(3);
    expect(history.size).toBe(1);
    failRead = false;
    await history.undo();
    expect(history.size).toBe(0);
    expect(library.get('jpeg')!.rating).toBe(1);
    expect(errors.join(' ')).toMatch(/refresh.*offline/);
  });

  it('resolves a folder placeholder before writing and still respects immediate undo', async () => {
    const { marks, history, library, writes } = setup();
    const action = marks.submit('file:shot.jpg', { rating: 3 }, { resolveId: async () => 'jpeg' });
    await history.undo();
    expect(await action.done).toBe(true);
    expect(writes.map((write) => write.ids)).toEqual([['jpeg'], ['jpeg']]);
    expect(library.get('jpeg')!.rating).toBe(1);
  });
});
