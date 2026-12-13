import { describe, expect, it, vi } from 'vitest';
import type { ImportPlan, ImportProgress, Library } from '../src/model';
import type { ImportDraft } from '../src/import/review-state';
import {
  canQueueNewFiles,
  isSharePath,
  needsNetworkApproval,
  networkPath,
  observeScan,
  readyForNewFiles,
  type ScanStatus,
} from '../src/import/scan-session';
import { defaultOrganizeRules } from '../src/workspace';
import { transferFraction, transferMeter } from '../src/import/transfer-meter';

const target: Library = {
  id: 'local',
  root: 'D:\\Photos',
  name: '摄影',
  created_at: '2026-02-03',
  source_kind: 'local',
};
const draft: ImportDraft = {
  source: 'e:\\',
  target,
  deduplicate: true,
  rules: defaultOrganizeRules(),
};
const plan: ImportPlan = {
  id: 'one',
  source: '\\\\?\\E:\\',
  destination: '\\\\?\\D:\\Photos',
  items: [
    { source: 'a.NEF', relative_path: 'a.NEF', status: 'pending', size: 2000 },
    { source: 'a.JPG', relative_path: 'a.JPG', status: 'duplicate', size: 1000 },
  ],
  duplicate_count: 1,
  deduplicate: true,
  total_bytes: 2000,
  warnings: [],
};
const selected = new Set(['a.NEF']);

describe('one-time shortcut for new files', () => {
  it('allows a clean local plan with an extended canonical path and confirmed duplicates', () => {
    expect(readyForNewFiles(draft, plan, selected)).toBe(true);
    expect(
      readyForNewFiles(
        { ...draft, target: { ...target, root: '/photos' } },
        { ...plan, destination: '/Photos' },
        selected,
      ),
    ).toBe(false);
  });

  it('requires intent for UNC shares even in a local-kind library or backup preset', () => {
    for (const root of ['\\\\nas\\photos', '//nas/photos', '\\\\?\\UNC\\NAS\\photos']) {
      const shared = { ...target, root };
      expect(isSharePath(root)).toBe(true);
      expect(needsNetworkApproval(shared)).toBe(true);
      expect(canQueueNewFiles({ ...draft, target: shared })).toBe(false);
      expect(canQueueNewFiles({ ...draft, source: root })).toBe(false);
    }
    expect(isSharePath('\\\\?\\D:\\photos')).toBe(false);
    expect(isSharePath('G:\\DCIM')).toBe(false);
    expect(isSharePath('/media/card')).toBe(false);
  });

  it('resolves mapped drives and nested mounts before offering automatic import', () => {
    const network = { id: 'nas', name: '', removable: false, kind: 'network', path: 'Z:\\' };
    const volumes = [
      network,
      { ...network, path: '/mnt/nas' },
      { ...network, path: '/mnt/nas/card', kind: 'removable', removable: true },
    ];
    for (const path of [
      'z:\\Trip',
      'Z:/Trip',
      '\\\\?\\Z:\\Trip',
      '//?/Z:/Trip',
      '/mnt/nas/Trip',
      '/mnt/nas/card/../Trip',
    ]) {
      expect(networkPath(path, volumes)).toBe(true);
    }
    expect(networkPath('/mnt/nas/card/DCIM', volumes)).toBe(false);
    expect(networkPath('/mnt/nas-copy', volumes)).toBe(false);
    expect(readyForNewFiles({ ...draft, networkVolume: true }, plan, selected)).toBe(false);
  });

  it('never bypasses a changed target, skipped member, warning, backup or uncertain duplicate', () => {
    for (const change of [
      { source: 'F:\\' },
      { destination: 'D:\\Other' },
      { library_id: 'other' },
      { warnings: ['unreadable'] },
      { deduplicate: false },
      { deduplicate: undefined },
      { backup_destination: 'T:\\' },
      { likely_duplicate_count: 1 },
      { destination_location: 'webdav' },
      { items: [plan.items[0], { ...plan.items[1], status: 'likely_duplicate' }] },
      { items: [plan.items[0], { ...plan.items[1], status: 'pending' }] },
    ])
      expect(readyForNewFiles(draft, { ...plan, ...change }, selected)).toBe(false);
    expect(readyForNewFiles(draft, plan, new Set())).toBe(false);
    expect(canQueueNewFiles({ ...draft, deduplicate: false })).toBe(false);
    expect(canQueueNewFiles({ ...draft, backup: 'B:\\' })).toBe(false);
    expect(canQueueNewFiles({ ...draft, target: { ...target, source_kind: 'webdav' } })).toBe(
      false,
    );
    expect(canQueueNewFiles({ ...draft, target: { ...target, availability: 'offline' } })).toBe(
      false,
    );
  });

  it('does not overlap polls, publish late status or repeatedly cancel a stopped scan', async () => {
    vi.useFakeTimers();
    try {
      let release!: (s: ScanStatus) => void;
      const status = vi.fn(
        () =>
          new Promise<ScanStatus>((resolve) => {
            release = resolve;
          }),
      );
      const cancel = vi.fn(async () => {});
      const update = vi.fn();
      const stop = observeScan('a', { status, cancel }, update);
      await vi.advanceTimersByTimeAsync(2000);
      expect(status).toHaveBeenCalledTimes(1);
      stop(true);
      stop(true);
      release({ status: 'running', scan_id: 'a', progress: null });
      await vi.advanceTimersByTimeAsync(2000);
      expect(cancel).toHaveBeenCalledWith('a');
      expect(cancel).toHaveBeenCalledTimes(1);
      expect(update).not.toHaveBeenCalled();
      expect(status).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('fast plans finish without issuing a progress request', async () => {
    vi.useFakeTimers();
    try {
      const commands = { status: vi.fn(), cancel: vi.fn() };
      observeScan('fast', commands, vi.fn())();
      await vi.advanceTimersByTimeAsync(500);
      expect(commands.status).not.toHaveBeenCalled();
      expect(commands.cancel).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('staged copy and completed receipts', () => {
  const step: ImportProgress = {
    plan_id: 'p',
    done_items: 0,
    total_items: 3,
    status: 'running',
    processed_bytes: 0,
    copied_bytes: 0,
    total_bytes: 2000,
    backup_copied: 0,
    cancelling: false,
  };
  const half = { ...step, staged: { written_bytes: 500, total_bytes: 1000 } };
  it('animates a single large transfer without claiming a receipt or persisting a failed rate', () => {
    const sample = transferMeter(0);
    expect(transferFraction(half)).toBe(0.25);
    expect(sample(half, 500)).toBe(1000);
    const failed = { ...step, processed_bytes: 1000, done_items: 1 };
    expect(transferFraction(failed)).toBe(0.5);
    expect(sample(failed, 1000)).toBe(0);
    expect(sample({ ...failed, processed_bytes: 2000 }, 1500)).toBe(0);
    expect(transferFraction({ ...failed, status: 'completed' })).toBeUndefined();
  });
  it('drops stale speed while the drive is blocked and never divides by zero', () => {
    const sample = transferMeter(0);
    expect(sample(half, 500)).toBe(1000);
    expect(sample(half, 4000)).toBe(0);
    expect(transferFraction({ ...step, total_bytes: 0, total_items: 0 })).toBeUndefined();
  });
});
