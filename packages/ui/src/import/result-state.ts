import type { ImportResult } from '../model';

export interface BackupMessage {
  warning: boolean;
  message: string;
}

/**
 * The legacy duplicate counter includes both exact and likely matches. Only a
 * successful copied/duplicate receipt is eligible for the secondary disk.
 * Its counter only tracks new writes, not matching copies already on disk.
 */
export function importOutcome(job: ImportResult) {
  const receipts = job.items ?? [];
  const counts = job.receipt_counts;
  let copied = counts?.copied ?? 0;
  let duplicate = counts?.duplicate ?? 0;
  let likely = counts?.likely_duplicate ?? 0;
  let failed = counts?.failed ?? 0;
  if (!counts) {
    for (const item of receipts) {
      switch (item.status) {
        case 'copied': copied++; break;
        case 'duplicate': duplicate++; break;
        case 'likely_duplicate': likely++; break;
        case 'failed': failed++; break;
      }
    }
  }
  const unknown = Math.max(0, job.duplicates - duplicate - likely);
  const complete =
    (counts?.total ?? receipts.length) === job.total &&
    copied + duplicate + likely + failed === job.total &&
    copied === job.copied &&
    failed === job.failed &&
    duplicate + likely === job.duplicates;
  const stopped = job.status === 'cancelled' || job.status === 'interrupted';
  const primaryComplete = complete && !failed && !likely && !job.journal_error && !stopped;
  const eligible = copied + duplicate;
  const backup = job.backup_destination
    ? backupMessage(job, eligible, complete, primaryComplete)
    : undefined;
  const skipRows: [string, string][] = [];
  if (duplicate) skipRows.push(['重复跳过', String(duplicate)]);
  if (likely) skipRows.push(['疑似重复', String(likely)]);
  if (unknown) skipRows.push(['跳过原因待核对', String(unknown)]);
  if (job.skipped_unselected) skipRows.push(['未勾选', String(job.skipped_unselected)]);

  const warning =
    job.status !== 'completed' ||
    !primaryComplete ||
    !!backup?.warning ||
    !!job.batch_error ||
    !!job.indexing_error ||
    !!job.indexing?.errors?.length;
  let title: string | undefined;
  if (primaryComplete && job.backup_failed) title = '主库已完成，副盘备份不完整';
  else if (job.status === 'completed' && likely) title = '导入结束，有疑似重复项待核对';
  else if (job.status === 'completed' && warning) title = '导入结束，请核对结果';

  let note: string | undefined;
  if (likely) {
    const skipped = job.backup_destination ? '未复制到主库或副盘' : '未复制到主库';
    note = `${likely} 项疑似重复，内容未经核实，本次${skipped}。请保留来源，重新扫描后按需勾选。`;
  } else if (!complete && !stopped) {
    note = '逐项记录不完整。请保留来源，核对目标文件后重新扫描。';
  }
  return {
    warning, title, note, backup, skipRows,
    skipped: skipRows.map(([label, count]) => `${label} ${count} 项`).join('，'),
  };
}

function backupMessage(
  job: ImportResult,
  eligible: number,
  complete: boolean,
  primaryComplete: boolean,
): BackupMessage {
  const added = job.backup_copied;
  const failed = job.backup_failed;
  const progress = added == null ? '' : `副盘新增 ${added} 项。`;
  let message: string;
  if (failed) {
    message = `${progress}${failed} 项备份失败。请保留来源，重新扫描后补齐。`;
  } else if (job.status === 'cancelled' || job.status === 'interrupted') {
    message = `${progress}备份可能未完成，请保留来源以便继续。`;
  } else if (
    job.journal_error || !complete || added == null || failed == null ||
    added > eligible || job.backup_errors?.length
  ) {
    message = `${progress}无法确认备份是否完整，请保留来源并核对副盘。`;
  } else if (!eligible) {
    message = '没有可备份的文件，本次未执行副盘备份。请保留来源。';
  } else if (!primaryComplete || job.status !== 'completed') {
    message = `${progress}副盘仅处理了 ${eligible} 项，请保留来源并核对其余文件。`;
  } else {
    return { warning: false, message: `副盘已核验，新增 ${added} 项` };
  }
  return { warning: true, message };
}
