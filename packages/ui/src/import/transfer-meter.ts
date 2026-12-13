import type { ImportProgress } from '../model';

export function handledBytes(p: ImportProgress) {
  return Math.min(
    p.total_bytes,
    (p.processed_bytes ?? p.copied_bytes) + (p.staged?.written_bytes ?? 0),
  );
}

export function transferFraction(p?: ImportProgress): number | undefined {
  if (!p || p.status !== 'running') return;
  if (p.total_bytes > 0) return handledBytes(p) / p.total_bytes;
  if (p.total_items > 0) return Math.min(1, p.done_items / p.total_items);
}

/** Written bytes drive the throughput estimate. Duplicates and failed receipts
 * advance the workload counter but must never inflate the measured transfer rate. */
export function transferMeter(start: number) {
  let previousAt = start;
  let previousBytes = 0;
  let rate = 0;
  return (p: ImportProgress, now: number): number => {
    const bytes = p.copied_bytes + (p.staged?.written_bytes ?? 0);
    const elapsed = (now - previousAt) / 1000;
    if (p.status !== 'running' || bytes < previousBytes) {
      // A failed publish can discard the staged bytes of a large file.
      previousBytes = bytes;
      previousAt = now;
      rate = 0;
    } else if (elapsed >= 0.35 && bytes > previousBytes) {
      const instant = (bytes - previousBytes) / elapsed;
      rate = rate ? rate * 0.65 + instant * 0.35 : instant;
      previousBytes = bytes;
      previousAt = now;
    } else if (elapsed > 3) {
      rate = 0;
    }
    return rate;
  };
}
