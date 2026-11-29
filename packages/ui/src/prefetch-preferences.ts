export type ViewerPrefetchMode = 'off' | 'standard' | 'fast';

export interface ViewerPrefetchPlan {
  mode: ViewerPrefetchMode;
  ahead: number;
  behind: number;
  poolLimit: number;
  remoteTier: 't1024' | 'p2560';
  localTier: 'p2560';
}

export const VIEWER_PREFETCH_KEY = 'nebulume.viewer.prefetch';
export const VIEWER_PREFETCH_CHANGED_EVENT = 'nebulume:viewer-prefetch-changed';

export const VIEWER_PREFETCH_OPTIONS: { value: ViewerPrefetchMode; label: string }[] = [
  { value: 'off', label: '关闭预加载' },
  { value: 'standard', label: '标准（推荐 · 预加载后 3 张）' },
  { value: 'fast', label: '极速选片（预加载后 6 张）' },
];

export function prefetchPlanFor(mode: ViewerPrefetchMode): ViewerPrefetchPlan {
  switch (mode) {
    case 'off':
      return {
        mode,
        ahead: 0,
        behind: 0,
        poolLimit: 8,
        remoteTier: 't1024',
        localTier: 'p2560',
      };
    case 'fast':
      return {
        mode,
        ahead: 6,
        behind: 2,
        poolLimit: 24,
        remoteTier: 't1024',
        localTier: 'p2560',
      };
    default:
      return {
        mode: 'standard',
        ahead: 3,
        behind: 1,
        poolLimit: 16,
        remoteTier: 't1024',
        localTier: 'p2560',
      };
  }
}

export function readViewerPrefetchMode(storage?: Pick<Storage, 'getItem'>): ViewerPrefetchMode {
  try {
    const store = storage ?? (typeof localStorage !== 'undefined' ? localStorage : undefined);
    const raw = store?.getItem(VIEWER_PREFETCH_KEY);
    if (raw === 'off' || raw === 'standard' || raw === 'fast') return raw;
  } catch {
    /* Session fallback. */
  }
  return 'standard';
}

export function writeViewerPrefetchMode(
  mode: ViewerPrefetchMode,
  storage?: Pick<Storage, 'setItem'>,
): ViewerPrefetchMode {
  try {
    const store = storage ?? (typeof localStorage !== 'undefined' ? localStorage : undefined);
    store?.setItem(VIEWER_PREFETCH_KEY, mode);
  } catch {
    /* Session fallback. */
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(VIEWER_PREFETCH_CHANGED_EVENT, { detail: mode }));
  }
  return mode;
}

/**
 * Builds a travel-direction priority list: `+1, +2, ..., +ahead`, then `-1, ..., -behind`.
 * Guarantees the immediate next photo never competes with behind or far-ahead items.
 */
export function buildPrefetchOrder(
  ids: readonly string[],
  position: number,
  direction: 1 | -1,
  ahead: number,
  behind: number,
): string[] {
  if (position < 0 || position >= ids.length) return [];
  const current = ids[position];
  const seen = new Set<string>([current]);
  const order: string[] = [];
  for (let step = 1; step <= ahead; step++) {
    const id = ids[position + direction * step];
    if (id && !seen.has(id)) {
      seen.add(id);
      order.push(id);
    }
  }
  for (let step = 1; step <= behind; step++) {
    const id = ids[position - direction * step];
    if (id && !seen.has(id)) {
      seen.add(id);
      order.push(id);
    }
  }
  return order;
}
