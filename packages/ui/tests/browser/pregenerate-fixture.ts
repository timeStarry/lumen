import type { PregenerateProgress } from '../../src/api';

export function pregenerateResult(
  params: Record<string, unknown>,
  overrides: Partial<PregenerateProgress> = {},
): PregenerateProgress {
  return {
    job_id: String(params.jobId),
    library_id: String(params.libraryId),
    status: 'completed',
    processed: 1,
    total: 1,
    rendered: 1,
    cached: 0,
    failed: 0,
    skipped: 0,
    cancelled: false,
    skip_reason: null,
    error: null,
    ...overrides,
  };
}
