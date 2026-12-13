import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { observeMarks, publishMarks } from '../src/library/flag-sync';
import { affectsListing, createMarkActions } from '../src/library/mark-actions';
import { applyBrowserMarks, type MarkUpdate } from '../src/library/marks';
import type { Asset } from '../src/model';
import { createUndoHistory } from '../src/undo';
import { createViewerMarks } from '../src/viewer-marks';

const sent = vi.fn();
let channel: TestChannel;
class TestChannel extends EventTarget {
  constructor(readonly name: string) {
    super();
    channel = this;
  }
  postMessage = sent;
  fromPeer(data: unknown) {
    this.dispatchEvent(Object.assign(new Event('message'), { data }));
  }
}

let cleanup: (() => void) | undefined;
let page: EventTarget & { visibilityState: string };
beforeEach(() => {
  sent.mockReset();
  page = Object.assign(new EventTarget(), { visibilityState: 'visible', hasFocus: () => false });
  vi.stubGlobal('window', Object.assign(new EventTarget(), { isTauri: true }));
  vi.stubGlobal('document', page);
  vi.stubGlobal('BroadcastChannel', TestChannel);
});
afterEach(() => {
  cleanup?.();
  cleanup = undefined;
  vi.unstubAllGlobals();
});

const photo = (id: string, rating = 0) =>
  ({ id, rating, flag: 'none', color_label: 'none', library_id: 'local' }) as Asset;

describe('committed marks across viewer windows', () => {
  it('updates a visible, unfocused window and strips unknown or malformed fields', () => {
    const receive = vi.fn();
    cleanup = observeMarks(receive);
    expect(channel.name).toBe('lumen.catalog.flags');
    channel.fromPeer({ id: 'jpeg', flag: 'pick' });
    channel.fromPeer([
      null,
      { id: '', rating: 1 },
      { id: '__proto__', flag: 'reject' },
      { id: 'bad', rating: 1.5, color_label: 'pink', flag: 'yes' },
      { id: 'bad', rating: 6 },
      { id: 'bad', rating: '5' },
    ]);
    expect(receive).not.toHaveBeenCalled();
    channel.fromPeer([
      { id: 'raw', flag: 'pick' },
      { id: 'jpeg', rating: 4, color_label: 'green', path: 'private', metadata: {} },
    ]);
    expect(receive).toHaveBeenCalledWith([
      { id: 'raw', flag: 'pick' },
      { id: 'jpeg', rating: 4, color_label: 'green' },
    ]);
    expect(sent).not.toHaveBeenCalled();
    cleanup();
    channel.fromPeer([{ id: 'jpeg', rating: 5 }]);
    expect(receive).toHaveBeenCalledTimes(1);
  });

  it('coalesces hidden updates by field and member, including explicit resets', () => {
    page.visibilityState = 'hidden';
    const receive = vi.fn();
    cleanup = observeMarks(receive);
    channel.fromPeer([
      { id: 'jpeg', rating: 5, flag: 'pick' },
      { id: 'raw', rating: 3 },
    ]);
    channel.fromPeer([
      { id: 'jpeg', color_label: 'red' },
      { id: 'raw', color_label: 'none' },
    ]);
    channel.fromPeer([{ id: 'jpeg', rating: 0, flag: 'none' }]);
    expect(receive).not.toHaveBeenCalled();
    page.visibilityState = 'visible';
    page.dispatchEvent(new Event('visibilitychange'));
    window.dispatchEvent(new Event('focus'));
    expect(receive).toHaveBeenCalledExactlyOnceWith([
      { id: 'jpeg', rating: 0, flag: 'none', color_label: 'red' },
      { id: 'raw', rating: 3, color_label: 'none' },
    ]);
  });

  it('sends only real grid receipts and restores each paired original on successful undo', async () => {
    const originals = [photo('jpeg'), photo('raw', 2)];
    const shown = { ...originals[0] };
    const history = createUndoHistory();
    const receive = vi.fn();
    cleanup = observeMarks(receive);
    const grid = createMarkActions({
      ids: () => ['jpeg'],
      list: () => ({ library_id: 'local' }),
      get: (id) => (id === shown.id ? shown : undefined),
      execute: async <T>(_command: string, params: Record<string, unknown>) =>
        applyBrowserMarks(originals, params) as T,
      patch: (changes) => changes.forEach((change) => Object.assign(shown, change)),
      history,
      hud: vi.fn(),
      notice: vi.fn(),
      error: vi.fn(),
      reload: async () => {},
      refreshCounts: vi.fn(),
    });
    const pending = grid.markSelection({ rating: 5, color_label: 'blue' });
    expect(shown.rating).toBe(5);
    expect(sent).not.toHaveBeenCalled();
    await pending;
    expect(sent).toHaveBeenCalledExactlyOnceWith([
      { id: 'jpeg', rating: 5, color_label: 'blue' },
      { id: 'raw', rating: 5, color_label: 'blue' },
    ]);
    await grid.rate(5);
    expect(sent).toHaveBeenCalledTimes(1);
    await history.undo();
    expect(sent).toHaveBeenLastCalledWith([
      { id: 'jpeg', rating: 0, color_label: 'none' },
      { id: 'raw', rating: 2, color_label: 'none' },
    ]);
    expect(receive).not.toHaveBeenCalled();
  });

  it('keeps later peer changes when an old post-commit read arrives and rejects an outdated undo', async () => {
    const stored = photo('jpeg');
    const shown = { ...stored };
    const history = createUndoHistory();
    const publish = vi.fn(async (_asset: Asset) => {});
    let resume!: () => void;
    let reading!: () => void;
    const gate = new Promise<void>((resolve) => {
      resume = resolve;
    });
    const captured = new Promise<void>((resolve) => {
      reading = resolve;
    });
    const viewer = createViewerMarks({
      history,
      publish,
      get: (id) => (id === shown.id ? shown : undefined),
      patch: (changes) => changes.forEach((change) => Object.assign(shown, change)),
      currentId: () => shown.id,
      error: vi.fn(),
      revisit: vi.fn(),
      async execute<T>(command: string, params: Record<string, unknown>) {
        if (command === 'asset.mark_batch') return applyBrowserMarks([stored], params) as T;
        const snapshot = { ...stored };
        reading();
        await gate;
        return snapshot as T;
      },
    });
    cleanup = observeMarks(viewer.receive);
    const write = viewer.submit('jpeg', { rating: 5 });
    await captured;
    const late: MarkUpdate = { id: 'jpeg', rating: 3, color_label: 'green' };
    Object.assign(stored, late);
    channel.fromPeer([late]);
    expect(shown).toMatchObject({ rating: 5, color_label: 'green' });
    resume();
    expect(await write.done).toBe(true);
    expect(shown).toMatchObject(late);
    expect(publish.mock.calls[0][0]).toMatchObject(late);
    expect(sent).toHaveBeenCalledExactlyOnceWith([{ id: 'jpeg', rating: 5 }]);
    await expect(history.undo()).rejects.toThrow('E_CONFLICT');
    expect(shown).toMatchObject(late);
    expect(sent).toHaveBeenCalledTimes(1);
  });

  it('does not leak fields outside the receipt and tolerates a failed channel after commit', () => {
    const after = { color_label: 'yellow' as const, path: 'private' };
    const receipt = [{ id: 'jpeg', before: { color_label: 'none' as const }, after }];
    publishMarks(receipt, 'after');
    expect(sent).toHaveBeenCalledExactlyOnceWith([{ id: 'jpeg', color_label: 'yellow' }]);
    sent.mockImplementationOnce(() => {
      throw new Error('channel unavailable');
    });
    expect(() => publishMarks(receipt, 'before')).not.toThrow();
  });

  it('refreshes a review scope for all star and flag writes, including clearing fields', () => {
    for (const review_state of ['pick', 'reject', 'rated', 'unmarked'] as const) {
      expect(affectsListing({ review_state }, { flag: 'none' })).toBe(true);
      expect(affectsListing({ review_state }, { rating: 0 })).toBe(true);
      expect(affectsListing({ review_state }, { rating_delta: -1 })).toBe(true);
      expect(affectsListing({ review_state }, { color_label: 'none' })).toBe(false);
    }
    expect(affectsListing({ flag: 'pick' }, { rating: 1, flag: 'none' })).toBe(true);
  });
});
