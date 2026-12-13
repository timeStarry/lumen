import type { Page } from '@playwright/test';
import type { Workflow } from '../../src/workflow/types';
import { fixture, local, photo, remote, type Call } from './manager-fixture';

export const mountain: Workflow = {
  id: 'session-1',
  name: '山麓小径 · 客户交付',
  library_id: local.id,
  library_name: local.name,
  folder: '秋日/山麓',
  source_unavailable: false,
  stages: ['选片', '精修', '交付'],
  completed: 1,
  archived: false,
  revision: 1,
  created_at: '2026-11-27T09:00:00Z',
  updated_at: '2026-12-01T03:00:00Z',
};
export const portfolio = { ...mountain, id: 'session-2', name: '个人作品集', completed: 0 };
export const receipt = {
  id: 'import-202611',
  library_id: local.id,
  status: 'completed',
  asset_count: 32,
  started_at: '2026-11-27T09:00:00Z',
  source: 'E:/Photos',
  copied: 32,
  duplicates: 4,
  failed: 0,
};
export const receiptWork = {
  ...mountain,
  id: 'session-3',
  folder: undefined,
  name: '相册 · 雪后',
  batch: receipt,
  import_batch_id: receipt.id,
  completed: 2,
};
export const photoStats = {
  photos: 16,
  files: 32,
  bytes: 382300000,
  unprocessed: 9,
  rated: 2,
  picks: 3,
  rejects: 2,
  days: [],
  undated: 16,
  cameras: [],
  lenses: [],
  focal: [],
  iso: [],
};

export async function workFixture(
  page: Page,
  source: Workflow[] = [mountain, portfolio, receiptWork],
  override?: (call: Call) => unknown | Promise<unknown>,
) {
  const jobs = new Map(source.map((job) => [job.id, job]));
  const calls = await fixture(page, async (call) => {
    const handled = await override?.(call);
    if (handled !== undefined) return handled;
    const { command, params: p } = call;
    if (command === 'library.folders')
      return {
        library_id: p.library_id,
        total: 32,
        folders: [
          {
            path: '秋日',
            name: '秋日',
            count: 32,
            children: [{ path: '秋日/山麓', name: '山麓', count: 32, children: [] }],
          },
        ],
      };
    if (command === 'workflow.list') return { items: [...jobs.values()] };
    if (command === 'workflow.get') return jobs.get(String(p.id));
    if (command === 'workflow.create') {
      const job = {
        ...mountain,
        folder: undefined,
        completed: 0,
        id: 'work-' + jobs.size,
        ...p,
        batch: p.import_batch_id ? receipt : undefined,
      };
      jobs.set(job.id, job);
      return job;
    }
    if (command === 'workflow.update') {
      const old = jobs.get(String(p.id));
      if (!old || old.revision !== p.expected_revision) throw Error('版本冲突');
      const job = { ...old, ...p, revision: old.revision + 1 };
      jobs.set(job.id, job);
      return job;
    }
    if (command === 'import.history')
      return [
        {
          ...receipt,
          plan_id: 'plan',
          total: 36,
          originals_retained: true,
          destination: local.root,
          items: [],
          batch: receipt,
          receipt_counts: { total: 36, copied: 32, failed: 0, duplicate: 4, likely_duplicate: 0 },
        },
      ];
    if (command === 'asset.stats') return photoStats;
    if (command === 'asset.list') {
      const total = p.review_state === 'unmarked' ? 9 : p.review_state === 'pick' ? 3 : 16;
      return {
        total,
        file_total: total * 2,
        items: Array.from({ length: Math.min(Number(p.limit) || total, total) }, (_, n) => ({
          ...photo,
          id: (p.library_id === remote.id ? 'remote-frame-' : 'frame-') + n,
          library_id: p.library_id,
          filename: 'Frame-' + n + '.JPG',
          rating: 0,
          flag: 'none',
        })),
      };
    }
  });
  return { jobs, calls };
}
