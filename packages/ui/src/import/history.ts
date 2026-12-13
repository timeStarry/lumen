import { batch, createSignal, onCleanup } from 'solid-js';
import { errorMessage, type ImportResult } from '../model';

/** Keep the failure list recoverable even if every item on a card failed.
 * Construct this only when the corresponding receipt has been expanded. */
export function createFailurePage(job: ImportResult) {
  const failed = job.items?.filter((item) => item.status === 'failed') ?? [];
  const limit = 20;
  const [offset, setOffset] = createSignal(0);
  return {
    rows: () => failed.slice(offset(), offset() + limit),
    range: () => `${offset() + 1}–${Math.min(failed.length, offset() + limit)} / ${failed.length}`,
    paged: failed.length > limit,
    first: () => !offset(),
    last: () => offset() + limit >= failed.length,
    previous: () => setOffset((pos) => Math.max(0, pos - limit)),
    next: () => setOffset((pos) => (pos + limit < failed.length ? pos + limit : pos)),
  };
}

/** Receipts are read only on demand. No drawer state feeds the scan or its error banner. */
export function createImportHistory(read: () => Promise<ImportResult[]>, timeout = 12_000) {
  const [jobs, setJobs] = createSignal<ImportResult[]>([]);
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal('');
  let version = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function invalidate() {
    ++version;
    clearTimeout(timer);
    setBusy(false);
  }

  async function refresh() {
    if (!open()) return;
    clearTimeout(timer);
    const token = ++version;
    setProblem('');
    setBusy(true);
    timer = setTimeout(() => {
      if (token !== version) return;
      batch(() => {
        invalidate();
        setProblem('读取导入历史用时较长。可以重试，或稍后再来查看。');
      });
    }, timeout);
    try {
      const rows = await read();
      if (token !== version) return;
      if (!Array.isArray(rows)) throw new Error('未收到有效的历史记录。');
      setJobs(rows);
    } catch (error) {
      if (token === version) setProblem('未能读取导入历史。' + errorMessage(error));
    } finally {
      if (token === version) invalidate();
    }
  }

  onCleanup(invalidate);
  return {
    jobs,
    open,
    busy,
    problem,
    refresh,
    show() {
      if (open()) return;
      setOpen(true);
      void refresh();
    },
    close() {
      invalidate();
      setOpen(false);
    },
  };
}
