import { batch, createMemo, createSignal, onCleanup } from 'solid-js';
import type { UndoHistory } from '../undo';
import { createWorkChanges, type WorkRequest } from './changes';
import {
  groupOf,
  inWork,
  workIssue,
  workList,
  workScope,
  type WorkGroup,
  type WorkPatch,
} from './model';
import type { WorkDraft, Workflow, WorkFormValues } from './types';

const LOOKUP_KEY = 'nebulume.workflow.last.v1';
function lastWork() {
  try {
    return localStorage.getItem(LOOKUP_KEY) || '';
  } catch {
    return '';
  }
}

export function createWorkStore(port: {
  execute: WorkRequest;
  history: UndoHistory;
  active: () => boolean;
  beforeRead: () => Promise<unknown>;
  takeReturnId?: () => string | undefined;
  error: (message: string) => void;
}) {
  const [items, setItems] = createSignal<Workflow[]>([]);
  const [group, setGroup] = createSignal<WorkGroup>('pending');
  const [query, changeQuery] = createSignal('');
  const [id, setId] = createSignal(lastWork());
  const [writing, setWriting] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  const [opening, setOpening] = createSignal(false);
  const [failure, setFailure] = createSignal('');
  const [ready, setReady] = createSignal(false);
  const [version, setVersion] = createSignal(0);
  const list = createMemo(() => workList(items(), group(), query()));
  const current = createMemo(() => list().rows.find((item) => item.id === id()) ?? list().rows[0]);
  const find = (key: string) => items().find((item) => item.id === key);
  let serial = 0;
  let intent = 0;
  let dirtyPhotos = false;
  let refreshPending = false;
  let closed = false;
  onCleanup(() => {
    closed = true;
    ++serial;
    ++intent;
  });

  function cancelOpen() {
    ++intent;
    setOpening(false);
  }

  function setQuery(text: string) {
    cancelOpen();
    changeQuery(text);
  }

  function choose(key: string) {
    cancelOpen();
    setId(key);
    try {
      localStorage.setItem(LOOKUP_KEY, key);
    } catch {
      // Keep working in memory when the webview profile is read-only.
    }
  }

  function suspend() {
    ++serial;
    cancelOpen();
    setReady(false);
    setLoading(false);
  }

  async function reload(photos = true) {
    // A lightweight focus check must not swallow a mark refresh already in flight.
    dirtyPhotos ||= photos;
    if (writing()) {
      refreshPending = true;
      return;
    }
    if (closed || !port.active()) return;
    const token = ++serial;
    setLoading(true);
    try {
      const [result] = await Promise.all([
        port.execute<{ items: Workflow[] }>('workflow.list', {}),
        port.beforeRead(),
      ]);
      if (token !== serial || !port.active()) return;
      if (!Array.isArray(result?.items)) throw new Error('暂时无法读取工作列表。');
      batch(() => {
        setItems(result.items);
        const destination = port.takeReturnId?.();
        const original = destination && find(destination);
        if (original) {
          setGroup(groupOf(original));
          if (!workList([original], groupOf(original), query()).rows.length) changeQuery('');
          choose(original.id);
        }
        setFailure('');
        setReady(true);
        if (dirtyPhotos) setVersion((v) => v + 1);
        dirtyPhotos = false;
      });
    } catch (error) {
      if (token === serial) setFailure(workIssue(error));
    } finally {
      if (token === serial) setLoading(false);
    }
  }

  function put(work: Workflow) {
    batch(() => {
      setItems((old) => [work, ...old.filter((item) => item.id !== work.id)]);
      if (!workList([work], group(), query()).rows.length) changeQuery('');
      setGroup(groupOf(work));
      choose(work.id);
    });
  }

  const changes = createWorkChanges({
    execute: port.execute,
    history: port.history,
    find,
    start() {
      if (writing()) throw new Error('正在保存，请稍后再试。');
      if (loading()) refreshPending = true;
      ++serial;
      setLoading(false);
      setWriting(true);
    },
    stop() {
      setWriting(false);
      if (refreshPending) {
        refreshPending = false;
        void reload();
      }
    },
    refresh: () => void reload(),
    put,
    stage(work) {
      const previous = { items: items(), group: group(), query: query(), id: id() };
      put(work);
      const issued = intent;
      // Only the optimistic action takes focus. Late receipts never undo a newer selection.
      return (saved) =>
        batch(() => {
          if (saved) {
            setItems((rows) => rows.map((row) => (row.id === saved.id ? saved : row)));
            return;
          }
          setItems(previous.items);
          if (issued !== intent) return;
          setGroup(previous.group);
          changeQuery(previous.query);
          choose(previous.id);
        });
    },
  });

  async function save(draft: WorkDraft, form: WorkFormValues) {
    if (draft.mode === 'create') return changes.create(form);
    const now = find(draft.work.id);
    if (!now || now.revision !== draft.work.revision)
      throw new Error('工作已更新，请关闭后重新编辑。');
    return changes.edit(now, { name: form.name, stages: form.stages });
  }

  async function update(work: Workflow, patch: WorkPatch) {
    if (writing() || find(work.id)?.revision !== work.revision) return;
    try {
      await changes.edit(work, patch);
    } catch (error) {
      port.error(workIssue(error));
    }
  }

  /** A CLI or a second window may have rebound the library while this page was idle. */
  async function open(work: Workflow, enter: (fresh: Workflow) => void) {
    if (opening() || writing() || !port.active()) return;
    const token = ++intent;
    setOpening(true);
    try {
      const fresh = await port.execute<Workflow>('workflow.get', { id: work.id });
      if (current()?.id !== work.id || !port.active() || token !== intent) return;
      if (
        !fresh ||
        fresh.id !== work.id ||
        fresh.source_unavailable ||
        !inWork(fresh, workScope(work))
      ) {
        throw new Error('工作来源已失效，请检查图片库和导入记录。');
      }
      enter(fresh);
    } catch (error) {
      if (port.active() && token === intent) {
        port.error(workIssue(error));
        void reload();
      }
    } finally {
      if (token === intent) setOpening(false);
    }
  }

  function filter(next: WorkGroup) {
    batch(() => {
      setQuery('');
      setGroup(next);
    });
  }

  return {
    items,
    group,
    filter,
    query,
    setQuery,
    list,
    choose,
    current,
    ready,
    loading,
    writing,
    opening,
    failure,
    version,
    reload,
    suspend,
    save,
    update,
    open,
  };
}

export type WorkStore = ReturnType<typeof createWorkStore>;
