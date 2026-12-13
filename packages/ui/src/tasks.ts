import { createSignal } from 'solid-js';
import { errorMessage } from './model';

export type TaskKind =
  | 'scan'
  | 'pregenerate'
  | 'capture_index'
  | 'fingerprint'
  | 'export'
  | 'pin'
  | 'xmp';
export type TaskStatus = 'running' | 'completed' | 'failed' | 'cancelled' | 'skipped';

/** Formats a positive duration in seconds into a concise Chinese ETA string. */
export function formatEtaSeconds(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const s = Math.max(1, Math.round(seconds));
  if (s < 60) return `约 ${s} 秒`;
  const m = Math.floor(s / 60);
  const remS = s % 60;
  if (m < 60) return remS >= 10 ? `约 ${m} 分 ${remS} 秒` : `约 ${m} 分钟`;
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return remM > 0 ? `约 ${h} 小时 ${remM} 分` : `约 ${h} 小时`;
}

/**
 * Estimates remaining time for a running background task once enough elapsed
 * work exists (>= 2s and at least 1 unit completed).
 */
export function estimateTaskEta(
  task: Pick<BackgroundTask, 'status' | 'startedAt' | 'processed' | 'total'>,
  now = Date.now(),
): string | undefined {
  if (task.status !== 'running') return undefined;
  const processed = task.processed ?? 0;
  const total = task.total ?? 0;
  if (processed <= 0 || total <= processed) return undefined;
  const elapsedSec = (now - task.startedAt) / 1000;
  if (elapsedSec < 2) return undefined;
  const rate = processed / elapsedSec;
  if (!Number.isFinite(rate) || rate <= 0) return undefined;
  const remainingSec = (total - processed) / rate;
  if (!Number.isFinite(remainingSec) || remainingSec > 24 * 3600) return undefined;
  return formatEtaSeconds(remainingSec);
}

export interface BackgroundTask {
  id: string;
  kind: TaskKind;
  libraryId?: string;
  title: string;
  progressLabel?: string;
  detail?: string;
  processed?: number;
  total?: number;
  status: TaskStatus;
  error?: string;
  cancelLabel?: string;
  cancelling?: boolean;
  onCancel?: () => void;
  startedAt: number;
  finishedAt?: number;
}

export interface TaskStartInput {
  kind: TaskKind;
  libraryId?: string;
  title: string;
  progressLabel?: string;
  detail?: string;
  processed?: number;
  total?: number;
  cancelLabel?: string;
  cancelling?: boolean;
  onCancel?: () => void;
}

export interface TaskProgressPatch {
  title?: string;
  progressLabel?: string;
  detail?: string;
  processed?: number;
  total?: number;
  cancelLabel?: string;
  cancelling?: boolean;
  onCancel?: () => void;
}

export interface TaskCenter {
  tasks: () => readonly BackgroundTask[];
  running: () => readonly BackgroundTask[];
  failedCount: () => number;
  isRunning: (kind?: TaskKind, libraryId?: string) => boolean;
  start: (input: TaskStartInput) => string;
  progress: (id: string, patch: TaskProgressPatch) => void;
  complete: (id: string, detail?: string) => void;
  cancelled: (id: string, detail?: string) => void;
  skipped: (id: string, detail?: string) => void;
  fail: (id: string, error: string) => void;
  dismiss: (id: string) => void;
  clearFinished: () => void;
  run: <T>(
    input: TaskStartInput,
    work: (controls: { id: string; progress: (patch: TaskProgressPatch) => void }) => Promise<T>,
    onDoneDetail?: (value: T) => string | undefined,
  ) => Promise<T>;
}

const DEFAULT_SETTLE_MS = 4500;
const MAX_HISTORY = 12;

/**
 * Non-blocking background task coordinator. Long-running scans, preview pre-generation,
 * and batch exports report progress here instead of locking the entire workspace UI.
 */
export function createTaskCenter(options?: { settleMs?: number }): TaskCenter {
  const settleMs = options?.settleMs ?? DEFAULT_SETTLE_MS;
  const [list, setList] = createSignal<BackgroundTask[]>([]);
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let seq = 0;

  function clearTimer(id: string) {
    const timer = timers.get(id);
    if (timer !== undefined) {
      clearTimeout(timer);
      timers.delete(id);
    }
  }

  function dismiss(id: string) {
    clearTimer(id);
    setList((prev) => prev.filter((item) => item.id !== id));
  }

  function trimHistory(items: BackgroundTask[]): BackgroundTask[] {
    if (items.length <= MAX_HISTORY) return items;
    const active = items.filter((item) => item.status === 'running');
    const finished = items.filter((item) => item.status !== 'running');
    const keepFinished = Math.max(0, MAX_HISTORY - active.length);
    const cutoff = Math.max(0, finished.length - keepFinished);
    for (const item of finished.slice(0, cutoff)) clearTimer(item.id);
    return [...active, ...finished.slice(cutoff)];
  }

  function start(input: TaskStartInput): string {
    const id = `task-${++seq}`;
    const entry: BackgroundTask = {
      id,
      kind: input.kind,
      libraryId: input.libraryId,
      title: input.title,
      progressLabel: input.progressLabel,
      detail: input.detail,
      processed: input.processed,
      total: input.total,
      cancelLabel: input.cancelLabel,
      cancelling: input.cancelling,
      onCancel: input.onCancel,
      status: 'running',
      startedAt: Date.now(),
    };
    setList((prev) => trimHistory([...prev, entry]));
    return id;
  }

  function progress(id: string, patch: TaskProgressPatch) {
    setList((prev) =>
      prev.map((item) =>
        item.id === id && item.status === 'running'
          ? {
              ...item,
              ...(patch.title !== undefined ? { title: patch.title } : {}),
              ...(patch.progressLabel !== undefined ? { progressLabel: patch.progressLabel } : {}),
              ...(patch.detail !== undefined ? { detail: patch.detail } : {}),
              ...(patch.processed !== undefined ? { processed: patch.processed } : {}),
              ...(patch.total !== undefined ? { total: patch.total } : {}),
              ...(patch.cancelLabel !== undefined ? { cancelLabel: patch.cancelLabel } : {}),
              ...(patch.cancelling !== undefined ? { cancelling: patch.cancelling } : {}),
              ...(patch.onCancel !== undefined ? { onCancel: patch.onCancel } : {}),
            }
          : item,
      ),
    );
  }

  function finish(id: string, status: Exclude<TaskStatus, 'running'>, detail?: string) {
    if (!list().some((item) => item.id === id && item.status === 'running')) return;
    clearTimer(id);
    const finishedAt = Date.now();
    setList((prev) =>
      prev.map((item) =>
        item.id === id
          ? {
              ...item,
              status,
              cancelling: undefined,
              onCancel: undefined,
              ...(status === 'failed' ? { error: detail } : detail !== undefined ? { detail } : {}),
              ...(status === 'completed' && item.total !== undefined
                ? { processed: item.total }
                : {}),
              finishedAt,
            }
          : item,
      ),
    );
    if (status !== 'failed' && settleMs > 0) {
      timers.set(
        id,
        setTimeout(() => dismiss(id), settleMs),
      );
    }
  }

  const complete = (id: string, detail?: string) => finish(id, 'completed', detail);
  const cancelled = (id: string, detail?: string) => finish(id, 'cancelled', detail);
  const skipped = (id: string, detail?: string) => finish(id, 'skipped', detail);
  const fail = (id: string, error: string) => finish(id, 'failed', error);

  function clearFinished() {
    for (const item of list()) {
      if (item.status !== 'running') clearTimer(item.id);
    }
    setList((prev) => prev.filter((item) => item.status === 'running'));
  }

  const tasks = () => {
    const all = list();
    const active = all.filter((item) => item.status === 'running');
    const rest = all.filter((item) => item.status !== 'running').reverse();
    return [...active, ...rest];
  };

  const running = () => list().filter((item) => item.status === 'running');
  const failedCount = () => list().filter((item) => item.status === 'failed').length;

  function isRunning(kind?: TaskKind, libraryId?: string): boolean {
    return running().some(
      (item) =>
        (kind === undefined || item.kind === kind) &&
        (libraryId === undefined || item.libraryId === libraryId),
    );
  }

  async function run<T>(
    input: TaskStartInput,
    work: (controls: { id: string; progress: (patch: TaskProgressPatch) => void }) => Promise<T>,
    onDoneDetail?: (value: T) => string | undefined,
  ): Promise<T> {
    const id = start(input);
    try {
      const value = await work({
        id,
        progress: (patch) => progress(id, patch),
      });
      complete(id, onDoneDetail?.(value));
      return value;
    } catch (err) {
      fail(id, errorMessage(err));
      throw err;
    }
  }

  return {
    tasks,
    running,
    failedCount,
    isRunning,
    start,
    progress,
    complete,
    cancelled,
    skipped,
    fail,
    dismiss,
    clearFinished,
    run,
  };
}
