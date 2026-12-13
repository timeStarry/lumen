import { describe, expect, it } from 'vitest';
import type { ImportResult } from '../src/model';
import { importOutcome } from '../src/import/result-state';

type ItemStatus = ImportResult['items'][number]['status'];

function job(...statuses: ItemStatus[]): ImportResult {
  const count = (status: ItemStatus) => statuses.filter((entry) => entry === status).length;
  return {
    id: 'job', plan_id: 'plan', source: '/card', destination: '/photos',
    started_at: '', originals_retained: true, status: 'completed', total: statuses.length,
    copied: count('copied'), duplicates: count('duplicate') + count('likely_duplicate'),
    failed: count('failed'), backup_destination: '/backup', backup_copied: 0, backup_failed: 0,
    items: statuses.map((status, i) => ({
      status, source: '/card/' + i, destination: '/photos/' + i, size: 1,
    })),
  };
}

describe('per-item import results', () => {
  it('never calls a heuristic match an existing, verified or backed up file', () => {
    const source = job('likely_duplicate');
    const result = importOutcome(source);
    expect(result.warning).toBe(true);
    expect(result.title).toContain('疑似重复');
    expect(result.note).toContain('未复制到主库或副盘');
    expect(result.skipped).toBe('疑似重复 1 项');
    expect(result.backup?.message).toContain('未执行副盘备份');
    expect(source.duplicates).toBe(1);
    const withoutBackup = importOutcome({ ...source, backup_destination: undefined });
    expect(withoutBackup.note).not.toContain('副盘');
    expect(withoutBackup.backup).toBeUndefined();
  });

  it('separates exact, likely, unselected and new writes in the same job', () => {
    const mixed = importOutcome({
      ...job('copied', 'duplicate', 'likely_duplicate'), skipped_unselected: 2, backup_copied: 1,
    });
    expect(mixed.skipRows).toEqual([['重复跳过', '1'], ['疑似重复', '1'], ['未勾选', '2']]);
    expect(mixed.backup?.message).toContain('仅处理了 2 项');
    expect(mixed.backup?.message).not.toContain('已核验');
  });

  it('warns on old counters without receipts, failed primary writes and stopped jobs', () => {
    const old = importOutcome({ ...job('duplicate'), items: [] });
    expect(old.warning).toBe(true);
    expect(old.skipped).toBe('跳过原因待核对 1 项');
    expect(old.backup?.message).toContain('无法确认');
    const failed = importOutcome({ ...job('failed'), status: 'failed' });
    expect(failed.backup?.message).toContain('未执行副盘备份');
    for (const source of [
      { ...job('copied'), journal_error: 'full' },
      { ...job('copied'), status: 'cancelled' as const },
      { ...job('copied'), status: 'interrupted' as const },
      { ...job('copied'), total: 2 },
      { ...job('copied'), backup_failed: undefined },
      { ...job('copied', 'failed'), status: 'partial' as const },
    ]) {
      const outcome = importOutcome(source);
      expect(outcome.backup?.warning).toBe(true);
      expect(outcome.backup?.message).not.toContain('已核验');
    }
  });

  it('still distinguishes a successful matching backup from a failed or newly repaired one', () => {
    const existing = importOutcome(job('duplicate'));
    expect(existing.warning).toBe(false);
    expect(existing.backup?.message).toEqual('副盘已核验，新增 0 项');
    const failed = importOutcome({ ...job('copied'), status: 'partial', backup_failed: 1 });
    expect(failed.title).toBe('主库已完成，副盘备份不完整');
    expect(failed.backup?.message).toContain('1 项备份失败');
    const repaired = importOutcome({ ...job('duplicate'), backup_copied: 1 });
    expect(repaired.backup?.message).toEqual('副盘已核验，新增 1 项');
  });
});
