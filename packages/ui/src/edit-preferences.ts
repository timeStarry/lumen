import type { Asset } from './model';

export type PairEditTarget = 'prefer_raw' | 'current';
export type SaveDestinationMode = 'subfolder' | 'alongside' | 'fixed';

export interface EditSavePreferences {
  /** Preferred source when opening Edit on a paired RAW + JPEG photo. */
  pairTarget: PairEditTarget;
  /** Default destination policy for saving edited works. */
  saveMode: SaveDestinationMode;
  /** Subfolder name created beside the original photo when `saveMode === 'subfolder'`. */
  subfolderName: string;
  /** Fixed export folder path when `saveMode === 'fixed'`. */
  fixedDirectory: string;
  /** When true, opens ExportDialog pre-filled with the default directory; when false, saves silently in 1 click. */
  askBeforeSave: boolean;
}

export const EDIT_PREFS_CHANGED_EVENT = 'lumen-edit-prefs-changed';
const STORAGE_KEY = 'lumen.edit.preferences.v1';

export const DEFAULT_EDIT_SAVE_PREFS: EditSavePreferences = {
  pairTarget: 'prefer_raw',
  saveMode: 'subfolder',
  subfolderName: 'Lumen 导出',
  fixedDirectory: '',
  askBeforeSave: true,
};

export const PAIR_EDIT_TARGET_OPTIONS: Array<{ value: PairEditTarget; label: string }> = [
  { value: 'prefer_raw', label: '优先编辑 RAW（推荐）' },
  { value: 'current', label: '编辑当前查看的文件' },
];

export const SAVE_DESTINATION_MODE_OPTIONS: Array<{ value: SaveDestinationMode; label: string }> = [
  { value: 'subfolder', label: '原片目录下新建子文件夹' },
  { value: 'alongside', label: '与原片同目录（自动防重名）' },
  { value: 'fixed', label: '固定导出文件夹' },
];

function cleanSubfolderName(raw: unknown): string {
  const s = typeof raw === 'string' ? raw.trim().replace(/[\\/:*?"<>|]/g, '') : '';
  return s || DEFAULT_EDIT_SAVE_PREFS.subfolderName;
}

export function readEditSavePreferences(storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null): EditSavePreferences {
  if (!storage) return { ...DEFAULT_EDIT_SAVE_PREFS };
  try {
    const raw = storage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_EDIT_SAVE_PREFS };
    const parsed = JSON.parse(raw) as Partial<EditSavePreferences>;
    return {
      pairTarget: parsed.pairTarget === 'current' ? 'current' : 'prefer_raw',
      saveMode:
        parsed.saveMode === 'alongside' || parsed.saveMode === 'fixed'
          ? parsed.saveMode
          : 'subfolder',
      subfolderName: cleanSubfolderName(parsed.subfolderName),
      fixedDirectory: typeof parsed.fixedDirectory === 'string' ? parsed.fixedDirectory.trim() : '',
      askBeforeSave:
        typeof parsed.askBeforeSave === 'boolean'
          ? parsed.askBeforeSave
          : DEFAULT_EDIT_SAVE_PREFS.askBeforeSave,
    };
  } catch {
    return { ...DEFAULT_EDIT_SAVE_PREFS };
  }
}

export function writeEditSavePreferences(
  patch: Partial<EditSavePreferences>,
  storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null,
): EditSavePreferences {
  const next: EditSavePreferences = {
    ...readEditSavePreferences(storage),
    ...patch,
  };
  next.subfolderName = cleanSubfolderName(next.subfolderName);
  next.fixedDirectory = next.fixedDirectory.trim();
  try {
    storage?.setItem(STORAGE_KEY, JSON.stringify(next));
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent(EDIT_PREFS_CHANGED_EVENT));
    }
  } catch {
    /* ignore storage write errors */
  }
  return next;
}

function parentDirectoryOf(filePath: string): { dir: string; sep: string } | null {
  if (!filePath) return null;
  const cleaned = filePath.replace(/^\\\\\?\\UNC\\/, '\\\\').replace(/^\\\\\?\\/, '');
  const sep = cleaned.includes('\\') && !cleaned.includes('/') ? '\\' : '/';
  const lastIdx = Math.max(cleaned.lastIndexOf('\\'), cleaned.lastIndexOf('/'));
  if (lastIdx <= 0) return null;
  return { dir: cleaned.slice(0, lastIdx), sep };
}

export interface ResolvedSaveDestination {
  directory: string;
  createParentDir: boolean;
  /** True when the destination could not be resolved (e.g. remote asset with relative mode or empty fixed path). */
  needsPrompt: boolean;
}

/** Resolves the export folder for an asset based on user save preferences. */
export function resolveSaveDestination(
  asset: Pick<Asset, 'path' | 'source_key'> | undefined,
  prefs: EditSavePreferences,
  isDesktop: boolean,
): ResolvedSaveDestination {
  if (!isDesktop) {
    return { directory: '', createParentDir: false, needsPrompt: false };
  }
  if (prefs.saveMode === 'fixed') {
    const dir = prefs.fixedDirectory.trim();
    return { directory: dir, createParentDir: false, needsPrompt: !dir };
  }
  // Remote assets (WebDAV/S3) have no local user photo directory; fall back to fixedDirectory or prompt.
  if (!asset || asset.source_key) {
    const fallback = prefs.fixedDirectory.trim();
    return { directory: fallback, createParentDir: false, needsPrompt: !fallback };
  }
  const parent = parentDirectoryOf(asset.path);
  if (!parent) {
    return { directory: prefs.fixedDirectory.trim(), createParentDir: false, needsPrompt: true };
  }
  if (prefs.saveMode === 'alongside') {
    return { directory: parent.dir, createParentDir: false, needsPrompt: false };
  }
  const base = parent.dir.replace(/[\\/]+$/, '');
  return {
    directory: `${base}${parent.sep}${cleanSubfolderName(prefs.subfolderName)}`,
    createParentDir: true,
    needsPrompt: false,
  };
}
