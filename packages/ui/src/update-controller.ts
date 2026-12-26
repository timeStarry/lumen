import {
  assertPrepared,
  installationBlocker,
  preparationTicket,
  updateError,
  type WorkspaceActivity,
} from './update-safety';

export type UnsupportedReason = 'portable' | 'development' | 'unsupported_platform' | 'browser';

export type UpdateState =
  | { kind: 'unsupported'; reason: UnsupportedReason }
  | { kind: 'idle' }
  | { kind: 'checking' }
  | { kind: 'up-to-date'; checkedAt: number }
  | {
      kind: 'available';
      version: string;
      notes: string;
      date?: string;
      error?: string;
      restartOnly?: boolean;
      manualOnly?: boolean;
      dismissed?: boolean;
    }
  | { kind: 'downloading'; version: string; received: number; total?: number }
  | { kind: 'installing'; version: string }
  | { kind: 'failed'; checkedAt: number; message: string };

export type DownloadEvent =
  | { event: 'Started'; data: { contentLength?: number } }
  | { event: 'Progress'; data: { chunkLength: number } }
  | { event: 'Finished' };

export interface AvailableUpdate {
  version: string;
  body?: string;
  date?: string;
  download(onEvent: (e: DownloadEvent) => void): Promise<void>;
  install(): Promise<void>;
  close?(): Promise<void>;
}

export interface UpdateEffects {
  support(): Promise<{ supported: boolean; can_check?: boolean; kind: string }>;
  check(): Promise<AvailableUpdate | null>;
  prepare(): Promise<unknown>;
  resume(ticket: string): Promise<unknown>;
  relaunch(): Promise<void>;
  now(): number;
  setTimer(fn: () => void, ms: number): () => void;
  readAuto(): boolean;
  writeAuto(value: boolean): void;
}

export const FIRST_CHECK_DELAY_MS = 10_000;
export const CHECK_INTERVAL_MS = 86_400_000;

const UNSUPPORTED_REASONS: readonly UnsupportedReason[] = [
  'portable',
  'development',
  'unsupported_platform',
  'browser',
];

function unsupportedReason(kind: string): UnsupportedReason {
  return (UNSUPPORTED_REASONS as readonly string[]).includes(kind)
    ? (kind as UnsupportedReason)
    : 'unsupported_platform';
}

function releaseUpdate(update: AvailableUpdate | null) {
  void update?.close?.().catch(() => {});
}

function isBusy(state: UpdateState): boolean {
  return state.kind === 'checking' || state.kind === 'downloading' || state.kind === 'installing';
}

export function createUpdateController(effects: UpdateEffects) {
  let current: UpdateState = { kind: 'idle' };
  let canCheck = false;
  let canInstall = false;
  let disposed = false;
  let lastCheckedAt: number | null = null;
  let pending: AvailableUpdate | null = null;
  let downloaded = false;
  let installed = false;
  let activity: WorkspaceActivity | undefined;
  function replaceUpdate(next: AvailableUpdate | null) {
    if (pending !== next) releaseUpdate(pending);
    pending = next;
    downloaded = false;
    installed = false;
  }
  let cancelTimer: (() => void) | null = null;
  const listeners = new Set<(state: UpdateState) => void>();

  function set(next: UpdateState) {
    current = next;
    for (const listener of [...listeners]) listener(next);
  }

  function clearTimer() {
    const cancel = cancelTimer;
    cancelTimer = null;
    cancel?.();
  }

  function schedule(ms: number) {
    clearTimer();
    if (disposed || !canCheck) return;
    cancelTimer = effects.setTimer(() => {
      cancelTimer = null;
      void automaticCheck();
    }, ms);
  }

  async function runCheck() {
    if (disposed || !canCheck || isBusy(current) || installed) return;
    set({ kind: 'checking' });
    try {
      const update = await effects.check();
      if (disposed) return releaseUpdate(update);
      lastCheckedAt = effects.now();
      replaceUpdate(update);
      if (update) {
        set({
          kind: 'available',
          version: update.version,
          notes: update.body ?? '',
          date: update.date,
          ...(canInstall ? {} : { manualOnly: true }),
        });
      } else {
        set({ kind: 'up-to-date', checkedAt: lastCheckedAt });
      }
    } catch (error) {
      if (disposed) return;
      lastCheckedAt = effects.now();
      replaceUpdate(null);
      set({ kind: 'failed', checkedAt: lastCheckedAt, message: updateError(error) });
    }
  }

  async function automaticCheck() {
    await runCheck();
    if (!disposed && effects.readAuto()) schedule(CHECK_INTERVAL_MS);
  }

  return {
    watchActivity(value: WorkspaceActivity) {
      activity = value;
      return () => {
        if (activity === value) activity = undefined;
      };
    },
    state(): UpdateState {
      return current;
    },
    canInstall(): boolean {
      return canInstall;
    },
    subscribe(listener: (state: UpdateState) => void): () => void {
      if (disposed) return () => {};
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    async start(): Promise<void> {
      if (disposed) return;
      let result: { supported: boolean; can_check?: boolean; kind: string };
      try {
        const answer = await effects.support();
        // A missing or malformed answer is as untrustworthy as a failed one.
        result =
          answer && typeof answer.supported === 'boolean'
            ? answer
            : { supported: false, can_check: false, kind: 'unsupported_platform' };
      } catch {
        // Unknown support means the updater cannot be trusted here; never throw out of start.
        result = { supported: false, can_check: false, kind: 'unsupported_platform' };
      }
      if (disposed) return;
      canInstall = result.supported;
      canCheck =
        typeof result.can_check === 'boolean'
          ? result.can_check
          : result.supported || result.kind === 'portable';
      if (!canCheck) {
        clearTimer();
        set({ kind: 'unsupported', reason: unsupportedReason(result.kind) });
        return;
      }
      set({ kind: 'idle' });
      if (effects.readAuto()) schedule(FIRST_CHECK_DELAY_MS);
    },
    checkNow(): Promise<void> {
      return runCheck();
    },
    async install(): Promise<void> {
      if (disposed || !canInstall || current.kind !== 'available' || current.manualOnly || !pending)
        return;
      const update = pending;
      const version = update.version;
      const notes = current.notes;
      const date = current.date;
      const retry = (error: unknown) => {
        if (!disposed)
          set({
            kind: 'available',
            version,
            notes,
            date,
            error: updateError(error),
            ...(installed ? { restartOnly: true } : {}),
          });
      };
      const reason = installationBlocker(activity);
      if (reason) return retry(reason);
      let ticket: string | undefined;
      let failure: string | undefined;
      let phase: 'download' | 'prepare' | 'install' = 'prepare';
      try {
        if (!downloaded && !installed) {
          phase = 'download';
          let received = 0;
          let total: number | undefined;
          set({ kind: 'downloading', version, received, total });
          await update.download((e) => {
            if (disposed || current.kind !== 'downloading') return;
            if (e.event === 'Started') total = e.data.contentLength;
            else if (e.event === 'Progress') received += e.data.chunkLength;
            set({ kind: 'downloading', version, received, total });
          });
          downloaded = true;
          phase = 'prepare';
        }
        if (disposed) return;
        // Windows exits from inside install(). Recheck both the UI's batch
        // scope and the service's pending writes after the download.
        const blocked = installationBlocker(activity);
        if (blocked) throw new Error(blocked);
        set({ kind: 'installing', version });
        const report = await effects.prepare();
        ticket = preparationTicket(report);
        assertPrepared(report);
        if (disposed) return;
        const changed = installationBlocker(activity);
        if (changed) throw new Error(changed);
        if (!installed) {
          // The updater can consume the native byte handle even on failure.
          downloaded = false;
          phase = 'install';
          await update.install();
          installed = true;
        }
        if (!disposed) await effects.relaunch();
      } catch (error) {
        const detail = updateError(error);
        if (installed) failure = '更新已经安装，自动重启失败。请重新启动应用。';
        else if (phase === 'download') {
          failure = /timeout|timed? ?out|deadline has elapsed/i.test(detail)
            ? '更新下载超时，请检查网络后重试。'
            : `更新下载失败，请重试。${detail}`;
        } else if (phase === 'install') failure = `安装失败，请重试。${detail}`;
        else failure = detail;
      } finally {
        if (ticket) await effects.resume(ticket).catch(() => {});
        if (disposed) replaceUpdate(null);
        else if (failure !== undefined) retry(failure);
      }
    },
    dismiss(): void {
      if (current.kind === 'available' && !current.dismissed) {
        set({ ...current, dismissed: true });
      }
    },
    setAuto(value: boolean): void {
      effects.writeAuto(value);
      if (!value) {
        clearTimer();
        return;
      }
      // Never checked yet: behave like a fresh start. Otherwise wait a full interval
      // so toggling the preference does not trigger an immediate network request.
      schedule(lastCheckedAt === null ? FIRST_CHECK_DELAY_MS : CHECK_INTERVAL_MS);
    },
    dispose(): void {
      disposed = true;
      if (!isBusy(current)) replaceUpdate(null);
      clearTimer();
      listeners.clear();
    },
  };
}
