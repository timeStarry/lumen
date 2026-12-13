import type { MarkChange, Marks, MarkUpdate } from './marks';

// Retain the original channel and its { id, flag } shape for flag-only changes.
// One channel per webview keeps a sender's own projections from being echoed.
let channel: BroadcastChannel | undefined;
function marksChannel() {
  if (typeof window === 'undefined' || !('isTauri' in window) || !window.isTauri) return;
  return (channel ??= new BroadcastChannel('lumen.catalog.flags'));
}

/** Only the sparse, validated receipt fields may cross between viewers. In
 * particular zero stars and 'none' are explicit resets, not absent fields. */
function cleanUpdate(id: unknown, fields?: Marks): MarkUpdate | undefined {
  if (
    typeof id !== 'string' ||
    !id ||
    id.length > 128 ||
    id.trim() !== id ||
    /[\u0000-\u001f\u007f]/.test(id) ||
    id in Object.prototype ||
    !fields
  )
    return;
  const { flag, rating, color_label } = fields;
  const next: MarkUpdate = { id };
  if (flag === 'pick' || flag === 'reject' || flag === 'none') next.flag = flag;
  if (typeof rating === 'number' && Number.isInteger(rating) && rating >= 0 && rating <= 5)
    next.rating = rating;
  if (color_label && ['none', 'red', 'yellow', 'green', 'blue'].includes(color_label))
    next.color_label = color_label;
  if (next.flag || next.rating !== undefined || next.color_label) return next;
}

export function publishMarks(changes: MarkChange[], side: 'before' | 'after') {
  try {
    const target = marksChannel();
    if (!target) return;
    const updates: MarkUpdate[] = [];
    for (const change of changes) {
      const value = cleanUpdate(change?.id, change?.[side]);
      if (value) updates.push(value);
    }
    if (updates.length) target.postMessage(updates);
  } catch {
    // A missing channel cannot roll back a completed catalog write.
  }
}

export function observeMarks(receive: (updates: MarkUpdate[]) => void) {
  let source: BroadcastChannel | undefined;
  try {
    source = marksChannel();
  } catch {
    return () => {};
  }
  if (!source) return () => {};
  const pending = new Map<string, MarkUpdate>();
  const flush = () => {
    if (!pending.size) return;
    const updates = [...pending.values()];
    pending.clear();
    receive(updates);
  };
  // A second monitor can show the viewer while the grid has keyboard focus.
  // Coalesce only hidden windows, independently for each file and field.
  const whenVisible = () => {
    if (document.visibilityState !== 'hidden') flush();
  };
  const changed = (event: MessageEvent) => {
    if (!Array.isArray(event.data)) return;
    for (const item of event.data) {
      const update = cleanUpdate(item?.id, item);
      if (update) pending.set(update.id, { ...pending.get(update.id), ...update });
    }
    whenVisible();
  };
  source.addEventListener('message', changed);
  document.addEventListener('visibilitychange', whenVisible);
  window.addEventListener('focus', flush);
  return () => {
    source.removeEventListener('message', changed);
    document.removeEventListener('visibilitychange', whenVisible);
    window.removeEventListener('focus', flush);
    pending.clear();
  };
}
