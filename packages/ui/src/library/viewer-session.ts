import type { UndoHistory, UndoEntry } from '../undo';
import type { createMarkActions } from './mark-actions';
import type { MarkReceipt, MarkRequest } from './marks';

/** The viewer and grid live in one window. While it is open the viewer owns
 * queue position and focus. After close, keep only receipts and let the
 * library apply undo, so no thumbnail or viewer tree is kept alive by Ctrl+Z. */
export function createViewerSession(
  history: UndoHistory,
  marks: ReturnType<typeof createMarkActions>,
  refresh: () => void,
) {
  const callbacks = new WeakMap<UndoEntry, UndoEntry['revert']>();
  let closed = false;

  function save(entry: UndoEntry, revert: UndoEntry['revert']) {
    if (closed) entry.revert = revert;
    else callbacks.set(entry, revert);
  }
  function saveMark(
    entry: UndoEntry,
    library: string | undefined,
    receipt: MarkReceipt,
    request: MarkRequest,
  ) {
    save(entry, marks.restorer([receipt], library, request));
  }
  function dispose() {
    closed = true;
    history.transfer(callbacks);
  }

  return { history, observe: marks.observe, save, saveMark, refresh, dispose };
}

export type ViewerSession = ReturnType<typeof createViewerSession>;
