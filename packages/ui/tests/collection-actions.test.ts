import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createCollectionActions } from '../src/library/collection-actions';
import type { Asset, Collection } from '../src/model';

const manual: Collection = {
  id: 'one',
  library_id: 'A',
  name: '精修',
  kind: 'manual',
  item_count: 3,
  created_at: '2026-01-01',
};
const smart: Collection = {
  ...manual,
  id: 'rule',
  name: '旗标',
  kind: 'smart',
  rules: { flag: 'pick' },
};

function gate<T>() {
  let release!: (value: T) => void;
  const response = new Promise<T>((resolve) => {
    release = resolve;
  });
  return { response, release };
}

function setup() {
  const rpc = vi.fn<(command: string, params: Record<string, unknown>) => Promise<unknown>>(
    async () => [],
  );
  const state = { library: 'A', selection: ['one', 'two'] };
  const notice = vi.fn(),
    error = vi.fn(),
    refreshGrid = vi.fn();
  const port = {
    library: () => state.library,
    active: () => true,
    selected: () => state.selection,
    afterSelection: (action: () => void) => action(),
    clearFolder: vi.fn(),
    notice,
    error,
    refreshGrid,
    execute: <T>(command: string, params: Record<string, unknown>) =>
      rpc(command, params) as Promise<T>,
  };
  const actions = createCollectionActions(port);
  return { actions, state, rpc, notice, error, refreshGrid, port };
}

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

describe('selection and collection receipts', () => {
  it('freezes the full selection, uses one atomic request and reports the actual displayed count', async () => {
    const { actions, state, rpc, notice } = setup();
    state.selection = Array.from({ length: 100_000 }, (_, i) => String(i));
    actions.pick();
    state.selection.length = 1;
    rpc.mockResolvedValueOnce({ ...manual, item_count: 99_998 });
    await actions.picker()!.create('精修');
    expect(rpc).toHaveBeenCalledTimes(1);
    const [command, params] = rpc.mock.calls[0];
    expect(command).toBe('collection.create');
    expect(params.asset_ids).toHaveLength(100_000);
    expect((params.asset_ids as string[]).at(-1)).toBe('99999');
    expect(notice).toHaveBeenCalledWith(expect.stringContaining('99998 张照片'));
    expect(actions.picker()).toBeUndefined();
  });

  it('defers the editor until Ctrl+A settles and respects an explicit empty manual collection', async () => {
    const { actions, state, rpc, port } = setup();
    let apply!: () => void;
    port.afterSelection = (run) => {
      apply = run;
    };
    actions.edit('manual');
    expect(actions.editor()).toBeUndefined();
    state.selection = Array.from({ length: 2300 }, (_, i) => String(i));
    apply();
    expect(actions.editor()?.count).toBe(2300);
    state.selection = ['other'];
    rpc.mockResolvedValueOnce({ ...manual, item_count: 0 });
    await actions.editor()!.save({ kind: 'manual', name: '精修', includeSelection: false });
    expect(rpc.mock.calls[0][1]).not.toHaveProperty('asset_ids');
  });

  it('keeps an oversized selection and a failed request available without partial writes', async () => {
    const { actions, state, rpc, notice } = setup();
    state.selection = Array.from({ length: 100_001 }, (_, i) => String(i));
    actions.pick();
    await expect(actions.picker()!.add(manual)).rejects.toThrow('100,000');
    expect(rpc).not.toHaveBeenCalled();
    expect(state.selection).toHaveLength(100_001);
    actions.picker()!.close();
    state.selection = ['one'];
    actions.pick();
    rpc.mockRejectedValueOnce(new Error('write failed'));
    await expect(actions.picker()!.add(manual)).rejects.toThrow('write failed');
    expect(actions.picker()?.count).toBe(1);
    expect(notice).not.toHaveBeenCalled();
  });

  it('distinguishes RAW+JPEG file changes from photo totals and does not claim a duplicate add', async () => {
    const { actions, rpc, notice, state, refreshGrid } = setup();
    state.selection = ['pair'];
    actions.pick();
    rpc.mockResolvedValueOnce({ added: 2, collection: manual });
    await actions.picker()!.add(manual);
    expect(notice).toHaveBeenLastCalledWith(expect.stringMatching(/2 个文件.*3 张照片/));
    actions.pick();
    rpc.mockResolvedValueOnce({ added: 0, collection: manual });
    await actions.picker()!.add(manual);
    expect(notice).toHaveBeenLastCalledWith(expect.stringContaining('已在'));
    actions.setCollectionId('one');
    rpc.mockResolvedValueOnce({ removed: 2, collection: { ...manual, item_count: 2 } });
    await actions.remove();
    expect(notice).toHaveBeenLastCalledWith(expect.stringMatching(/2 个文件.*2 张照片/));
    expect(refreshGrid).toHaveBeenCalledOnce();
  });

  it('never treats an empty or mismatched receipt as an acknowledged selection', async () => {
    const { actions, rpc, notice, error } = setup();
    actions.pick();
    rpc.mockResolvedValueOnce({ ...manual, item_count: 0 });
    await actions.picker()!.create('精修');
    expect(error).toHaveBeenCalledWith(expect.stringContaining('未显示'));
    actions.pick();
    rpc.mockResolvedValueOnce({ added: 2, collection: { ...manual, library_id: 'B' } });
    await expect(actions.picker()!.add(manual)).rejects.toThrow('核对');
    expect(actions.collections()[0].library_id).toBe('A');
    expect(notice).not.toHaveBeenCalled();
  });

  it('leaves the original grid intact when an older service creates only the empty collection', async () => {
    const { actions, state, rpc, error, notice } = setup();
    actions.setCollectionId('source');
    actions.edit('manual');
    state.selection = ['new'];
    rpc.mockResolvedValueOnce({ ...manual, item_count: 0 });
    await actions.editor()!.save({ kind: 'manual', name: '精修', includeSelection: true });
    expect(rpc.mock.calls[0][1].asset_ids).toEqual(['one', 'two']);
    expect(actions.collectionId()).toBe('source');
    expect(actions.collections()[0].id).toBe('one');
    expect(notice).not.toHaveBeenCalled();
    expect(error).toHaveBeenCalledWith(expect.stringContaining('未显示'));
  });

  it('protects invalid rules, then refreshes the open collection when its id stays the same', async () => {
    const { actions, rpc, refreshGrid } = setup();
    const broken = { ...smart, rules: null, rule_error: '旧规则无法读取' };
    actions.setCollectionId(smart.id);
    actions.edit('smart', broken);
    const form = { kind: 'smart' as const, name: '旗标', includeSelection: false };
    await expect(actions.editor()!.save({ ...form, rules: {} })).rejects.toThrow('筛选条件');
    expect(rpc).not.toHaveBeenCalled();
    rpc.mockResolvedValueOnce(smart);
    await actions.editor()!.save({ ...form, rules: smart.rules! });
    expect(rpc).toHaveBeenCalledWith('collection.update', {
      id: smart.id,
      name: smart.name,
      rules: smart.rules,
    });
    expect(refreshGrid).toHaveBeenCalledOnce();
  });
});

describe('collection and keyword generations', () => {
  it('ignores late reads for the same library and a keyword request from A → B → A', async () => {
    const { actions, rpc, state } = setup();
    const list = gate<Collection[]>(),
      keywords = gate<{ path: string; count: number }[]>();
    rpc.mockReturnValueOnce(list.response).mockReturnValueOnce(keywords.response);
    const oldList = actions.refreshCollections();
    const oldKeywords = actions.refreshKeywords();
    rpc.mockResolvedValueOnce([smart]);
    await actions.refreshCollections();
    list.release([manual]);
    await oldList;
    expect(actions.collections()).toEqual([smart]);
    actions.reset();
    state.library = 'B';
    actions.reset();
    state.library = 'A';
    const fresh = [{ path: '人像', count: 2 }];
    rpc.mockResolvedValueOnce(fresh);
    await actions.refreshKeywords();
    keywords.release([{ path: '旧关键词', count: 12 }]);
    await oldKeywords;
    expect(actions.keywords()).toEqual(fresh);
  });

  it('invalidates a pending keyword read immediately, before the post-write refresh runs', async () => {
    const { actions, rpc } = setup();
    const old = gate<{ path: string; count: number }[]>();
    const saved = [{ path: '人像', count: 1 }];
    rpc.mockReturnValueOnce(old.response).mockResolvedValueOnce(saved);
    const read = actions.refreshKeywords();
    actions.assetChanged(undefined, { id: 'x', library_id: 'A' } as Asset, 'keywords');
    old.release([{ path: '旧关键词', count: 6 }]);
    await read;
    expect(actions.keywords()).toEqual([]);
    await vi.advanceTimersByTimeAsync(250);
    expect(actions.keywords()).toEqual(saved);
  });

  it('prevents an old list from undoing a receipt and keeps the newer selection on late removal', async () => {
    const { actions, rpc, state, refreshGrid } = setup();
    const list = gate<Collection[]>();
    rpc.mockReturnValueOnce(list.response);
    const old = actions.refreshCollections();
    actions.pick();
    rpc.mockResolvedValueOnce({ added: 2, collection: manual });
    await actions.picker()!.add(manual);
    list.release([]);
    await old;
    expect(actions.collections()).toEqual([manual]);
    actions.setCollectionId('one');
    const outstanding = gate<unknown>();
    rpc.mockReturnValueOnce(outstanding.response);
    const removal = actions.remove();
    actions.setCollectionId('different');
    state.selection = ['new-focus'];
    outstanding.release({ removed: 2, collection: { ...manual, item_count: 1 } });
    await removal;
    expect(actions.collectionId()).toBe('different');
    expect(state.selection).toEqual(['new-focus']);
    expect(refreshGrid).not.toHaveBeenCalled();
  });

  it('does not adopt a create receipt in another library or dismiss its newer dialog', async () => {
    const { actions, rpc, state, notice } = setup();
    const create = gate<Collection>();
    rpc.mockReturnValueOnce(create.response);
    actions.pick();
    const previous = actions.picker()!.create('精修');
    actions.reset();
    state.library = 'B';
    actions.pick();
    create.release(manual);
    await previous;
    expect(actions.picker()?.libraryId).toBe('B');
    expect(actions.collections()).toHaveLength(0);
    expect(notice).not.toHaveBeenCalled();
  });

  it('coalesces relevant flags and keyword changes without fetching lists on unrelated ratings', async () => {
    const { actions, rpc } = setup();
    rpc.mockResolvedValueOnce([smart]);
    await actions.refreshCollections();
    rpc.mockClear();
    actions.markChanged({ rating: 1 });
    await vi.advanceTimersByTimeAsync(250);
    expect(rpc).not.toHaveBeenCalled();
    actions.markChanged({ flag: 'pick' });
    actions.markChanged({ flag: 'none' });
    const asset = { id: 'x', library_id: 'A', keywords: ['人像'] } as Asset;
    actions.assetChanged(undefined, asset, 'keywords');
    actions.assetChanged(asset, { ...asset, keywords: [] }, 'keywords');
    await vi.advanceTimersByTimeAsync(250);
    expect(rpc.mock.calls.map(([command]) => command).sort()).toEqual([
      'collection.list',
      'library.keywords',
    ]);
  });
});
