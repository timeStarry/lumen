import { createMemo, createSignal } from 'solid-js';
import { REVIEW_NAVIGATION } from '../keymap';
import type { WorkStore } from './store';

export const ROW_HEIGHT = 96;

export function workWindow(total: number, top: number, height: number) {
  const start = Math.max(0, Math.floor(top / ROW_HEIGHT) - 3);
  const end = Math.min(total, Math.ceil((top + height) / ROW_HEIGHT) + 3);
  return { start: Math.min(start, end), end, height: total * ROW_HEIGHT };
}

export function createWorkWindow(store: WorkStore) {
  const [top, setTop] = createSignal(0);
  const [height, setHeight] = createSignal(0);
  const rows = () => store.list().rows;
  const selected = createMemo(() => rows().indexOf(store.current()!));
  const window = createMemo(() => workWindow(rows().length, top(), height()));
  const visible = createMemo(() => rows().slice(window().start, window().end));
  const reveal = () => {
    const y = selected() * ROW_HEIGHT;
    return Math.max(0, Math.min(y, Math.max(top(), y + ROW_HEIGHT - height())));
  };

  function move(key: string) {
    if (!rows().length || !Object.hasOwn(REVIEW_NAVIGATION, key)) return false;
    const jump = Math.max(1, Math.floor(height() / ROW_HEIGHT));
    const target = {
      previous: selected() - 1,
      next: selected() + 1,
      first: 0,
      last: rows().length - 1,
      pageUp: selected() - jump,
      pageDown: selected() + jump,
    }[REVIEW_NAVIGATION[key as keyof typeof REVIEW_NAVIGATION]];
    store.choose(rows()[Math.min(Math.max(0, target), rows().length - 1)].id);
    return true;
  }
  return { setTop, setHeight, selected, visible, window, reveal, move };
}
