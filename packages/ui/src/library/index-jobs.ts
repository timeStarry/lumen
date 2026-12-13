import { execute } from '../api';
import { bytes, type CaptureIndexStatus, type FingerprintStatus, type Library } from '../model';
import type { TaskCenter } from '../tasks';
import { createIndexJob } from './index-job';

function captureSummary(status: CaptureIndexStatus) {
  const failed = status.job?.failed ? ` · 本次失败 ${status.job.failed}` : '';
  return `已知 ${status.known} · 未获得 ${status.missing} · 待索引 ${status.pending}${failed}`;
}

export function captureIndexMenuTitle(status?: CaptureIndexStatus): string {
  if (!status) return '按需读取拍摄信息，不增加原图缓存。';
  const prefix =
    (status.job?.failed || status.job?.status === 'failed') && status.pending > 0
      ? '上次未完成，点击重试剩余待索引照片。'
      : '按需读取拍摄信息，不增加原图缓存。';
  return `${prefix}${captureSummary(status)}。未获得包括未记录、格式暂不支持或记录无效。`;
}

export function createIndexJobs(options: {
  tasks: TaskCenter;
  current: () => string | undefined;
  error: (message: string) => void;
  notice: (message: string) => void;
  refresh: (id: string) => void;
}) {
  const report = (library: Library, message: string) => {
    if (options.current() === library.id) options.error(message);
  };
  const capture = createIndexJob<CaptureIndexStatus>({
    kind: 'capture_index',
    title: '拍摄时间索引',
    tasks: options.tasks,
    request: (action, library_id, jobId) =>
      execute('library.capture_index.' + action, {
        library_id,
        ...(jobId ? { job_id: jobId } : {}),
      }),
    progress: (status) => {
      const job = status.job!;
      return `${job.status === 'stopping' ? '正在停止' : '读取'} ${job.processed} / ${job.total} · ${captureSummary(status)}`;
    },
    ready(library, status) {
      if (options.current() === library.id)
        options.notice(`无需补全拍摄时间（${captureSummary(status)}）。`);
    },
    complete(library, status) {
      const job = status.job!;
      if (options.current() === library.id) {
        if (job.status === 'failed') {
          options.error(job.error || '拍摄时间索引未完成，可重试剩余照片。');
        } else if (job.status === 'cancelled') {
          options.notice('已停止，已读取的结果已保留。');
        } else {
          options.notice(
            `拍摄时间索引完成${job.failed ? `，${job.failed} 项待重试` : ''}（${captureSummary(status)}）。`,
          );
        }
      }
      options.refresh(library.id);
    },
    error: report,
  });

  const fingerprint = createIndexJob<FingerprintStatus>({
    kind: 'fingerprint',
    title: '内容指纹',
    tasks: options.tasks,
    request: (action, library_id, jobId) =>
      execute('library.fingerprint.' + action, {
        library_id,
        ...(jobId ? { job_id: jobId } : {}),
      }),
    progress: (status) => {
      const job = status.job!;
      return `${job.processed} / ${job.total} · 已读取 ${bytes(job.bytes_read)}`;
    },
    error: report,
  });
  return {
    capture,
    fingerprint,
    startCapture(library: Library) {
      options.error('');
      options.notice('');
      return capture.start(library);
    },
    dispose() {
      capture.dispose();
      fingerprint.dispose();
    },
  };
}
