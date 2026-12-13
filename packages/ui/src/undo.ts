import { createSignal } from 'solid-js';

/** One reversible action. `revert` puts the catalog (and files) back as they were. */
export interface UndoEntry {
  label: string;
  revert: () => Promise<void>;
  /** Shown as a bottom toast with an undo button (Trash, batch rejects). */
  toast?: boolean;
  /** Photos the entry touches; `forget` drops mark entries of photos that left the session. */
  ids?: string[];
  /** Retained members if this closure holds more than just the affected IDs. */
  weight?: number;
  /** The user can request undo before the operating system completes a move. */
  pendingRemoval?: boolean;
}

export const UNDO_TOAST_MS = 10_000;

/**
 * Session undo history for one window. `Ctrl/⌘+Z` calls `undo()` (latest first); the toast's
 * button calls `undo(entry)` for the action it shows. A failed revert stays in the history so
 * the user can retry, and the error propagates to the caller.
 */
export function createUndoHistory(limit = 100, memberLimit = 200_000) {
  const entries: UndoEntry[] = [];
  const abandoned = new WeakSet<UndoEntry>();
  const reverting = new Set<UndoEntry>();
  const requested = new Set<UndoEntry>();
  let previousUndo: Promise<boolean> | undefined;
  let writes: Promise<void> = Promise.resolve();
  let pendingWrites = 0;
  const finished = () => { pendingWrites--; };

  /** The grid and an embedded viewer must not race writes to the same row. */
  function ordered(work: () => Promise<void>) {
    pendingWrites++;
    const job = writes.then(work);
    writes = job.then(finished, finished);
    return job;
  }

  /** Replace callbacks that still reference an unmounted view with the
   * receipt-only action owned by its window. Include retryable in-flight undo. */
  function transfer(callbacks: WeakMap<UndoEntry, UndoEntry['revert']>) {
    for (const entry of [...entries, ...reverting]) {
      const replacement = callbacks.get(entry);
      if (replacement) entry.revert = replacement;
    }
  }

  let generation = 0;
  const [offer, setOffer] = createSignal<UndoEntry>();
  const [peek, setPeek] = createSignal<UndoEntry>();
  const [failure, setFailure] = createSignal<{
    entry: UndoEntry;
    cause: unknown;
    canDefer: boolean;
  }>();

  function dismissFailure() {
    setFailure(undefined);
  }
  function reconcile() {
    let next = entries.length - 1;
    while (next >= 0 && requested.has(entries[next])) next--;
    setPeek(entries[next]);
    const issue = failure();
    if (!issue) return;
    const index = entries.lastIndexOf(issue.entry);
    if (index < 0) dismissFailure();
    else if (issue.canDefer !== (index > 0)) setFailure({ ...issue, canDefer: index > 0 });
  }
  /** Let the next shortcut reach earlier operations without discarding the
   * outstanding receipt or implicitly reverting anything else. */
  function deferFailed(entry: UndoEntry) {
    if (failure()?.entry !== entry) return false;
    const index = entries.lastIndexOf(entry);
    if (index <= 0) return false;
    entries.splice(index, 1);
    entries.unshift(entry);
    dismissFailure();
    reconcile();
    return true;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;

  function dismiss() {
    clearTimeout(timer);
    setOffer(undefined);
  }
  function trim() {
    // Count the retained members, not just operations. Keep the newest
    // operation intact even when a single selection exceeds the budget.
    let members = 0;
    for (let i = entries.length - 1; i >= 0; i--) {
      const entry = entries[i];
      members += Math.max(1, entry.ids?.length ?? 0, entry.weight ?? 0);
      if (entries.length - i > limit || (members > memberLimit && i < entries.length - 1)) {
        entries.splice(0, i + 1);
        if (offer() && !entries.includes(offer()!)) dismiss();
        break;
      }
    }
  }
  function push(entry: UndoEntry) {
    abandoned.delete(entry);
    entries.push(entry);
    trim();
    reconcile();
    if (entry.toast) showToast(entry);
  }
  // Start the ten seconds after the filesystem operation has actually finished.
  function showToast(entry: UndoEntry) {
    if (!entries.includes(entry)) return;
    entry.toast = true;
    clearTimeout(timer);
    setOffer(entry);
    timer = setTimeout(() => {
      if (offer() === entry) setOffer(undefined);
    }, UNDO_TOAST_MS);
  }
  /** Reserve an exact entry at keydown. A restore may be waiting for the
   * refreshed grid while the next key arrives. Never retarget that key to
   * a newer edit, or walk past a failure without an explicit user choice. */
  async function undo(entry = peek()): Promise<UndoEntry | undefined> {
    if (!entry || requested.has(entry) || !entries.includes(entry)) return;
    const prior = previousUndo;
    requested.add(entry);
    reconcile();
    const result = prior
      ? prior.then((ok) => ok ? revert(entry) : undefined)
      : revert(entry);
    const settled = result.then(Boolean, () => false);
    previousUndo = settled;
    try {
      return await result;
    } finally {
      requested.delete(entry);
      if (previousUndo === settled) previousUndo = undefined;
      reconcile();
    }
  }

  async function revert(entry: UndoEntry): Promise<UndoEntry | undefined> {
    const index = entries.lastIndexOf(entry);
    if (index < 0) return undefined;
    const [target] = entries.splice(index, 1);
    reconcile();
    const token = generation;
    if (offer() === target) dismiss();
    reverting.add(target);
    try {
      await target.revert();
    } catch (error) {
      if (token === generation && !abandoned.has(target)) {
        entries.splice(Math.min(index, entries.length), 0, target);
        trim();
        reconcile();
        const restoredIndex = entries.lastIndexOf(target);
        if (restoredIndex >= 0)
          setFailure({ entry: target, cause: error, canDefer: restoredIndex > 0 });
      }
      throw error;
    } finally {
      reverting.delete(target);
    }
    return token === generation && !abandoned.has(target) ? target : undefined;
  }
  /** Removes an entry without reverting it (its action failed and was already rolled back). */
  function remove(entry: UndoEntry) {
    abandoned.add(entry);
    const index = entries.lastIndexOf(entry);
    if (index >= 0) entries.splice(index, 1);
    reconcile();
    if (offer() === entry) dismiss();
  }
  /** Drops non-toast entries for photos that are gone (moved to the Trash). */
  function forget(ids: Set<string>) {
    for (let index = entries.length - 1; index >= 0; index--) {
      const entry = entries[index];
      if (!entry.toast && entry.ids?.some((id) => ids.has(id))) entries.splice(index, 1);
    }
    reconcile();
  }
  function clear() {
    generation++;
    entries.length = 0;
    reconcile();
    dismiss();
  }
  return {
    offer,
    failure,
    deferFailed,
    dismissFailure,
    showsFailure: (error: unknown) => !!failure() && failure()!.cause === error,
    push,
    showToast,
    ordered,
    pending: () => pendingWrites > 0 || requested.size > 0,
    undoing: () => requested.size > 0,
    transfer,
    undo,
    dismiss,
    clear,
    peek,
    forget,
    remove,
    get size() {
      return entries.length;
    },
  };
}
export type UndoHistory = ReturnType<typeof createUndoHistory>;

import type { ColorLabel } from './model';

export const COLOR_LABEL_NAMES: Record<ColorLabel, string> = {
  none: '无色标',
  red: '红色色标',
  yellow: '黄色色标',
  green: '绿色色标',
  blue: '蓝色色标',
};

export function keyToColorLabel(key: string): Exclude<ColorLabel, 'none'> | undefined {
  return ({ '6': 'red', '7': 'yellow', '8': 'green', '9': 'blue' } as const)[key];
}

/** Previous marks grouped so each group is one `asset.mark_batch` call (≤1000 ids). */
export function groupMarks<
  T extends { id: string; rating: number; flag: string; color_label?: ColorLabel },
>(
  marks: T[],
  chunk = 1000,
): { ids: string[]; rating: number; flag: string; color_label?: ColorLabel }[] {
  const groups = new Map<
    string,
    { ids: string[]; rating: number; flag: string; color_label?: ColorLabel }
  >();
  for (const mark of marks) {
    const key = `${mark.rating}:${mark.flag}:${mark.color_label ?? ''}`;
    const group = groups.get(key) ?? {
      ids: [],
      rating: mark.rating,
      flag: mark.flag,
      ...(mark.color_label !== undefined ? { color_label: mark.color_label } : {}),
    };
    group.ids.push(mark.id);
    groups.set(key, group);
  }
  const out: { ids: string[]; rating: number; flag: string; color_label?: ColorLabel }[] = [];
  for (const group of groups.values())
    for (let start = 0; start < group.ids.length; start += chunk)
      out.push({ ...group, ids: group.ids.slice(start, start + chunk) });
  return out;
}

/** Short HUD text for a mark: stars for a rating, a word for a flag or color label. */
export function markHudText(mark: {
  rating?: number;
  flag?: string;
  color_label?: ColorLabel;
}): string {
  if (mark.rating !== undefined)
    return mark.rating ? `${'★'.repeat(mark.rating)}  ${mark.rating}` : '清除星级';
  if (mark.color_label !== undefined)
    return mark.color_label === 'none' ? '清除色标' : COLOR_LABEL_NAMES[mark.color_label];
  return mark.flag === 'pick' ? '留用' : mark.flag === 'reject' ? '淘汰' : '清除旗标';
}
