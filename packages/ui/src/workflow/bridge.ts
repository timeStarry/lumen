import { batch, createEffect, createSignal, onCleanup } from 'solid-js';
import type { AssetListOptions, ImportBatch, Library } from '../model';
import type { OverviewPick } from '../overview-model';
import type { AssetChange } from '../management-sync';
import type { WorkspaceSection } from '../workspace';
import { inWork, workLibrary } from './model';
import type { WorkDraft, Workflow } from './types';

export type WorkRoute = 'photos' | 'cull' | { preview: string };

export function createWorkBridge(port: {
  desktop: boolean;
  section: () => WorkspaceSection;
  libraries: () => Library[];
  current: () => Library | undefined;
  options: () => AssetListOptions;
  navigate: (next: WorkspaceSection) => void;
  enter: (library: Library) => void;
  folder: (path: string) => void;
  clear: () => void;
  openBatch: (library: Library, item: ImportBatch, route: 'overview') => void;
  photos: () => void;
  apply: (pick: OverviewPick) => void;
  cull: () => void;
  preview: (id: string) => void;
  undo: () => void;
  error: (message: string) => void;
}) {
  const [draft, setDraft] = createSignal<WorkDraft>();
  const [origin, setOrigin] = createSignal<Workflow>();
  const [revision, bump] = createSignal({ photos: true });
  const [searchIntent, focus] = createSignal(0);
  const active = () => port.section() === 'workflow';
  let from: WorkspaceSection | undefined;
  let returnId: string | undefined;
  const pending = new Map<'import' | 'settings', () => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    clearTimeout(timer);
    pending.clear();
  });

  const [markRevision, bumpMarks] = createSignal(0);
  const dirty = new Set<'catalog' | 'marks' | 'focus'>();
  function schedule(kind: 'catalog' | 'marks' | 'focus') {
    if (!active()) return;
    dirty.add(kind);
    if (timer) return;
    timer = setTimeout(() => {
      timer = undefined;
      if (active()) {
        if (dirty.has('catalog')) bump({ photos: true });
        else {
          if (dirty.has('focus')) bump({ photos: false });
          if (dirty.has('marks')) bumpMarks((v) => v + 1);
        }
      }
      dirty.clear();
    }, 180);
  }
  const invalidate = () => schedule('catalog');
  const refocus = () => schedule('focus');
  const marksChanged = () => schedule('marks');
  function assetChanged(change: AssetChange) {
    if (change === 'rating' || change === 'flag') marksChanged();
    else if (change !== 'color_label' && change !== 'keywords') invalidate();
  }

  function present(next: WorkDraft) {
    if (!port.desktop) return port.navigate('workflow');
    from = port.section();
    setDraft(next);
  }

  function newWork() {
    const current = port.current();
    present({
      mode: 'create',
      library_id: current?.hidden ? undefined : current?.id,
      folder: current && !current.hidden ? port.options().folder : undefined,
    });
  }

  function close(saved = false) {
    batch(() => {
      setDraft(undefined);
      if (saved && !active() && from === port.section()) port.navigate('workflow');
      from = undefined;
    });
    if (pending.size) {
      queueMicrotask(() => {
        if (draft()) return;
        const jobs = [...pending.values()];
        pending.clear();
        for (const job of jobs) job();
      });
    }
  }

  function fromFolder(library: Library, folder: string) {
    present({ mode: 'create', library_id: library.id, folder });
  }

  function fromBatch(item: ImportBatch) {
    present({ mode: 'create', library_id: item.library_id, batch: item });
  }

  function open(work: Workflow, route: WorkRoute, pick?: OverviewPick) {
    const library = workLibrary(work, port.libraries());
    if (!library || (work.batch && !(work.batch.asset_count > 0))) {
      invalidate();
      return port.error('工作来源已不可用，请检查图片库或导入记录。');
    }
    batch(() => {
      if (work.batch) port.openBatch(library, work.batch, 'overview');
      else {
        port.enter(library);
        port.clear();
        port.folder(work.folder || '');
      }
      port.photos();
      if (pick) port.apply(pick);
      setOrigin(work);
      if (route === 'cull') port.cull();
      else if (typeof route === 'object') port.preview(route.preview);
    });
  }

  createEffect(() => {
    const work = origin();
    if (work && !inWork(work, port.options())) setOrigin(undefined);
    if (draft() && port.section() !== from) close();
    if (!active()) returnId = undefined;
  });

  function back() {
    if (port.section() === 'libraries') returnId = origin()?.id;
    port.navigate('workflow');
  }

  function shortcut(event: KeyboardEvent) {
    if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey || draft())
      return false;
    const key = event.key.toLowerCase();
    if (key === '4') back();
    else if (!active()) return false;
    else if (key === 'f') focus((v) => v + 1);
    else if (key === 'n' && port.libraries().length) {
      if (!event.repeat) newWork();
    } else if (key === 'z') port.undo();
    else return false;
    event.preventDefault();
    return true;
  }

  return {
    active,
    revision,
    invalidate,
    refocus,
    markRevision,
    marksChanged,
    assetChanged,
    origin,
    open,
    searchIntent,
    shortcut,
    draft,
    close,
    newWork,
    fromBatch,
    fromFolder,
    edit: (work: Workflow) => present({ mode: 'edit', work }),
    protect(options: AssetListOptions): AssetListOptions {
      const work = origin();
      return work && inWork(work, options) ? { ...options, workflow_id: work.id } : options;
    },
    leaveScope: () => setOrigin(undefined),
    boundBatch: () => origin()?.import_batch_id || '',
    afterForm(kind: 'import' | 'settings', run: () => void) {
      if (!draft()) return run();
      pending.delete(kind);
      pending.set(kind, run);
    },
    back,
    takeReturnId() {
      const result = returnId;
      returnId = undefined;
      return result;
    },
  };
}

export type WorkBridge = ReturnType<typeof createWorkBridge>;
