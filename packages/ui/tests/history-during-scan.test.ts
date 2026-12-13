import { createRoot } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createImportHistory } from '../src/import/history';
import { importOutcome } from '../src/import/result-state';
import { describeScan } from '../src/import/scan-presentation';
import type { ImportResult } from '../src/model';

const job: ImportResult = {
  id: 'first',
  plan_id: 'scan',
  source: 'card',
  destination: 'library',
  status: 'completed',
  started_at: '2026-12-01',
  copied: 1,
  duplicates: 1,
  total: 2,
  failed: 0,
  originals_retained: true,
  items: [],
  receipt_counts: { total: 2, copied: 1, duplicate: 1, likely_duplicate: 0, failed: 0 },
};

describe('independent import history', () => {
  afterEach(() => vi.useRealTimers());

  it('expires the pending request, allows a retry and ignores the late result', async () => {
    vi.useFakeTimers();
    await createRoot(async (dispose) => {
      let complete!: (rows: ImportResult[]) => void;
      const slow = new Promise<ImportResult[]>((resolve) => {
        complete = resolve;
      });
      const read = vi.fn().mockReturnValueOnce(slow).mockResolvedValue([job]);
      const h = createImportHistory(read, 500);
      expect(read).not.toHaveBeenCalled();
      h.show();
      expect(h.busy()).toBe(true);
      await vi.advanceTimersByTimeAsync(500);
      expect(h.busy()).toBe(false);
      expect(h.problem()).toMatch(/重试/);
      await h.refresh();
      complete([]);
      await slow;
      expect(h.jobs()).toEqual([job]);
      expect(h.problem()).toBe('');
      h.close();
      await h.refresh();
      expect(read).toHaveBeenCalledTimes(2);
      dispose();
      expect(vi.getTimerCount()).toBe(0);
    });
  });

  it('never displays errors from a previously closed drawer', async () => {
    await createRoot(async (dispose) => {
      let fail!: (e: Error) => void;
      const pending = new Promise<ImportResult[]>((_, reject) => {
        fail = reject;
      });
      const h = createImportHistory(vi.fn().mockReturnValueOnce(pending).mockResolvedValue([job]));
      h.show();
      h.close();
      h.show();
      fail(new Error('obsolete'));
      await Promise.resolve();
      expect(h.jobs()).toEqual([job]);
      expect(h.problem()).toBe('');
      expect(h.busy()).toBe(false);
      dispose();
    });
  });

  it('does not infer missing receipts from intentionally omitted success details', () => {
    expect(importOutcome(job)).toMatchObject({ warning: false, skipped: '重复跳过 1 项' });
    const counts = job.receipt_counts!;
    expect(
      importOutcome({ ...job, receipt_counts: { ...counts, duplicate: 0, likely_duplicate: 1 } }),
    ).toMatchObject({ warning: true, skipped: '疑似重复 1 项' });
    expect(importOutcome({ ...job, receipt_counts: { ...counts, total: 1 } }).note).toMatch(
      /不完整/,
    );
    expect(importOutcome({ ...job, receipt_counts: undefined }).warning).toBe(true);
  });

  it('uses the source denominator even when multiple catalog matches are possible', () => {
    expect(
      describeScan({
        stage: 'verify',
        source_files: 166,
        source_bytes: 30,
        done: 83,
        total: 166,
        targets_done: 99,
        targets_total: 211,
        current_file: null,
        sample_files: [],
      }),
    ).toMatchObject({
      label: '来源文件 83 / 166',
      fraction: 0.5,
      catalog: '已核对图库候选 99 / 211',
    });
    expect(describeScan().fraction).toBeUndefined();
  });
});
