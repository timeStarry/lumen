import { isVideoExtension, type ImportItem } from '../model';

const RAW_EXTENSIONS = new Set([
  'nef',
  'nrw',
  'cr2',
  'cr3',
  'arw',
  'srf',
  'sr2',
  'raf',
  'orf',
  'rw2',
  'pef',
  'srw',
  'dng',
  'iiq',
  '3fr',
  'rwl',
]);
const JPEG_EXTENSIONS = new Set([
  'jpg',
  'jpeg',
  'jpe',
  'heic',
  'heif',
  'png',
  'webp',
  'tif',
  'tiff',
]);

export type ImportMediaKind = 'raw' | 'jpeg' | 'video' | 'other';
export type ReviewFilter = 'all' | 'pending' | 'existing' | 'likely';

export function isSelectableImportStatus(item: Pick<ImportItem, 'status'>, includeLikely: boolean): boolean {
  return item.status === 'pending' || (includeLikely && item.status === 'likely_duplicate');
}

export function classifyImportItemKind(
  item: Pick<ImportItem, 'source' | 'relative_path'>,
): ImportMediaKind {
  const path = item.relative_path || item.source;
  const dot = path.lastIndexOf('.');
  const ext = dot >= 0 ? path.slice(dot + 1).toLowerCase() : '';
  if (RAW_EXTENSIONS.has(ext)) return 'raw';
  if (JPEG_EXTENSIONS.has(ext)) return 'jpeg';
  if (isVideoExtension(ext)) return 'video';
  return 'other';
}

export function extractImportItemDay(item: Pick<ImportItem, 'relative_path'>): string {
  const iso = item.relative_path.match(/\b(\d{4}-\d{2}-\d{2})\b/);
  if (iso) return iso[1];
  const slash = item.relative_path.match(/\b(\d{4})\/(\d{2})\/(\d{2})\b/);
  if (slash) return `${slash[1]}-${slash[2]}-${slash[3]}`;
  if (item.relative_path.includes('unknown-date')) return '未知日期';
  const dir = item.relative_path.indexOf('/');
  return dir > 0 ? item.relative_path.slice(0, dir) : '全部文件';
}

export interface ImportPlanStats {
  totalCount: number;
  pendingCount: number;
  pendingBytes: number;
  existingCount: number;
  likelyCount: number;
  selectedCount: number;
  selectedBytes: number;
  byKind: Record<ImportMediaKind, { count: number; bytes: number }>;
  dateRange: string;
}

export function computeImportPlanStats(
  items: readonly ImportItem[],
  selectedSources: ReadonlySet<string>,
  includeLikely: boolean,
): ImportPlanStats {
  const byKind: Record<ImportMediaKind, { count: number; bytes: number }> = {
    raw: { count: 0, bytes: 0 },
    jpeg: { count: 0, bytes: 0 },
    video: { count: 0, bytes: 0 },
    other: { count: 0, bytes: 0 },
  };
  let pendingCount = 0;
  let pendingBytes = 0;
  let existingCount = 0;
  let likelyCount = 0;
  let selectedCount = 0;
  let selectedBytes = 0;
  const isoDates: string[] = [];

  for (const item of items) {
    const kind = classifyImportItemKind(item);
    if (item.status === 'pending') {
      pendingCount += 1;
      pendingBytes += item.size;
      byKind[kind].count += 1;
      byKind[kind].bytes += item.size;
    } else if (item.status === 'duplicate') {
      existingCount += 1;
    } else if (item.status === 'likely_duplicate') {
      likelyCount += 1;
      if (includeLikely) {
        byKind[kind].count += 1;
        byKind[kind].bytes += item.size;
      }
    }
    if (isSelectableImportStatus(item, includeLikely) && selectedSources.has(item.source)) {
      selectedCount += 1;
      selectedBytes += item.size;
    }
    const day = extractImportItemDay(item);
    if (/^\d{4}-\d{2}-\d{2}$/.test(day)) isoDates.push(day);
  }
  isoDates.sort();
  const dateRange =
    isoDates.length === 0
      ? '—'
      : isoDates[0] === isoDates[isoDates.length - 1]
        ? isoDates[0]
        : `${isoDates[0]} ~ ${isoDates[isoDates.length - 1]}`;

  return {
    totalCount: items.length,
    pendingCount,
    pendingBytes,
    existingCount,
    likelyCount,
    selectedCount,
    selectedBytes,
    byKind,
    dateRange,
  };
}
