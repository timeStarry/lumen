import { describe, expect, it } from 'vitest';
import {
  buildPrefetchOrder,
  prefetchPlanFor,
  readViewerPrefetchMode,
  writeViewerPrefetchMode,
} from '../src/prefetch-preferences';
import {
  clearLibraryViewPref,
  readGridInfoOpen,
  readImportPreferences,
  readLastCollectionId,
  readLastOriginalExportDir,
  readLastPairRawJpeg,
  readLibrarySyncPolicy,
  readLibraryViewPref,
  writeGridInfoOpen,
  writeImportPreferences,
  writeLastCollectionId,
  writeLastOriginalExportDir,
  writeLastPairRawJpeg,
  writeLibrarySyncPolicy,
  writeLibraryViewPref,
} from '../src/preferences';
import { estimateTaskEta, formatEtaSeconds } from '../src/tasks';
import {
  classifyImportItemKind,
  computeImportPlanStats,
  extractImportItemDay,
} from '../src/import/import-plan-stats';
import type { ImportItem } from '../src/model';

function createMemoryStorage(): Storage {
  const map = new Map<string, string>();
  return {
    get length() {
      return map.size;
    },
    clear: () => map.clear(),
    getItem: (key: string) => (map.has(key) ? map.get(key)! : null),
    key: (index: number) => [...map.keys()][index] ?? null,
    removeItem: (key: string) => {
      map.delete(key);
    },
    setItem: (key: string, value: string) => {
      map.set(key, String(value));
    },
  };
}

describe('viewer prefetch preferences and ordering', () => {
  it('defaults to standard (3 ahead, 1 behind) and persists valid changes', () => {
    const storage = createMemoryStorage();
    expect(readViewerPrefetchMode(storage)).toBe('standard');
    expect(prefetchPlanFor('standard')).toMatchObject({ ahead: 3, behind: 1 });
    expect(prefetchPlanFor('fast')).toMatchObject({ ahead: 6, behind: 2 });
    expect(prefetchPlanFor('off')).toMatchObject({ ahead: 0, behind: 0 });

    expect(writeViewerPrefetchMode('fast', storage)).toBe('fast');
    expect(readViewerPrefetchMode(storage)).toBe('fast');
  });

  it('orders prefetch targets along the travel direction first, then opposite side', () => {
    const ids = ['a0', 'a1', 'a2', 'a3', 'a4', 'a5', 'a6'];
    const std = prefetchPlanFor('standard');
    const off = prefetchPlanFor('off');
    expect(buildPrefetchOrder(ids, 2, 1, std.ahead, std.behind)).toEqual(['a3', 'a4', 'a5', 'a1']);
    expect(buildPrefetchOrder(ids, 4, -1, std.ahead, std.behind)).toEqual(['a3', 'a2', 'a1', 'a5']);
    expect(buildPrefetchOrder(ids, 2, 1, off.ahead, off.behind)).toEqual([]);
  });
});

describe('background task ETA formatting', () => {
  it('formats short and long durations cleanly', () => {
    expect(formatEtaSeconds(12)).toBe('约 12 秒');
    expect(formatEtaSeconds(95)).toBe('约 1 分 35 秒');
    expect(formatEtaSeconds(124)).toBe('约 2 分钟');
    expect(formatEtaSeconds(3720)).toBe('约 1 小时 2 分');
  });

  it('estimates remaining time only after 2 seconds with active progress', () => {
    const base = 1_000_000;
    expect(
      estimateTaskEta(
        { status: 'running', startedAt: base, processed: 10, total: 100 },
        base + 1500,
      ),
    ).toBeUndefined();
    expect(
      estimateTaskEta(
        { status: 'running', startedAt: base, processed: 20, total: 100 },
        base + 4000,
      ),
    ).toBe('约 16 秒');
    expect(
      estimateTaskEta(
        { status: 'completed', startedAt: base, processed: 100, total: 100 },
        base + 4000,
      ),
    ).toBeUndefined();
  });
});

describe('four-tier state memory preferences', () => {
  it('persists import settings including locked default preset mode', () => {
    const storage = createMemoryStorage();
    const initial = readImportPreferences(storage);
    expect(initial.defaultPresetMode).toBe('last');
    expect(initial.deduplicate).toBe(true);

    writeImportPreferences(
      {
        targetId: 'lib-nas',
        presetId: 'preset-z30',
        defaultPresetMode: 'preset-z30',
        deduplicate: false,
        backupEnabled: true,
        backupPath: 'D:\\Backup',
      },
      storage,
    );
    const reloaded = readImportPreferences(storage);
    expect(reloaded.targetId).toBe('lib-nas');
    expect(reloaded.presetId).toBe('preset-z30');
    expect(reloaded.defaultPresetMode).toBe('preset-z30');
    expect(reloaded.deduplicate).toBe(false);
    expect(reloaded.backupEnabled).toBe(true);
    expect(reloaded.backupPath).toBe('D:\\Backup');
  });

  it('persists per-library view preferences, sync policies, export dir, and recent collection', () => {
    const storage = createMemoryStorage();
    writeLibraryViewPref('lib-a', { sortBy: 'filename', direction: 'asc', hideRejected: true }, storage);
    writeLibraryViewPref('lib-b', { burstStacks: true }, storage);

    expect(readLibraryViewPref('lib-a', storage)).toEqual({
      sortBy: 'filename',
      direction: 'asc',
      hideRejected: true,
    });
    expect(readLibraryViewPref('lib-b', storage)).toEqual({ burstStacks: true });
    clearLibraryViewPref('lib-a', storage);
    expect(readLibraryViewPref('lib-a', storage)).toEqual({});

    writeLastOriginalExportDir('E:\\Exports', storage);
    expect(readLastOriginalExportDir(storage)).toBe('E:\\Exports');

    writeGridInfoOpen(true, storage);
    expect(readGridInfoOpen(storage)).toBe(true);

    writeLastCollectionId('lib-a', 'col-best', storage);
    expect(readLastCollectionId('lib-a', storage)).toBe('col-best');

    writeLastPairRawJpeg(true, storage);
    expect(readLastPairRawJpeg(storage)).toBe(true);

    expect(readLibrarySyncPolicy('lib-a', storage)).toBe('auto');
    expect(readLibrarySyncPolicy('lib-a', storage, true)).toBe('manual');
    writeLibrarySyncPolicy('lib-a', 'on_open', storage);
    expect(readLibrarySyncPolicy('lib-a', storage)).toBe('on_open');
    expect(readLibrarySyncPolicy('lib-a', storage, true)).toBe('on_open');
  });
});

describe('import plan statistics and day grouping', () => {
  it('computes media kind breakdown, date span, and selected totals accurately', () => {
    const items: ImportItem[] = [
      { source: 'E:\\a.NEF', relative_path: '2026/10/2026-10-20/a.NEF', size: 25_000_000, status: 'pending' },
      { source: 'E:\\a.JPG', relative_path: '2026/10/2026-10-20/a.JPG', size: 5_000_000, status: 'pending' },
      { source: 'E:\\clip.MP4', relative_path: '2026/10/2026-10-22/clip.MP4', size: 80_000_000, status: 'pending' },
      { source: 'E:\\dup.JPG', relative_path: '2026/10/2026-10-22/dup.JPG', size: 4_000_000, status: 'duplicate' },
    ];
    expect(classifyImportItemKind(items[0])).toBe('raw');
    expect(classifyImportItemKind(items[1])).toBe('jpeg');
    expect(classifyImportItemKind(items[2])).toBe('video');
    expect(extractImportItemDay(items[0])).toBe('2026-10-20');

    const stats = computeImportPlanStats(items, new Set(['E:\\a.NEF', 'E:\\clip.MP4']), false);
    expect(stats.totalCount).toBe(4);
    expect(stats.pendingCount).toBe(3);
    expect(stats.existingCount).toBe(1);
    expect(stats.selectedCount).toBe(2);
    expect(stats.selectedBytes).toBe(105_000_000);
    expect(stats.byKind.raw.count).toBe(1);
    expect(stats.byKind.jpeg.count).toBe(1);
    expect(stats.byKind.video.count).toBe(1);
    expect(stats.dateRange).toBe('2026-10-20 ~ 2026-10-22');
  });
});
