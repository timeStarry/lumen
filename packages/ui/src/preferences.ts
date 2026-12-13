import type { OrganizeRules } from './model';
import {
  isLibrarySortDirection,
  isLibrarySortField,
  type LibrarySortDirection,
  type LibrarySortField,
} from './sort-preferences';
import { defaultOrganizeRules } from './workspace';

export type LibrarySyncPolicy = 'auto' | 'on_open' | 'manual';

export interface ImportPreferences {
  targetId: string;
  presetId: string;
  /** `'last'` follows the last-used preset/manual rules; any preset id locks that preset on open. */
  defaultPresetMode: 'last' | string;
  deduplicate: boolean;
  showAll: boolean;
  backupEnabled: boolean;
  backupPath: string;
  rules: OrganizeRules;
}

export interface LibraryViewPref {
  sortBy?: LibrarySortField;
  direction?: LibrarySortDirection;
  hideRejected?: boolean;
  burstStacks?: boolean;
}

export const IMPORT_RULES_KEY = 'nebulume.import.rules';
export const IMPORT_PREFS_KEY = 'nebulume.import.prefs';
export const ORIGINAL_EXPORT_DIR_KEY = 'nebulume.original-export.dir';
export const LIBRARY_VIEW_PREFS_KEY = 'nebulume.library.view-prefs';
export const LIBRARY_SYNC_POLICY_KEY = 'nebulume.library.sync-policy';
export const LIBRARY_LAST_COLLECTION_KEY = 'nebulume.library.last-collection';
export const GRID_INFO_OPEN_KEY = 'nebulume.grid.info-open';
export const DEFAULT_PAIR_RAW_JPEG_KEY = 'nebulume.library.default-pair-raw-jpeg';

const MAX_LIBRARY_ENTRIES = 64;

function resolveStore(
  storage?: Pick<Storage, 'getItem'> | null,
): Pick<Storage, 'getItem'> | null {
  if (storage !== undefined) return storage;
  return typeof localStorage !== 'undefined' ? localStorage : null;
}

function resolveWritableStore(
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): Pick<Storage, 'getItem' | 'setItem'> | null {
  if (storage !== undefined) return storage;
  return typeof localStorage !== 'undefined' ? localStorage : null;
}

function readJsonRecord<T>(
  key: string,
  storage?: Pick<Storage, 'getItem'> | null,
): Record<string, T> {
  try {
    const raw = resolveStore(storage)?.getItem(key);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
      ? (parsed as Record<string, T>)
      : {};
  } catch {
    return {};
  }
}

function writeJsonRecord<T>(
  key: string,
  record: Record<string, T>,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  try {
    const entries = Object.entries(record);
    const trimmed =
      entries.length > MAX_LIBRARY_ENTRIES
        ? Object.fromEntries(entries.slice(-MAX_LIBRARY_ENTRIES))
        : record;
    resolveWritableStore(storage)?.setItem(key, JSON.stringify(trimmed));
  } catch {
    /* Non-fatal when storage is unavailable or full. */
  }
}

export function readImportPreferences(
  storage?: Pick<Storage, 'getItem'> | null,
): ImportPreferences {
  const store = resolveStore(storage);
  let legacyRules: Partial<OrganizeRules> | null = null;
  try {
    legacyRules = JSON.parse(store?.getItem(IMPORT_RULES_KEY) || 'null');
  } catch {
    legacyRules = null;
  }
  let saved: Partial<ImportPreferences> | null = null;
  try {
    saved = JSON.parse(store?.getItem(IMPORT_PREFS_KEY) || 'null');
  } catch {
    saved = null;
  }
  const mergedRules: OrganizeRules = {
    ...defaultOrganizeRules(),
    ...(legacyRules || {}),
    ...(saved?.rules || {}),
  };
  return {
    targetId: typeof saved?.targetId === 'string' ? saved.targetId : '',
    presetId: typeof saved?.presetId === 'string' ? saved.presetId : '',
    defaultPresetMode:
      typeof saved?.defaultPresetMode === 'string' && saved.defaultPresetMode.trim()
        ? saved.defaultPresetMode
        : 'last',
    deduplicate: typeof saved?.deduplicate === 'boolean' ? saved.deduplicate : true,
    showAll: typeof saved?.showAll === 'boolean' ? saved.showAll : false,
    backupEnabled: typeof saved?.backupEnabled === 'boolean' ? saved.backupEnabled : false,
    backupPath: typeof saved?.backupPath === 'string' ? saved.backupPath : '',
    rules: mergedRules,
  };
}

export function writeImportPreferences(
  patch: Partial<ImportPreferences>,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): ImportPreferences {
  const current = readImportPreferences(storage);
  const next: ImportPreferences = {
    ...current,
    ...patch,
    rules: patch.rules ? { ...defaultOrganizeRules(), ...patch.rules } : current.rules,
  };
  try {
    const store = resolveWritableStore(storage);
    store?.setItem(IMPORT_PREFS_KEY, JSON.stringify(next));
    store?.setItem(IMPORT_RULES_KEY, JSON.stringify(next.rules));
  } catch {
    /* Preferences still stay active for this session. */
  }
  return next;
}

export function readLastOriginalExportDir(
  storage?: Pick<Storage, 'getItem'> | null,
): string | undefined {
  try {
    const value = resolveStore(storage)?.getItem(ORIGINAL_EXPORT_DIR_KEY)?.trim();
    return value || undefined;
  } catch {
    return undefined;
  }
}

export function writeLastOriginalExportDir(
  dir: string,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  const clean = dir.trim();
  if (!clean) return;
  try {
    resolveWritableStore(storage)?.setItem(ORIGINAL_EXPORT_DIR_KEY, clean);
  } catch {
    /* Non-fatal. */
  }
}

export function readLibraryViewPref(
  libraryId: string,
  storage?: Pick<Storage, 'getItem'> | null,
): LibraryViewPref {
  if (!libraryId) return {};
  const all = readJsonRecord<LibraryViewPref>(LIBRARY_VIEW_PREFS_KEY, storage);
  const raw = all[libraryId];
  if (!raw || typeof raw !== 'object') return {};
  return {
    ...(isLibrarySortField(raw.sortBy) ? { sortBy: raw.sortBy } : {}),
    ...(isLibrarySortDirection(raw.direction) ? { direction: raw.direction } : {}),
    ...(typeof raw.hideRejected === 'boolean' ? { hideRejected: raw.hideRejected } : {}),
    ...(typeof raw.burstStacks === 'boolean' ? { burstStacks: raw.burstStacks } : {}),
  };
}

export function writeLibraryViewPref(
  libraryId: string,
  patch: LibraryViewPref,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): LibraryViewPref {
  if (!libraryId) return {};
  const all = readJsonRecord<LibraryViewPref>(LIBRARY_VIEW_PREFS_KEY, storage);
  const current = readLibraryViewPref(libraryId, storage);
  const next: LibraryViewPref = { ...current, ...patch };
  // Touch order so recently visited libraries survive the 64-entry cap.
  delete all[libraryId];
  all[libraryId] = next;
  writeJsonRecord(LIBRARY_VIEW_PREFS_KEY, all, storage);
  return next;
}

export function clearLibraryViewPref(
  libraryId: string,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  if (!libraryId) return;
  const all = readJsonRecord<LibraryViewPref>(LIBRARY_VIEW_PREFS_KEY, storage);
  if (!(libraryId in all)) return;
  delete all[libraryId];
  writeJsonRecord(LIBRARY_VIEW_PREFS_KEY, all, storage);
}

export function readGridInfoOpen(storage?: Pick<Storage, 'getItem'> | null): boolean {
  try {
    return resolveStore(storage)?.getItem(GRID_INFO_OPEN_KEY) === '1';
  } catch {
    return false;
  }
}

export function writeGridInfoOpen(
  open: boolean,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  try {
    resolveWritableStore(storage)?.setItem(GRID_INFO_OPEN_KEY, open ? '1' : '0');
  } catch {
    /* Non-fatal. */
  }
}

export function readLastCollectionId(
  libraryId: string,
  storage?: Pick<Storage, 'getItem'> | null,
): string | undefined {
  if (!libraryId) return undefined;
  const all = readJsonRecord<string>(LIBRARY_LAST_COLLECTION_KEY, storage);
  return typeof all[libraryId] === 'string' ? all[libraryId] : undefined;
}

export function writeLastCollectionId(
  libraryId: string,
  collectionId: string,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  if (!libraryId || !collectionId) return;
  const all = readJsonRecord<string>(LIBRARY_LAST_COLLECTION_KEY, storage);
  delete all[libraryId];
  all[libraryId] = collectionId;
  writeJsonRecord(LIBRARY_LAST_COLLECTION_KEY, all, storage);
}

export function readLastPairRawJpeg(storage?: Pick<Storage, 'getItem'> | null): boolean {
  try {
    return resolveStore(storage)?.getItem(DEFAULT_PAIR_RAW_JPEG_KEY) === '1';
  } catch {
    return false;
  }
}

export function writeLastPairRawJpeg(
  pair: boolean,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  try {
    resolveWritableStore(storage)?.setItem(DEFAULT_PAIR_RAW_JPEG_KEY, pair ? '1' : '0');
  } catch {
    /* Non-fatal. */
  }
}

export function isLibrarySyncPolicy(value: unknown): value is LibrarySyncPolicy {
  return value === 'auto' || value === 'on_open' || value === 'manual';
}

export function readLibrarySyncPolicy(
  libraryId: string,
  storage?: Pick<Storage, 'getItem'> | null,
  remote = false,
): LibrarySyncPolicy {
  const fallback = remote ? 'manual' : 'auto';
  if (!libraryId) return fallback;
  const all = readJsonRecord<string>(LIBRARY_SYNC_POLICY_KEY, storage);
  const raw = all[libraryId];
  return isLibrarySyncPolicy(raw) ? raw : fallback;
}

export function writeLibrarySyncPolicy(
  libraryId: string,
  policy: LibrarySyncPolicy,
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null,
): void {
  if (!libraryId) return;
  const all = readJsonRecord<string>(LIBRARY_SYNC_POLICY_KEY, storage);
  delete all[libraryId];
  all[libraryId] = policy;
  writeJsonRecord(LIBRARY_SYNC_POLICY_KEY, all, storage);
}
