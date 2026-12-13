import { createSignal } from 'solid-js';
import {
  errorMessage,
  type CaptureIndexStatus,
  type FingerprintStatus,
  type Library,
} from '../model';
import type { TaskCenter } from '../tasks';

type Status = CaptureIndexStatus | FingerprintStatus;
type Operation = 'status' | 'start' | 'cancel';
interface Snapshot<T> {
  status?: T;
  busy?: boolean;
  error?: string;
}
interface Session {
  generation: number;
  failures: number;
  task?: { id: string; jobId: string };
  timer?: ReturnType<typeof setTimeout>;
}

export const indexRunning = (state?: Status) =>
  state?.job?.status === 'running' || state?.job?.status === 'stopping';

/** One poller per library, shared between settings and the task center.
 * A user operation supersedes any earlier read, including a poll already in flight. */
export function createIndexJob<T extends Status>(options: {
  kind: 'fingerprint' | 'capture_index';
  title: string;
  tasks: TaskCenter;
  request: (operation: Operation, libraryId: string, jobId?: string) => Promise<T>;
  progress: (status: T) => string;
  complete?: (library: Library, status: T) => void;
  ready?: (library: Library, status: T) => void;
  error: (library: Library, message: string) => void;
}) {
  const { tasks, title } = options;
  const sessions = new Map<string, Session>();
  const [states, setStates] = createSignal(new Map<string, Snapshot<T>>());
  const state = (id: string): Snapshot<T> => states().get(id) ?? {};
  const change = (id: string, patch: Snapshot<T>) =>
    setStates((previous) => new Map(previous).set(id, { ...previous.get(id), ...patch }));
  let disposed = false;

  function schedule(library: Library, session: Session) {
    clearTimeout(session.timer);
    session.timer = setTimeout(
      () => void run(library, 'status', true),
      session.failures > 1 ? 2000 : 1000,
    );
  }

  function apply(library: Library, session: Session, status: T, explicit: boolean) {
    const { job } = status;
    session.failures = 0;
    if (session.task && session.task.jobId !== job?.id) {
      tasks.fail(session.task.id, '原任务状态已丢失，请重新查看图片库中的进度。');
      session.task = undefined;
    }
    const failed = job?.status === 'failed';
    const reason = failed ? job.error || title + '未完成' : '';
    change(library.id, { status, error: reason });
    if (job && indexRunning(status)) {
      const progress = {
        title: title + ' · ' + library.name,
        progressLabel: title + '进度',
        processed: job.processed,
        total: job.total,
        detail: options.progress(status),
        cancelLabel: '停止' + title,
        cancelling: job.status === 'stopping',
        onCancel: () => void cancel(library, job.id),
      };
      if (session.task) tasks.progress(session.task.id, progress);
      else
        session.task = {
          jobId: job.id,
          id: tasks.start({ kind: options.kind, libraryId: library.id, ...progress }),
        };
      schedule(library, session);
      return;
    }
    if (!session.task && !explicit) return;
    if (session.task && job) {
      const id = session.task.id;
      session.task = undefined;
      if (failed) tasks.fail(id, reason);
      else if (job.status === 'cancelled')
        tasks.cancelled(id, `已停止（${job.processed} / ${job.total}）`);
      else
        tasks.complete(
          id,
          `已完成 ${job.processed} / ${job.total}${job.failed ? `，${job.failed} 项待重试` : ''}`,
        );
    }
    if (job) options.complete?.(library, status);
    else options.ready?.(library, status);
  }

  async function run(library: Library, action: Operation, poll = false) {
    const { id } = library;
    const current = state(id);
    if (disposed || current.busy) return;
    const session: Session = sessions.get(id) ?? { generation: 0, failures: 0 };
    if (action === 'start' && session.task) return;
    if (action === 'status' && !poll && session.task) return;
    clearTimeout(session.timer);
    sessions.set(id, session);
    const token = ++session.generation;
    const live = () => !disposed && token === session.generation;
    if (!poll) change(id, { busy: true, error: '' });
    if (action === 'cancel' && session.task) tasks.progress(session.task.id, { cancelling: true });
    async function request(command: Operation) {
      const status = await options.request(
        command,
        id,
        command === 'cancel' ? current.status?.job?.id : undefined,
      );
      if (
        status?.library_id !== id ||
        (status.job && 'library_id' in status.job && status.job.library_id !== id)
      )
        throw new Error('返回的任务与当前图片库不一致。');
      return status;
    }
    try {
      // After a disconnect, recover the existing job before attempting a restart.
      if (
        action === 'start' &&
        (!current.status?.pending || current.error || indexRunning(current.status))
      ) {
        const latest = await request('status');
        if (!live()) return;
        if (indexRunning(latest) || !latest.pending) {
          apply(library, session, latest, false);
          if (!indexRunning(latest)) options.ready?.(library, latest);
          return;
        }
      }
      const status = await request(action);
      if (live()) apply(library, session, status, action !== 'status');
    } catch (error) {
      if (!live()) return;
      let message = errorMessage(error);
      if (session.task) {
        const task = session.task.id;
        if (action === 'cancel') {
          tasks.progress(task, { cancelling: false });
          schedule(library, session);
        } else if (++session.failures < 3) {
          tasks.progress(task, { detail: '暂时无法读取进度，正在重试…' });
          schedule(library, session);
          return;
        } else {
          message = `无法确认${title}进度，后台任务可能仍在运行。请重新检查。\n${message}`;
          tasks.fail(task, message);
          session.task = undefined;
          session.failures = 0;
        }
      }
      change(id, { error: message });
      if (action !== 'status' || poll) options.error(library, message);
    } finally {
      if (live() && !poll) change(id, { busy: false });
    }
  }

  function cancel(library: Library, jobId?: string) {
    const job = state(library.id).status?.job;
    if (job?.status !== 'running' || (jobId && jobId !== job.id)) return;
    return run(library, 'cancel');
  }
  function dispose() {
    disposed = true;
    for (const session of sessions.values()) clearTimeout(session.timer);
    sessions.clear();
  }
  return {
    state,
    probe: (library: Library) => run(library, 'status'),
    start: (library: Library) => run(library, 'start'),
    cancel,
    dispose,
  };
}
export type FingerprintJob = ReturnType<typeof createIndexJob<FingerprintStatus>>;
