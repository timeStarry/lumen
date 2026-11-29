export interface QueueOptions {
  signal?: AbortSignal;
  /**
   * After dispatch, an abort rejects the caller at once while the operation keeps its slot
   * until it settles. For image loads whose backend work cannot be interrupted.
   */
  rejectInFlightOnAbort?: boolean;
}
export interface PreviewRequestOptions extends QueueOptions {
  source?: 'local' | 'remote';
  priority?: 'thumbnail' | 'viewer';
}
export function isQueueAbort(error: unknown): boolean {
  return error instanceof Error && error.name === 'AbortError';
}
export function abortError(message = 'Preview request cancelled before dispatch'): Error {
  const error = new Error(message);
  error.name = 'AbortError';
  return error;
}
// Cancellation removes only waiting work. Once started, an operation owns its slot until it
// settles; AbortSignal cannot interrupt an already issued Tauri call or protocol render.
export function createConcurrencyLimit(limit: number, order: 'fifo' | 'lifo' = 'fifo') {
  if (!Number.isInteger(limit) || limit < 1) throw new Error('Concurrency limit must be positive');
  let active = 0;
  const waiting: Array<{ start: () => void }> = [];
  function removeWaiting(entry: { start: () => void }) {
    const idx = waiting.indexOf(entry);
    if (idx >= 0) waiting.splice(idx, 1);
  }
  function release() {
    active--;
    while (active < limit && waiting.length) {
      const next = order === 'lifo' ? waiting.pop()! : waiting.shift()!;
      next.start();
    }
  }
  return function limited<T>(operation: () => Promise<T>, options: QueueOptions = {}): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const { signal } = options;
      let pending = true;
      const entry = { start };
      function cancel() {
        if (!pending) return;
        pending = false;
        removeWaiting(entry);
        signal?.removeEventListener('abort', cancel);
        reject(abortError());
      }
      function start() {
        if (!pending) return;
        if (signal?.aborted) {
          cancel();
          return;
        }
        pending = false;
        signal?.removeEventListener('abort', cancel);
        active++;
        const detach = () => reject(abortError('Preview request cancelled in flight'));
        if (options.rejectInFlightOnAbort)
          signal?.addEventListener('abort', detach, { once: true });
        const settle = () => {
          signal?.removeEventListener('abort', detach);
          release();
        };
        try {
          Promise.resolve(operation()).then(
            (value) => {
              settle();
              resolve(value);
            },
            (error) => {
              settle();
              reject(error);
            },
          );
        } catch (error) {
          settle();
          reject(error);
        }
      }
      if (signal?.aborted) {
        cancel();
        return;
      }
      if (active < limit) start();
      else {
        waiting.push(entry);
        signal?.addEventListener('abort', cancel, { once: true });
      }
    });
  };
}
/** Rejects as soon as `signal` aborts; otherwise mirrors `promise`. */
export function untilAborted<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(abortError('Preview request cancelled in flight'));
  return new Promise<T>((resolve, reject) => {
    const abort = () => reject(abortError('Preview request cancelled in flight'));
    signal.addEventListener('abort', abort, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener('abort', abort));
  });
}
function createChannelScheduler(thumbnailLimit: number, viewerLimit: number) {
  if (!Number.isInteger(thumbnailLimit) || thumbnailLimit < 1)
    throw new Error('Concurrency limit must be positive');
  if (!Number.isInteger(viewerLimit) || viewerLimit < 1)
    throw new Error('Concurrency limit must be positive');

  let viewerActive = 0;
  let thumbActive = 0;
  const viewerWaiting: Array<{ start: () => void }> = [];
  const thumbWaiting: Array<{ start: () => void }> = [];

  function removeWaiting(list: Array<{ start: () => void }>, entry: { start: () => void }) {
    const idx = list.indexOf(entry);
    if (idx >= 0) list.splice(idx, 1);
  }

  function drain() {
    while (viewerActive < viewerLimit && viewerWaiting.length) {
      viewerWaiting.shift()!.start();
    }
    // Pause new thumbnail dispatches while any viewer operation is active or waiting
    // on the same channel so filmstrip/grid thumbnails do not starve SMB/network
    // bandwidth needed by the interactive photo viewer.
    while (
      viewerActive === 0 &&
      viewerWaiting.length === 0 &&
      thumbActive < thumbnailLimit &&
      thumbWaiting.length
    ) {
      thumbWaiting.pop()!.start();
    }
  }

  function enqueue<T>(
    lane: 'viewer' | 'thumbnail',
    operation: () => Promise<T>,
    options: QueueOptions = {},
  ): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const { signal } = options;
      const list = lane === 'viewer' ? viewerWaiting : thumbWaiting;
      let pending = true;
      const entry = { start };

      function cancel() {
        if (!pending) return;
        pending = false;
        removeWaiting(list, entry);
        signal?.removeEventListener('abort', cancel);
        reject(abortError());
        drain();
      }

      function start() {
        if (!pending) return;
        if (signal?.aborted) {
          cancel();
          return;
        }
        pending = false;
        signal?.removeEventListener('abort', cancel);
        if (lane === 'viewer') viewerActive++;
        else thumbActive++;
        const detach = () => reject(abortError('Preview request cancelled in flight'));
        if (options.rejectInFlightOnAbort)
          signal?.addEventListener('abort', detach, { once: true });
        const settle = () => {
          signal?.removeEventListener('abort', detach);
          if (lane === 'viewer') viewerActive--;
          else thumbActive--;
          drain();
        };
        try {
          Promise.resolve(operation()).then(
            (value) => {
              settle();
              resolve(value);
            },
            (error) => {
              settle();
              reject(error);
            },
          );
        } catch (error) {
          settle();
          reject(error);
        }
      }

      if (signal?.aborted) {
        cancel();
        return;
      }
      const canStartNow =
        lane === 'viewer'
          ? viewerActive < viewerLimit
          : viewerActive === 0 && viewerWaiting.length === 0 && thumbActive < thumbnailLimit;
      if (canStartNow) start();
      else {
        list.push(entry);
        signal?.addEventListener('abort', cancel, { once: true });
      }
    });
  }

  return enqueue;
}

export function createPreviewScheduler(limits: { thumbnail?: number; viewer?: number } = {}) {
  const thumbLimit = limits.thumbnail ?? 4;
  const viewerLimit = limits.viewer ?? 2;
  const channels = {
    local: createChannelScheduler(thumbLimit, viewerLimit),
    remote: createChannelScheduler(thumbLimit, viewerLimit),
  };
  return <T>(operation: () => Promise<T>, options: PreviewRequestOptions = {}): Promise<T> =>
    channels[options.source ?? 'local'](options.priority ?? 'thumbnail', operation, options);
}
