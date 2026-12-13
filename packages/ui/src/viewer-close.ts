interface ClosePort {
  pendingMarks: () => boolean;
  flushMarks: () => Promise<boolean>;
  pendingEdits: () => boolean;
  flushEdits: () => Promise<boolean>;
  report: (error: unknown) => void;
}

/** Both native and toolbar closes must wait for the entire operation, including
 * partial results, restore receipts and notification of the library window. */
export function createViewerCloseGuard(port: ClosePort) {
  let closing = false;
  const files = new Set<Promise<boolean>>();
  const pending = () => !!files.size || port.pendingMarks() || port.pendingEdits();

  function track(job: Promise<boolean>) {
    const outcome = job.catch(() => false);
    files.add(outcome);
    void outcome.then(() => files.delete(outcome));
    return job;
  }

  async function request(close: () => Promise<void>) {
    if (closing) return;
    closing = true;
    try {
      // Recheck after awaiting. A second edit or Ctrl+Z may have arrived while
      // the first operation was still in flight.
      while (pending()) {
        const checks = [...files];
        if (port.pendingMarks()) checks.push(port.flushMarks());
        if (port.pendingEdits()) checks.push(port.flushEdits());
        if (!(await Promise.all(checks)).every(Boolean)) return;
      }
      await close();
    } catch (error) {
      port.report(error);
    } finally {
      closing = false;
    }
  }

  return { pending, track, request };
}
