import { describe, expect, it } from 'vitest';
import type { ImportItem, Library, Volume } from '../src/model';
import { defaultOrganizeRules, removableSourceForPath } from '../src/workspace';
import {
  executionSubset,
  importSelection,
  reviewKey,
  selectionForPlan,
  selectedDestinations,
} from '../src/import/review-state';

const item = (source: string, status = 'pending'): ImportItem => ({
  source,
  status,
  relative_path: source,
  size: 50,
});
const jpeg = 'card/100/IMG.1.jpg';
const raw = 'card/100/IMG.1.NEF';
const xmp = 'card/100/IMG.1.XmP';
const items = [
  item(jpeg),
  item(raw),
  item(xmp),
  item('card/100/img.1.xmp'),
  item('card/101/IMG.1.xmp'),
  item('other.NEF', 'likely_duplicate'),
  item('existing.JPG', 'duplicate'),
];

describe('import selection and replay safety', () => {
  it('uses a selected media path from the plan, including a changed or empty selection', () => {
    const planned = [
      { ...item(xmp), relative_path: 'Sidecars/01.xmp' },
      { ...item(jpeg), relative_path: 'JPEG/01.jpg' },
      { ...item(raw), relative_path: 'RAW/01.NEF' },
    ];
    expect(selectedDestinations(planned, new Set([xmp, raw]))).toEqual({
      example: 'RAW/01.NEF',
      folders: [
        ['Sidecars', 1],
        ['RAW', 1],
      ],
    });
    expect(selectedDestinations(planned, new Set([xmp])).example).toBe('Sidecars/01.xmp');
    expect(selectedDestinations(planned, new Set()).example).toBeUndefined();
  });

  it('couples only the mandatory XMP, respecting directory, case, and multiple dots', () => {
    const { select, required } = importSelection(items, false);
    const jpegOnly = select(new Set(), [jpeg], true);
    expect([...jpegOnly]).toEqual([jpeg, xmp]);
    expect([...required(jpegOnly)]).toEqual([xmp]);
    expect(select(jpegOnly, [xmp], false)).toEqual(jpegOnly);
    const pair = select(jpegOnly, [raw], true);
    expect(select(pair, [jpeg], false)).toEqual(new Set([xmp, raw]));
    expect([...select(pair, [raw, jpeg], false)]).toEqual([]);
    expect([...select(new Set(), [xmp], true)]).toEqual([xmp]);
  });

  it('keeps a narrowed selection across rule changes and excludes newly unavailable paths', () => {
    const previous = { source: 'card', selected: new Set([jpeg, xmp]), narrowed: true };
    expect([...selectionForPlan({ items }, 'card', previous)]).toEqual([jpeg, xmp]);
    expect([...selectionForPlan({ items: [item(raw)] }, 'card', previous)]).toEqual([]);
    expect(selectionForPlan({ items }, 'next', previous).size).toBe(5);
    expect(selectionForPlan({ items }, 'card', { ...previous, narrowed: false }).size).toBe(5);
  });

  it('never treats equal set sizes as evidence all selectable files were chosen', () => {
    const all = selectionForPlan({ items }, 'card');
    expect(executionSubset(items, all, false)).toBeUndefined();
    all.delete(jpeg);
    all.add('stale-name');
    const subset = executionSubset(items, all, false);
    expect(subset).toHaveLength(4);
    expect(subset).not.toContain(jpeg);
    expect(subset).not.toContain('stale-name');
    expect(() => executionSubset(items, new Set(['other.NEF']), false)).toThrow('勾选');
    expect(executionSubset(items, new Set(['other.NEF']), true)).toEqual(['other.NEF']);
  });

  it('distinguishes every binding change from a harmless availability/label refresh', () => {
    const target: Library = {
      id: 'l',
      name: 'current',
      root: '/a',
      created_at: '',
      storage_id: 's',
      source_prefix: 'a',
    };
    const draft = { source: 'sd', target, rules: defaultOrganizeRules(), deduplicate: true };
    const key = reviewKey(draft);
    expect(
      reviewKey({ ...draft, target: { ...target, name: 'renamed', availability: 'online' } }),
    ).toBe(key);
    for (const change of [
      { root: '/b' },
      { id: 'different' },
      { source_prefix: 'b' },
      { storage_id: 'another' },
      { source_endpoint: 'https://example.invalid' },
    ])
      expect(reviewKey({ ...draft, target: { ...target, ...change } })).not.toBe(key);
    for (const change of [
      { backup: '' },
      { backup: 'another' },
      { source: 'card2' },
      { deduplicate: false },
      { rules: { ...draft.rules, subfolder: 'trip' } },
    ])
      expect(reviewKey({ ...draft, ...change })).not.toBe(key);
  });

  it('finds the removable mount for a camera subfolder on Windows and Unix', () => {
    const volumes = [
      { path: 'E:\\', removable: true },
      { path: '/mnt/sd', removable: true },
      { path: '/mnt/sd/nested', removable: false },
    ] as Volume[];
    expect(removableSourceForPath(volumes, 'e:\\DCIM\\100')).toBe('E:\\');
    expect(removableSourceForPath(volumes, '/mnt/sd/DCIM/100')).toBe('/mnt/sd');
    for (const path of ['/mnt/sd-old', '/mnt/sd/../other', '/mnt/sd/nested/images'])
      expect(removableSourceForPath(volumes, path)).toBeUndefined();
  });
});
