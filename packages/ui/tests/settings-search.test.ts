import { describe, expect, it } from 'vitest';
import {
  SETTINGS_NAV_GROUPS,
  SETTINGS_SECTIONS,
  resolveSettingsHash,
  searchSettings,
} from '../src/settings/settings-search';

describe('settings-search', () => {
  it('organizes 7 sections across 3 groups and resolves legacy hash aliases', () => {
    expect(SETTINGS_NAV_GROUPS).toHaveLength(3);
    expect(SETTINGS_SECTIONS).toHaveLength(7);
    expect(resolveSettingsHash('#settings-general')).toBe('settings-appearance');
    expect(resolveSettingsHash('#settings-export')).toBe('settings-edit');
    expect(resolveSettingsHash('#settings-browsing')).toBe('settings-browsing');
    expect(resolveSettingsHash('#settings-unknown')).toBe('settings-appearance');
    expect(resolveSettingsHash('')).toBe('settings-appearance');
  });

  it('finds cross-section settings by Chinese and English aliases', () => {
    const xmp = searchSettings('xmp', { desktop: true });
    expect(xmp.totalMatches).toBeGreaterThanOrEqual(1);
    expect(xmp.groups[0]?.sectionId).toBe('settings-edit');
    expect(xmp.groups[0]?.items[0]?.settingId).toBe('edit-xmp-sync');

    const onnx = searchSettings('onnx', { desktop: true });
    expect(onnx.sectionCounts['settings-ai']).toBeGreaterThanOrEqual(2);

    const sort = searchSettings('排序', { desktop: true });
    expect(sort.groups.some((g) => g.sectionId === 'settings-browsing')).toBe(true);
    expect(
      sort.groups
        .find((g) => g.sectionId === 'settings-browsing')
        ?.items.some((i) => i.settingId === 'browsing-default-sort'),
    ).toBe(true);

    const raw = searchSettings('raw', { desktop: true });
    expect(raw.groups.some((g) => g.sectionId === 'settings-edit')).toBe(true);
  });

  it('requires all space-separated tokens to match simultaneously', () => {
    const hits = searchSettings('cache 配额', { desktop: true });
    expect(hits.totalMatches).toBe(1);
    expect(hits.groups[0]?.items[0]?.settingId).toBe('cache-budget');
  });

  it('respects desktopOnly entries and caps broad shortcut matches', () => {
    const desktopWatch = searchSettings('缩略图', { desktop: true });
    const webWatch = searchSettings('缩略图', { desktop: false });
    expect(desktopWatch.totalMatches).toBeGreaterThan(webWatch.totalMatches);

    const shortcuts = searchSettings('快捷键', { desktop: true, maxShortcuts: 6 });
    const shortcutGroup = shortcuts.groups.find((g) => g.sectionId === 'settings-shortcuts');
    expect(shortcutGroup).toBeDefined();
    expect(shortcutGroup!.items.length).toBeLessThanOrEqual(6);
    expect(shortcutGroup!.overflowCount).toBeGreaterThan(0);
    expect(shortcutGroup!.totalInSection).toBe(
      shortcutGroup!.items.length + shortcutGroup!.overflowCount,
    );
  });

  it('returns empty results for blank or unmatched queries', () => {
    expect(searchSettings('   ', { desktop: true }).totalMatches).toBe(0);
    expect(searchSettings('不存在的设置项xyz', { desktop: true }).totalMatches).toBe(0);
  });
});
