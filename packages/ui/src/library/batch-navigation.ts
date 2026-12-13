import { batch, createMemo, createSignal, onCleanup } from 'solid-js';
import type { AssetListOptions, ImportBatch, ImportResult, Library } from '../model';
import { narrowedBatch } from './photo-scope';
import { displayDate } from '../workspace';

export function batchLabel(item: ImportBatch) {
  return displayDate(item.started_at);
}

/** Only the indexed batch can define membership. Receipts can include duplicates,
 * sidecars, failed copies and backups, and a path alone is not a stable identity. */
export function receiptBatch(job: ImportResult, libraries: Library[]) {
  const item = job.batch;
  if (
    !item?.id ||
    item.id !== job.id ||
    !item.library_id ||
    item.library_id !== job.library_id ||
    !(item.asset_count > 0) ||
    job.batch_error
  )
    return;
  const library = libraries.find((lib) => lib.id === item.library_id && !lib.hidden);
  if (library) return { library, item };
}

export function createBatchNavigation(port: {
  library: () => string | undefined;
  options: () => AssetListOptions;
  read: (id: string) => Promise<ImportBatch[]>;
  enter: (library: Library) => void;
  overview: () => void;
  cull: () => void;
  unfiltered: () => void;
  imported: (library: Library) => void;
}) {
  const [list, setList] = createSignal<ImportBatch[]>([]);
  const [id, select] = createSignal('');
  const active = createMemo(() => list().find((item) => item.id === id()));
  const subset = createMemo(() => !!active() && narrowedBatch(port.options()));
  let serial = 0;
  function reset() {
    ++serial;
    setList([]);
    select('');
  }
  onCleanup(() => {
    ++serial;
  });
  function add(item: ImportBatch) {
    setList((old) => [item, ...old.filter((other) => other.id !== item.id)]);
  }
  async function refresh(library: string) {
    const token = ++serial;
    try {
      const rows = await port.read(library);
      if (serial !== token || port.library() !== library || !Array.isArray(rows)) return;
      const current = active();
      const valid = rows.filter((item) => item.library_id === library && !!item.id);
      // The selected receipt may predate the bounded list of recent imports.
      if (current && !valid.some((item) => item.id === current.id)) valid.push(current);
      setList(valid);
    } catch {
      // The local catalog remains usable while the optional receipt index is unavailable.
    }
  }
  function open(library: Library, item: ImportBatch, route: 'overview' | 'cull') {
    if (!item.id || item.library_id !== library.id || library.hidden || !(item.asset_count > 0))
      return;
    batch(() => {
      port.enter(library);
      port.unfiltered();
      add(item);
      select(item.id);
      if (route === 'cull') port.cull();
      else port.overview();
    });
  }
  /** Stay in the current catalog. Clear temporary restrictions in a single
   * update, without rescanning, forgetting the batch or resetting sort. */
  function resume() {
    const item = active();
    if (!item || !subset() || item.library_id !== port.library()) return;
    batch(() => {
      port.unfiltered();
      select(item.id);
      port.overview();
    });
  }
  function imported(library: Library, job: ImportResult) {
    port.imported(library);
    if (port.library() !== library.id) return;
    const linked = receiptBatch(job, [library]);
    if (linked) add(linked.item);
    void refresh(library.id);
  }
  return { list, id, select, active, open, imported, reset, refresh, subset, resume };
}
