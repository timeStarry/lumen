import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createIndexJob } from '../src/library/index-job';
import type { FingerprintStatus, Library } from '../src/model';
import { createTaskCenter } from '../src/tasks';

const library: Library = { id: 'a', name: '测试库', root: '/photos', created_at: '2026' };
const pending: FingerprintStatus = {
  library_id: library.id,
  total: 3,
  pending: 3,
  pending_bytes: 70,
  known: 0,
  remote: false,
  job: null,
};
function status(phase: NonNullable<FingerprintStatus['job']>['status']): FingerprintStatus {
  return {
    ...pending,
    job: { id: 'job', status: phase, processed: 1, total: 3, bytes_read: 20, hashed: 1, failed: 0 },
  };
}

function setup() {
  const tasks = createTaskCenter({ settleMs: 0 });
  const request =
    vi.fn<(action: string, id: string, jobId?: string) => Promise<FingerprintStatus>>();
  const error = vi.fn();
  const complete = vi.fn();
  const job = createIndexJob<FingerprintStatus>({
    tasks,
    kind: 'fingerprint',
    title: '内容指纹',
    request,
    error,
    complete,
    progress: (s) => '已读取 ' + s.job!.bytes_read,
  });
  return { job, request, tasks, complete, error };
}

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

test('a transient poll failure retries, dismissing settings never creates a second poller', async () => {
  const { job, request, tasks, complete, error } = setup();
  request
    .mockResolvedValueOnce(status('running'))
    .mockRejectedValueOnce(new Error('transient'))
    .mockResolvedValueOnce(status('completed'));
  await job.probe(library);
  await job.probe(library);
  expect(request).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1000);
  expect(tasks.running()[0].detail).toContain('重试');
  await vi.advanceTimersByTimeAsync(8000);
  expect(complete).toHaveBeenCalledOnce();
  expect(error).not.toHaveBeenCalled();
  expect(request).toHaveBeenCalledTimes(3);
  expect(tasks.tasks()[0].status).toBe('completed');
});

test('permanent loss stops monitoring and retry rejoins the actual job without restarting it', async () => {
  const { job, request, tasks, complete, error } = setup();
  request.mockResolvedValueOnce(status('running')).mockRejectedValue(new Error('read failed'));
  await job.probe(library);
  await vi.advanceTimersByTimeAsync(10000);
  expect(tasks.running()).toHaveLength(0);
  expect(tasks.tasks()[0].error).toContain('后台任务可能仍在运行');
  expect(complete).not.toHaveBeenCalled();
  expect(error).toHaveBeenCalledOnce();
  expect(request).toHaveBeenCalledTimes(4);
  request.mockResolvedValue(status('running'));
  await job.start(library);
  expect(request.mock.calls.every(([action]) => action === 'status')).toBe(true);
  expect(tasks.running()).toHaveLength(1);
  job.dispose();
  await vi.advanceTimersByTimeAsync(3000);
  expect(request).toHaveBeenCalledTimes(5);
});

test('a late poll cannot regress the stopping state and cancel is scoped to the current job', async () => {
  const { job, request, tasks, complete } = setup();
  let release!: (data: FingerprintStatus) => void;
  request
    .mockResolvedValueOnce(status('running'))
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    )
    .mockResolvedValueOnce(status('stopping'))
    .mockResolvedValueOnce(status('cancelled'));
  await job.probe(library);
  await vi.advanceTimersByTimeAsync(1000);
  await job.cancel(library, 'other');
  expect(request).toHaveBeenCalledTimes(2);
  await job.cancel(library);
  expect(request).toHaveBeenLastCalledWith('cancel', 'a', 'job');
  release(status('running'));
  await vi.advanceTimersByTimeAsync(20);
  expect(tasks.running()[0].cancelling).toBe(true);
  await vi.advanceTimersByTimeAsync(2000);
  expect(complete).toHaveBeenCalledOnce();
  expect(tasks.tasks()[0].status).toBe('cancelled');
});

test('a rejected cancel keeps monitoring and exposes a second attempt', async () => {
  const { job, request, tasks, error } = setup();
  request
    .mockResolvedValueOnce(status('running'))
    .mockRejectedValueOnce(new Error('offline'))
    .mockResolvedValueOnce(status('completed'));
  await job.probe(library);
  await job.cancel(library);
  expect(error).toHaveBeenCalledOnce();
  expect(tasks.running()[0].cancelling).toBe(false);
  await vi.advanceTimersByTimeAsync(1500);
  expect(tasks.tasks()[0].status).toBe('completed');
});

test('empty and mismatched status responses never count as successful indexing', async () => {
  const { job, request, tasks, complete } = setup();
  request
    .mockResolvedValueOnce({ ...pending, library_id: 'b' })
    .mockResolvedValueOnce(status('running'))
    .mockResolvedValueOnce(pending);
  await job.probe(library);
  expect(job.state(library.id).status).toBeUndefined();
  expect(job.state(library.id).error).toContain('不一致');
  await job.probe(library);
  await vi.advanceTimersByTimeAsync(2000);
  expect(tasks.tasks()[0].status).toBe('failed');
  expect(complete).not.toHaveBeenCalled();
});
