import { describe, expect, it } from 'vitest';
import type { ImportItem, ImportPlan } from '../src/model';
import {
  backupReview,
  executionSubset,
  rememberSelection,
  selectionForPlan,
} from '../src/import/review-state';

const A = '/card/A.jpg';
const B = '/card/B.mov';
const C = '/card/C.NEF';
const item = (source: string, status = 'pending'): ImportItem => ({
  source, relative_path: source.slice(6), size: 1, status,
});
const plan = (...items: ImportItem[]): ImportPlan => ({
  id: 'plan', source: '/card', destination: '/photos', backup_destination: '/backup',
  items, total_bytes: items.length, duplicate_count: items.filter((i) => i.status === 'duplicate').length,
  warnings: [],
});

describe('manual import limits', () => {
  const original = plan(item(A), item(B));
  const narrow = rememberSelection(original.items, '/card', new Set([A]), false);
  const scope = narrow?.selected;

  it('preserves exclusions across hidden videos, new files and repeated scans', () => {
    const imageOnly = plan(item(A));
    const selected = selectionForPlan(imageOnly, '/card', narrow);
    expect(executionSubset(imageOnly.items, selected, false, scope, true)).toEqual([A]);
    const after = rememberSelection(imageOnly.items, '/card', selected, false, narrow);
    const expanded = plan(item(A), item(B), item(C));
    expect(selectionForPlan(expanded, '/card', after)).toEqual(new Set([A]));
    expect(selectionForPlan(expanded, '/other', after)).toEqual(new Set([A, B, C]));
  });

  it('never drops selected_sources when an unchecked file becomes an exact or likely match', () => {
    for (const status of ['duplicate', 'likely_duplicate']) {
      const mixed = plan(item(A), item(B, status));
      const selected = selectionForPlan(mixed, '/card', narrow);
      expect(backupReview(mixed, false, scope)).toEqual({ count: 0, repairOnly: false });
      expect(executionSubset(mixed.items, selected, false, scope, true)).toEqual([A]);
      expect(executionSubset(mixed.items, selected, true, scope, false)).toEqual([A]);
    }
  });

  it('only repairs previously approved duplicates and keeps the untouched full-plan default', () => {
    const existing = plan(item(A, 'duplicate'), item(B, 'duplicate'));
    expect(backupReview(existing, false, scope)).toEqual({ count: 1, repairOnly: true });
    expect(executionSubset(existing.items, new Set(), false, scope, true)).toEqual([A]);
    expect(backupReview(existing, false)).toEqual({ count: 2, repairOnly: true });
    expect(executionSubset(existing.items, new Set(), false, undefined, true)).toBeUndefined();
    expect(() => executionSubset(existing.items, new Set(), false, scope, false)).toThrow('勾选');
    const none = rememberSelection(original.items, '/card', new Set(), false)?.selected;
    expect(backupReview(existing, false, none)).toEqual({ count: 0, repairOnly: false });
    expect(() => executionSubset(existing.items, new Set(), false, none, true)).toThrow('勾选');
  });

  it('allows explicit additions and mixed retries without processing unchecked siblings', () => {
    const mixed = plan(item(A, 'duplicate'), item(B, 'duplicate'), item(C));
    const choice = rememberSelection(mixed.items, '/card', new Set([C]), false, narrow);
    expect(backupReview(mixed, false, choice?.selected)).toEqual({ count: 1, repairOnly: false });
    expect(executionSubset(mixed.items, new Set([C]), false, choice?.selected, true)).toEqual([A, C]);
    expect(executionSubset(mixed.items, new Set([C]), false, choice?.selected)).toEqual([C]);
    const cleared = rememberSelection(mixed.items, '/card', new Set(), false, choice);
    expect(backupReview(mixed, false, cleared?.selected).repairOnly).toBe(false);
  });
});
