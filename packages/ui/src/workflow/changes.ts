import type { UndoEntry, UndoHistory } from '../undo';
import { changeName, previousPatch, type WorkPatch } from './model';
import type { WorkFormValues, Workflow } from './types';

export type WorkRequest = <T>(command: string, params: Record<string, unknown>) => Promise<T>;

/** The undo cursor follows this window's own revisions only. A refresh (e.g. a CLI edit)
 * must never grant a stale receipt permission to overwrite a different writer. */
export function createWorkChanges(port: {
  execute: WorkRequest;
  history: UndoHistory;
  find: (id: string) => Workflow | undefined;
  put: (work: Workflow) => void;
  stage: (work: Workflow) => (saved?: Workflow) => void;
  start: () => void;
  stop: () => void;
  refresh: () => void;
}) {
  const tips = new Map<string, number>();

  async function send(current: Workflow, patch: WorkPatch) {
    port.start();
    const settle = port.stage({ ...current, ...patch });
    try {
      const saved = await port.execute<Workflow>('workflow.update', {
        id: current.id,
        expected_revision: current.revision,
        ...patch,
      });
      tips.set(saved.id, saved.revision);
      settle(saved);
      return saved;
    } catch (error) {
      settle();
      port.refresh();
      throw error;
    } finally {
      port.stop();
    }
  }

  async function revert(id: string, revision: number, patch: WorkPatch) {
    const current = port.find(id);
    if (!current || current.revision !== revision || tips.get(id) !== revision) {
      port.refresh();
      throw new Error('工作已在其他位置更新，请核对最新进度。');
    }
    return send(current, patch);
  }

  // One cursor per chain, not per ID. An intervening external revision breaks the chain.
  const chains = new Map<string, { revision: number }>();
  function checkpoint(work: Workflow) {
    let cursor = chains.get(work.id);
    if (!cursor || cursor.revision !== work.revision) {
      cursor = { revision: work.revision };
      chains.set(work.id, cursor);
    }
    return cursor;
  }

  async function edit(work: Workflow, patch: WorkPatch) {
    const cursor = checkpoint(work);
    const job = send(work, patch);
    const entry: UndoEntry = {
      label: changeName(work, patch),
      toast: 'archived' in patch && patch.archived,
      revert: async () => {
        if (!(await job.catch(() => undefined))) return;
        const result = await revert(work.id, cursor.revision, previousPatch(work, patch));
        cursor.revision = result.revision;
      },
    };
    port.history.push(entry);
    try {
      const result = await job;
      cursor.revision = result.revision;
      if (result.revision === work.revision) port.history.remove(entry);
      return result;
    } catch (error) {
      port.history.remove(entry);
      throw error;
    }
  }

  async function create(data: WorkFormValues) {
    port.start();
    try {
      const result = await port.execute<Workflow>('workflow.create', { ...data });
      tips.set(result.id, result.revision);
      const cursor = checkpoint(result);
      port.put(result);
      port.history.push({
        label: '新建工作（已移入归档）',
        revert: async () => {
          const saved = await revert(result.id, cursor.revision, { archived: true });
          cursor.revision = saved.revision;
        },
      });
      return result;
    } finally {
      port.stop();
    }
  }
  return { create, edit };
}
