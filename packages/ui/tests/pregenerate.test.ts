import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PregenerateProgress } from '../src/api';
import { createPregeneration } from '../src/library/pregenerate';
import { createTaskCenter } from '../src/tasks';

type Emit = (event: { payload: PregenerateProgress }) => void;
const native = vi.hoisted(() => ({
  desktop: true,
  readPregenerate: vi.fn<() => boolean>(),
  pregeneratePreviews:
    vi.fn<(libraryId: string, tier: string, jobId: string) => Promise<PregenerateProgress>>(),
  cancelPregeneration: vi.fn<(jobId: string) => Promise<boolean>>(),
  listen: vi.fn<(name: string, handler: Emit) => Promise<() => void>>(),
}));

vi.mock('../src/api', () => native);
vi.mock('@tauri-apps/api/event', () => ({ listen: native.listen }));

const library = { id: 'local', name: '相册' };

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => (resolve = done));
  return { promise, resolve };
}

function report(overrides: Partial<PregenerateProgress> = {}, index = 0): PregenerateProgress {
  const [libraryId, , jobId] = native.pregeneratePreviews.mock.calls[index];
  return {
    job_id: jobId,
    library_id: libraryId,
    status: 'completed',
    total: 8,
    processed: 8,
    rendered: 8,
    cached: 0,
    failed: 0,
    skipped: 0,
    cancelled: false,
    skip_reason: null,
    error: null,
    ...overrides,
  };
}

function setup() {
  const tasks = createTaskCenter({ settleMs: 0 });
  const controller = createPregeneration(tasks, () => 't512');
  const job = deferred<PregenerateProgress>();
  native.pregeneratePreviews.mockReturnValueOnce(job.promise);
  const emit = (payload: PregenerateProgress) => native.listen.mock.calls[0][1]({ payload });
  return { tasks, controller, job, emit };
}

describe('thumbnail pregeneration', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.resetAllMocks();
    native.readPregenerate.mockReturnValue(true);
    native.listen.mockResolvedValue(() => {});
    native.cancelPregeneration.mockResolvedValue(true);
  });
  afterEach(() => vi.useRealTimers());

  it('waits for a real terminal report even after a long silence or a listener failure', async () => {
    const { tasks, controller, job } = setup();
    native.listen.mockRejectedValueOnce(new Error('listener unavailable'));
    controller.start(library);
    controller.start(library);
    expect(native.pregeneratePreviews).toHaveBeenCalledTimes(1);
    expect(native.pregeneratePreviews).toHaveBeenCalledWith('local', 't512', expect.any(String));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(tasks.isRunning('pregenerate', library.id)).toBe(true);
    job.resolve(report({ rendered: 3, cached: 5 }));
    await job.promise;
    expect(tasks.tasks()[0]).toMatchObject({
      status: 'completed',
      detail: '新生成 3 张 · 已有缓存 5 张',
      processed: 8,
    });
  });

  it('ignores stale, cross-library, regressive and terminal events, keeping exact cancellation counts', async () => {
    const { tasks, controller, job, emit } = setup();
    controller.start(library);
    const progress = report({ status: 'running', rendered: 2, processed: 2 });
    emit(progress);
    emit(report({ status: 'running', job_id: 'old-job' }));
    emit(report({ status: 'running', library_id: 'other' }));
    emit(report({ status: 'running', processed: 1, rendered: 1 }));
    emit(report());
    expect(tasks.tasks()[0]).toMatchObject({ status: 'running', processed: 2, total: 8 });
    const stop = tasks.tasks()[0].onCancel!;
    stop();
    stop();
    expect(native.cancelPregeneration).toHaveBeenCalledTimes(1);
    expect(native.cancelPregeneration).toHaveBeenCalledWith(progress.job_id);
    expect(tasks.tasks()[0].cancelling).toBe(true);
    job.resolve(
      report({ status: 'cancelled', cancelled: true, rendered: 2, cached: 1, processed: 3 }),
    );
    await job.promise;
    expect(tasks.tasks()[0]).toMatchObject({
      status: 'cancelled',
      processed: 3,
      total: 8,
      onCancel: undefined,
      cancelling: undefined,
    });
    expect(tasks.failedCount()).toBe(0);
    emit(report());
    expect(tasks.tasks()[0].status).toBe('cancelled');
  });

  it('permits a manual request when automatic rendering is off and explains a policy skip', async () => {
    const { tasks, controller, job } = setup();
    native.readPregenerate.mockReturnValue(false);
    controller.start(library);
    expect(tasks.tasks()).toHaveLength(0);
    controller.start(library, 'manual');
    job.resolve(report({ status: 'skipped', skip_reason: 'memory_only', rendered: 0, skipped: 8 }));
    await job.promise;
    expect(tasks.tasks()[0]).toMatchObject({
      status: 'skipped',
      detail: expect.stringContaining('内存缓存'),
    });
  });

  it('allows retrying a failed cancellation and reports partial failures as failures', async () => {
    const { tasks, controller, job } = setup();
    native.cancelPregeneration.mockRejectedValueOnce(new Error('本地连接异常'));
    controller.start(library);
    tasks.tasks()[0].onCancel!();
    await vi.advanceTimersByTimeAsync(1);
    expect(tasks.tasks()[0]).toMatchObject({
      cancelling: false,
      detail: expect.stringContaining('可重试'),
    });
    tasks.tasks()[0].onCancel!();
    expect(native.cancelPregeneration).toHaveBeenCalledTimes(2);
    job.resolve(report({ status: 'failed', failed: 2, rendered: 5, skipped: 1 }));
    await job.promise;
    expect(tasks.tasks()[0]).toMatchObject({
      status: 'failed',
      error: '新生成 5 张 · 失败 2 张 · 跳过 1 张',
    });
  });

  it.each(['wrong-id', 'no-report', 'bad-sum', 'under-count'] as const)(
    'never infers success from an invalid result (%s)',
    async (invalid) => {
      const { tasks, controller, job } = setup();
      controller.start(library);
      const payload = {
        'wrong-id': report({ job_id: 'other' }),
        'no-report': null as unknown as PregenerateProgress,
        'bad-sum': report({ rendered: 4 }),
        'under-count': report({ processed: 4, rendered: 4 }),
      }[invalid];
      job.resolve(payload);
      await job.promise;
      expect(tasks.failedCount()).toBe(1);
    },
  );

  it('cancels outstanding work on disposal and unregisters a late listener', async () => {
    const { tasks, controller, job } = setup();
    const registration = deferred<() => void>();
    native.listen.mockReturnValueOnce(registration.promise);
    const stop = vi.fn();
    controller.start(library);
    controller.dispose();
    const result = report();
    expect(native.cancelPregeneration).toHaveBeenCalledWith(result.job_id);
    registration.resolve(stop);
    job.resolve(result);
    await Promise.all([registration.promise, job.promise]);
    expect(stop).toHaveBeenCalledOnce();
    expect(tasks.tasks()).toHaveLength(0);
  });
});
