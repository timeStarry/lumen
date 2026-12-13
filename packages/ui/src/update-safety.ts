import type { TaskCenter } from './tasks';
import type { UndoHistory } from './undo';
import { safeStorageMessage } from './storage-error';

export interface WorkspaceActivity {
  overlay: () => unknown;
  busy: () => unknown;
  tasks: Pick<TaskCenter, 'running'>;
  history?: Pick<UndoHistory, 'pending'>;
  batchEditing?: () => boolean;
}

/** A multi-file export can be between IPC calls when the download finishes. */
export function installationBlocker(state?: WorkspaceActivity) {
  if (state?.overlay()) return '请先保存编辑并退出查看器，再安装更新。';
  if (
    state?.busy() ||
    state?.history?.pending() ||
    state?.batchEditing?.() ||
    state?.tasks
      .running()
      .some(({ kind }) => kind === 'export' || kind === 'pin' || kind === 'xmp' || kind === 'scan')
  ) {
    return '仍有操作正在进行，请等待完成后再安装更新。';
  }
  return '';
}

export function updateError(error: unknown): string {
  return safeStorageMessage(error).replace(/^E_[A-Z_]+:\s*/, '');
}

export function preparationTicket(value: unknown): string | undefined {
  if (!value || typeof value !== 'object' || !('ticket' in value)) return;
  return typeof value.ticket === 'string' && value.ticket.trim() ? value.ticket : undefined;
}

export function assertPrepared(value: unknown) {
  const report = value as Record<string, unknown> | undefined;
  if (
    report?.timed_out === true ||
    (typeof report?.pending_writes === 'number' && report.pending_writes > 0)
  ) {
    throw new Error('还有后台任务或写入未完成，请稍后重试。');
  }
  if (report?.timed_out !== false || report.pending_writes !== 0 || !preparationTicket(report)) {
    throw new Error('无法确认后台任务已安全停止，请重试。');
  }
}
