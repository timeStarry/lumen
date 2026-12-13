import { listen } from '@tauri-apps/api/event';
import {
  cancelPregeneration,
  desktop,
  pregeneratePreviews,
  readPregenerate,
  type PregenerateProgress,
} from '../api';
import { errorMessage, type Library } from '../model';
import type { TaskCenter } from '../tasks';

type Run = {
  jobId: string;
  libraryId: string;
  taskId: string;
  processed: number;
  cancelling: boolean;
  cancelError?: string;
};

function matches(run: Run, report: PregenerateProgress) {
  if (report?.job_id !== run.jobId || report.library_id !== run.libraryId) return false;
  const { processed, total, rendered, cached, failed, skipped } = report;
  return (
    [processed, total, rendered, cached, failed, skipped].every(
      (count) => Number.isSafeInteger(count) && count >= 0,
    ) &&
    processed >= run.processed &&
    processed <= total &&
    rendered + cached + failed + skipped === processed
  );
}

function counts(report: PregenerateProgress) {
  const { rendered, cached, failed, skipped } = report;
  return [
    rendered && `新生成 ${rendered} 张`,
    cached && `已有缓存 ${cached} 张`,
    failed && `失败 ${failed} 张`,
    skipped && `跳过 ${skipped} 张`,
  ]
    .filter(Boolean)
    .join(' · ');
}

function skippedReason(report: PregenerateProgress) {
  if (report.skip_reason === 'memory_only') {
    return `已跳过 ${report.skipped} 张。当前仅使用内存缓存，无需预生成。`;
  }
  if (report.skip_reason === 'no_local_assets') return '已跳过，图片库中没有可预生成的本地影像。';
  return counts(report) || '已跳过，没有符合条件的影像。';
}

/** Events are optional hints. Only the matching command result can settle a task. */
export function createPregeneration(tasks: TaskCenter, tier: () => string) {
  const runs = new Map<string, Run>();
  let disposed = false;
  let listening = false;
  let stop: (() => void) | undefined;

  function update(run: Run, report: PregenerateProgress) {
    run.processed = report.processed;
    tasks.progress(run.taskId, {
      processed: report.processed,
      total: report.total,
      detail: run.cancelError || counts(report) || '正在检查缓存…',
    });
  }

  async function ensureListener() {
    if (listening) return;
    listening = true;
    try {
      const unlisten = await listen<PregenerateProgress>('pregenerate-progress', ({ payload }) => {
        const run = runs.get(payload?.job_id);
        if (run && payload.status === 'running' && matches(run, payload)) update(run, payload);
      });
      if (disposed) unlisten();
      else stop = unlisten;
    } catch {
      // A subsequent job can reconnect. This job will still get its final report via IPC.
      listening = false;
    }
  }

  async function cancel(run: Run) {
    if (run.cancelling || !runs.has(run.jobId)) return;
    run.cancelling = true;
    run.cancelError = undefined;
    tasks.progress(run.taskId, { cancelling: true });
    try {
      if (await cancelPregeneration(run.jobId)) return;
      run.cancelError = '未找到运行中的任务，正在等待最终结果。';
    } catch (error) {
      run.cancelError = `停止请求失败，可重试。${errorMessage(error)}`;
    }
    if (runs.has(run.jobId)) {
      run.cancelling = false;
      tasks.progress(run.taskId, { cancelling: false, detail: run.cancelError });
    }
  }

  async function execute(run: Run) {
    try {
      const report = await pregeneratePreviews(run.libraryId, tier(), run.jobId);
      if (disposed) return;
      if (!matches(run, report) || report.status === 'running') {
        throw new Error('未收到当前缩略图任务的有效结果，请重试。');
      }
      update(run, report);
      const { processed, total, status } = report;
      const detail = counts(report);
      if (status === 'cancelled') {
        const progress = total ? `（${processed} / ${total}）` : '';
        tasks.cancelled(run.taskId, [`已取消${progress}`, detail].filter(Boolean).join(' · '));
      } else if (status === 'failed' || report.failed > 0) {
        tasks.fail(
          run.taskId,
          [report.error, detail].filter(Boolean).join(' · ') || '缩略图生成失败',
        );
      } else if (status === 'skipped') {
        tasks.skipped(run.taskId, skippedReason(report));
      } else if (status === 'completed' && total > 0 && processed === total) {
        tasks.complete(run.taskId, detail);
      } else {
        tasks.fail(run.taskId, '缩略图任务返回的处理数量不完整，请重试。');
      }
    } catch (error) {
      if (!disposed) tasks.fail(run.taskId, errorMessage(error));
    } finally {
      runs.delete(run.jobId);
    }
  }

  function start(library: Pick<Library, 'id' | 'name'>, source: 'auto' | 'manual' = 'auto') {
    if (disposed || !desktop || (source === 'auto' && !readPregenerate())) return;
    if (tasks.isRunning('pregenerate', library.id)) return;
    void ensureListener();
    const run: Run = {
      jobId: crypto.randomUUID(),
      libraryId: library.id,
      taskId: tasks.start({
        kind: 'pregenerate',
        libraryId: library.id,
        title: `生成缩略图 · ${library.name}`,
        cancelLabel: `停止生成缩略图 · ${library.name}`,
        onCancel: () => void cancel(run),
      }),
      processed: 0,
      cancelling: false,
    };
    runs.set(run.jobId, run);
    void execute(run);
  }

  function dispose() {
    disposed = true;
    stop?.();
    for (const run of runs.values()) {
      if (!run.cancelling) void cancelPregeneration(run.jobId).catch(() => undefined);
      tasks.dismiss(run.taskId);
    }
    runs.clear();
  }

  return { start, dispose };
}
