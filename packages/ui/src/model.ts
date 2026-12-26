export interface Library {
  id: string;
  name: string;
  root: string;
  created_at: string;
  storage_id?: string | null;
  source_prefix?: string;
  source_kind?: 'local' | 'webdav' | 's3';
  source_name?: string;
  source_endpoint?: string;
  source_revision?: string;
  /** A filesystem library over a UNC path or mapped network drive. */
  network_path?: boolean;
  connected?: boolean;
  availability?: Availability;
  /** Per-library write capability for remote targets, scoped to `source_prefix`. */
  write_capability?: WriteCapability;
  hidden?: boolean;
  pair_raw_jpeg?: boolean;
  /** Indexed file rows excluding missing and trashed files. RAW + JPEG counts twice. */
  asset_count?: number;
  /** Newest camera-local capture day, YYYY-MM-DD. */
  latest_capture?: string | null;
  /** Up to four recent photos for the overview card. */
  cover_asset_ids?: string[];
  /** True when backed by an external / removable volume. */
  removable?: boolean;
  volume_label?: string | null;
  /** Suggested mounted path when a removable drive reconnected at a new mount point. */
  relocatable_path?: string | null;
}
export interface Crop {
  x: number;
  y: number;
  width: number;
  height: number;
}
export const VIDEO_EXTENSIONS = [
  'mp4',
  'mov',
  'm4v',
  'webm',
  'avi',
  'mkv',
  'mts',
  'm2ts',
  '3gp',
] as const;

export function isVideoExtension(ext: string): boolean {
  const clean = ext.trim().replace(/^\./, '').toLowerCase();
  return (VIDEO_EXTENSIONS as readonly string[]).includes(clean);
}

export function formatDurationSeconds(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '';
  const total = Math.round(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

import type { EditRecipe } from './edit/recipe';

export type PairVariant = Pick<Asset, 'id' | 'filename' | 'extension' | 'kind' | 'has_edits'> & {
  size?: number;
  missing?: boolean;
};

export interface PairBadgeInfo {
  isPair: boolean;
  rawExt: string;
  jpgExt: string;
  rawEdited: boolean;
  jpgEdited: boolean;
  anyEdited: boolean;
  currentIsRaw: boolean;
  tooltip: string;
}

/**
 * Computes consistent RAW+JPEG pair badge presentation across Gallery, Filmstrip, Viewer, and Inspector.
 * Always keeps pair identity stable (never flips from JPG to NEF) while highlighting whichever side has edits.
 */
export function describePairBadge(
  asset: Pick<Asset, 'id' | 'extension' | 'kind' | 'has_edits' | 'crop' | 'variants'>,
): PairBadgeInfo {
  const variants = asset.variants;
  if (!Array.isArray(variants) || variants.length !== 2) {
    const edited = Boolean(asset.has_edits || asset.crop);
    return {
      isPair: false,
      rawExt: asset.kind === 'raw' ? asset.extension.toUpperCase() : '',
      jpgExt: asset.kind !== 'raw' ? asset.extension.toUpperCase() : '',
      rawEdited: asset.kind === 'raw' && edited,
      jpgEdited: asset.kind !== 'raw' && edited,
      anyEdited: edited,
      currentIsRaw: asset.kind === 'raw',
      tooltip: asset.extension.toUpperCase(),
    };
  }
  const rawSide = variants.find((v) => v.kind === 'raw') ?? variants[0]!;
  const jpgSide = variants.find((v) => v.kind !== 'raw') ?? variants[1]!;
  const rawExt = rawSide.extension.toUpperCase();
  const jpgExt = jpgSide.extension.toUpperCase();
  const selfEdited = Boolean(asset.has_edits || asset.crop);
  const rawEdited = asset.id === rawSide.id ? selfEdited : Boolean(rawSide.has_edits);
  const jpgEdited = asset.id === jpgSide.id ? selfEdited : Boolean(jpgSide.has_edits);
  const anyEdited = rawEdited || jpgEdited;
  const tooltip =
    rawEdited && jpgEdited
      ? `RAW + JPEG 配对（${rawExt} 与 ${jpgExt} 均已编辑）`
      : rawEdited
        ? `RAW + JPEG 配对（已编辑 ${rawExt}）`
        : jpgEdited
          ? `RAW + JPEG 配对（已编辑 ${jpgExt}）`
          : `RAW + JPEG 配对（未编辑 · 默认优先编辑 ${rawExt}）`;
  return {
    isPair: true,
    rawExt,
    jpgExt,
    rawEdited,
    jpgEdited,
    anyEdited,
    currentIsRaw: asset.kind === 'raw',
    tooltip,
  };
}

export interface Asset {
  id: string;
  library_id: string;
  path: string;
  filename: string;
  extension: string;
  kind: 'raster' | 'raw' | 'video';
  size: number;
  /** Filesystem/source creation time; empty or absent when the source cannot provide it. */
  created_at?: string;
  /** Camera local date/time, without a fabricated timezone; unavailable times are empty. */
  captured_at?: string;
  capture_status?: 'available' | 'missing' | 'pending';
  modified_at: string;
  width?: number;
  height?: number;
  rating: number;
  /** Culling mark stored in the catalog; never written to the original. */
  flag?: Flag;
  /** Photographer color label (6=red, 7=yellow, 8=green, 9=blue); synced to xmp:Label. */
  color_label?: ColorLabel;
  /** Hierarchical keywords such as `人像 > 客片`, synced to dc:subject / lr:hierarchicalSubject. */
  keywords?: string[];
  metadata: Record<string, string>;
  crop?: Crop | null;
  /** Non-destructive editing recipe (v15). Omitted/null when unedited. */
  edit?: EditRecipe | null;
  /** Fast indicator for grid badges and filters. */
  has_edits?: boolean;
  /** True when the sidecar `.xmp` contains external advanced `crs:*` tags preserved read-only. */
  external_xmp_advanced?: boolean;
  availability: string;
  source_key?: string | null;
  /** File-backed UNC or mapped network location, as classified for this read. */
  network_path?: boolean;
  cache_pinned?: boolean;
  cache_update_available?: boolean;
  /** Client-side refresh token for rendered previews (bumped on edit/crop/refresh); never persisted. */
  preview_revision?: number;
  /** Client-side refresh token for raw uncropped source pixels (bumped ONLY on asset.refresh). */
  source_revision?: number;
  variants?: PairVariant[];
}
export type Flag = 'none' | 'pick' | 'reject';
export type FlagFilter = 'any' | 'pick' | 'none' | 'reject' | 'not_reject';
export type ColorLabel = 'none' | 'red' | 'yellow' | 'green' | 'blue';
export type ColorLabelFilter = 'any' | ColorLabel;
export type CollectionKind = 'manual' | 'smart';
export interface Collection {
  id: string;
  library_id: string;
  name: string;
  kind: CollectionKind;
  rules?: SmartCollectionRules | null;
  rule_error?: string;
  item_count: number;
  created_at: string;
}
export type SmartCollectionRules = Partial<
  Omit<AssetListOptions, 'limit' | 'offset' | 'collection_id' | 'library_id' | 'review_state' | 'workflow_id'>
>;
export interface AssetListOptions {
  library_id?: string;
  /** Validate a temporary work binding in the same read as the photos. */
  workflow_id?: string;
  flag?: FlagFilter;
  color_label?: ColorLabelFilter;
  collection_id?: string;
  keyword?: string;
  import_batch_id?: string;
  camera?: string;
  lens?: string;
  /** Inclusive camera-local capture dates, YYYY-MM-DD. */
  captured_from?: string;
  captured_to?: string;
  query?: string;
  rating?: number;
  format?: 'all' | 'photo' | 'raw' | 'jpeg' | 'video';
  sort_by?: 'captured_at' | 'created_at' | 'modified_at' | 'filename' | 'rating';
  sort_direction?: 'asc' | 'desc';
  limit?: number;
  offset?: number;
  /** Library-relative folder such as `Kyoto/01 岚山`, including its subfolders. */
  folder?: string;
  /** Applied after ordinary filters and pair collapse, exactly as counted on Overview. */
  review_state?: 'pick' | 'reject' | 'rated' | 'unmarked';
  /** Highest rating to include; with `flag: 'none'` and 0 this is "not yet processed". */
  rating_max?: number;
  /** Inclusive EXIF focal length range in mm. */
  focal_min?: number;
  focal_max?: number;
  /** Inclusive ISO range. */
  iso_min?: number;
  iso_max?: number;
}
export interface FolderNode {
  path: string;
  name: string;
  count: number;
  children: FolderNode[];
}
export interface LibraryFolders {
  library_id: string;
  total: number;
  folders: FolderNode[];
}
export interface StatsBin {
  label: string;
  min: number;
  max: number | null;
  count: number;
}
export interface LibraryStats {
  photos: number;
  files: number;
  bytes: number;
  picks: number;
  rejects: number;
  rated: number;
  unprocessed: number;
  undated: number;
  days: { day: string; count: number }[];
  timeline_overlaps?: { week: Record<string, number>; month: Record<string, number> };
  cameras: { name: string; count: number }[];
  lenses: { name: string; count: number }[];
  focal: StatsBin[];
  iso: StatsBin[];
}
export interface TrashResult {
  trashed: string[];
  tokens?: Record<string, string>;
  failed: { id: string; message: string }[];
  permanent?: boolean;
}
export interface AssetFacets {
  cameras: { value: string; count: number }[];
  lenses: { value: string; count: number }[];
  captured: { first: string | null; last: string | null };
}
export interface AssetListResult {
  items: Asset[];
  total: number;
  file_total?: number;
}
export interface AssetIdsResult {
  companions?: Record<string, string>;
  ids: string[];
  total: number;
  file_total: number;
}
export interface FingerprintStatus {
  library_id: string;
  total: number;
  known: number;
  pending: number;
  pending_bytes: number;
  remote: boolean;
  job: null | {
    id: string;
    status: 'running' | 'stopping' | 'completed' | 'cancelled' | 'failed';
    total: number;
    processed: number;
    hashed: number;
    failed: number;
    bytes_read: number;
    error?: string | null;
  };
}
export interface CaptureIndexStatus {
  library_id: string;
  total: number;
  known: number;
  missing: number;
  pending: number;
  job: null | {
    id: string;
    library_id: string;
    status: 'running' | 'stopping' | 'completed' | 'cancelled' | 'failed';
    total: number;
    processed: number;
    found: number;
    missing: number;
    failed: number;
    error?: string;
  };
}
export type PreviewTier = 't256' | 't512' | 't1024' | 'p2560' | 'full';
export const TIER_PIXELS: Record<PreviewTier, number> = {
  t256: 256,
  t512: 512,
  t1024: 1024,
  p2560: 2560,
  full: 9600,
};
/** Metadata only: pixels are served by the `neb` protocol at `previewUrl(asset, tier)`. */
export interface Preview {
  asset?: Asset;
  tier: PreviewTier;
  width: number;
  height: number;
  source: string;
  coordinate_mapping?: {
    orientation: number;
    full_width: number;
    full_height: number;
    crop: Crop;
  };
}
export interface FocusRegion extends Crop {
  kind: 'selected' | 'active';
}
export interface FocusInfo {
  status: 'available' | 'missing' | 'unsupported';
  reason?: string;
  source: 'nikon_afinfo2' | null;
  coordinate_space: 'oriented_full_image';
  orientation: number;
  image_width?: number;
  image_height?: number;
  regions: FocusRegion[];
}
export interface Histogram {
  asset?: Asset;
  red: number[];
  green: number[];
  blue: number[];
  luminance: number[];
  pixels: number;
  source: string;
}
export interface StorageConfig {
  id: string;
  revision?: string;
  name: string;
  kind: 'local' | 'webdav' | 's3';
  endpoint: string;
  root?: string;
  bucket?: string;
  region?: string;
  connected?: boolean;
  availability?: Availability;
  tls_certificate_sha256?: string | null;
  remember_credentials?: boolean;
  credential_status?: 'system' | 'session' | 'missing' | 'unavailable' | 'not_required';
  /** Result of the explicit write test in this app session. */
  write_capability?: WriteCapability;
}
export type WriteCapability = 'unverified' | 'verified' | 'unsupported';
export interface WriteCheck {
  id: string;
  prefix?: string;
  write_capability: WriteCapability;
  error?: string | null;
  leftover?: string | null;
  checked_at: string;
}
export interface Volume {
  id: string;
  name: string;
  path: string;
  kind: string;
  removable: boolean;
  available_bytes?: number | null;
}
export type Availability =
  | 'unchecked'
  | 'online'
  | 'offline'
  | 'auth_required'
  | 'trust_required'
  | 'error';
export interface StorageCheck {
  id: string;
  connected: boolean;
  availability?: Availability;
  credential_status: StorageConfig['credential_status'];
  checked_at: string;
  error: string | null;
}
export interface ScanResult {
  indexed: number;
  skipped: number;
  /** Missing photos matched to a moved or renamed file; their marks were kept. Local scans only. */
  moved?: number;
  /** Local originals newly confirmed missing by a completed scan. */
  missing?: number;
  cancelled?: boolean;
  errors: { path: string; message: string }[];
}
export interface ScanProgress {
  library_id: string;
  phase: 'discovering' | 'indexing' | 'finalizing' | string;
  discovered: number;
  processed: number;
  indexed: number;
  skipped: number;
  total: number;
  current_folder: string;
}
export interface ScanStatus {
  library_id: string;
  active: boolean;
  cancelling: boolean;
  progress?: ScanProgress | null;
}
export interface TlsCertificate {
  endpoint: string;
  sha256: string;
  subject: string;
  issuer: string;
  not_before: string;
  not_after: string;
  subject_alt_names: string[];
}
export interface StorageEntry {
  key: string;
  size: number;
  is_dir: boolean;
}
export interface ImportItem {
  source: string;
  relative_path: string;
  size: number;
  status: string;
  /** exif, paired_exif, import_date, modified_time, unknown or preserved. */
  date_source?: string;
}
export type RenameMode = 'keep' | 'date_prefix_seq' | 'prefix_original';
export interface OrganizeRules {
  date_basis: 'capture' | 'import' | 'none' | 'preserve';
  date_layout: 'Y-M-D' | 'Y/Y-M-D' | 'Y/M/Y-M-D' | 'Y/M/D';
  type_split: 'none' | 'by_kind';
  unknown_date: 'folder' | 'modified_time';
  subfolder: string;
  rename_mode?: RenameMode;
  rename_prefix?: string;
  include_videos?: boolean;
}
export interface ImportPlan {
  id: string;
  source: string;
  destination: string;
  items: ImportItem[];
  total_bytes: number;
  duplicate_count: number;
  /** Same name, size and capture day as an unhashed library file; skipped unless included. */
  likely_duplicate_count?: number;
  /** Present for NAS targets: whether this location passed the write test. */
  write_capability?: WriteCapability;
  library_id?: string;
  backup_destination?: string;
  warnings: string[];
  [key: string]: unknown;
}
export interface Card {
  id: string;
  name: string;
  location_id: string;
  volume_label?: string | null;
  volume_serial?: string | null;
  capacity_bytes?: number | null;
  last_mount_path?: string | null;
  last_seen_at?: string | null;
  default_preset_id?: string | null;
  created_at: string;
  last_import_at?: string | null;
}
export type CardIdentification =
  | { status: 'known'; card: Card }
  | { status: 'unknown' | 'foreign'; candidates: Card[]; identity_id?: string };
export interface ImportPreset {
  id: string;
  name: string;
  library_id: string;
  rules: OrganizeRules;
  deduplicate: boolean;
  created_at: string;
}
export interface ImportBatch {
  id: string;
  library_id: string;
  card_id?: string | null;
  source: string;
  started_at: string;
  finished_at?: string | null;
  status: string;
  copied: number;
  duplicates: number;
  failed: number;
  asset_count: number;
}
export interface ImportResult {
  id: string;
  plan_id: string;
  source: string;
  destination: string;
  status: 'completed' | 'partial' | 'failed' | 'interrupted' | 'cancelled';
  started_at: string;
  finished_at?: string;
  total: number;
  copied: number;
  duplicates: number;
  failed: number;
  skipped_unselected?: number;
  /** History summaries include all failure details but omit completed item payloads. */
  receipt_counts?: {
    copied: number;
    duplicate: number;
    likely_duplicate: number;
    failed: number;
    total: number;
  };
  backup_destination?: string;
  backup_copied?: number;
  backup_failed?: number;
  backup_errors?: string[];
  items: {
    source: string;
    destination: string;
    status: 'copied' | 'duplicate' | 'likely_duplicate' | 'failed';
    size: number;
    error?: string;
  }[];
  originals_retained: boolean;
  library_id?: string;
  indexing?: ScanResult;
  indexing_error?: string;
  batch?: ImportBatch;
  batch_error?: string;
  journal_error?: string;
  [key: string]: unknown;
}

export interface ImportProgress {
  plan_id: string;
  status: string;
  total_items: number;
  done_items: number;
  total_bytes: number;
  copied_bytes: number;
  processed_bytes?: number;
  staged?: { written_bytes: number; total_bytes: number };
  current_file?: string | null;
  backup_copied: number;
  cancelling: boolean;
}

export interface ImportStatus {
  active: boolean;
  indexing?: { done: number; total: number } | null;
  plan_id?: string | null;
  cancelling: boolean;
  progress?: ImportProgress | null;
}

export interface XmpPolicy {
  auto_write: boolean;
  remote_auto_write?: boolean;
}

export interface XmpSyncReport {
  written?: number;
  skipped?: number;
  updated?: number;
  unchanged?: number;
  missing_sidecar?: number;
  errors: { id: string; path: string; message: string }[];
}

export function bytes(value: number): string {
  if (!Number.isFinite(value) || value < 0) return '—';
  if (value < 1024) return `${value} B`;
  const power = Math.min(Math.floor(Math.log(value) / Math.log(1024)), 4);
  return `${(value / 1024 ** power).toFixed(power === 1 ? 0 : 1)} ${['B', 'KB', 'MB', 'GB', 'TB'][power]}`;
}

export const fullCrop: Crop = { x: 0, y: 0, width: 1, height: 1 };
export function validCrop(crop: Crop): boolean {
  return (
    Object.values(crop).every(Number.isFinite) &&
    crop.x >= 0 &&
    crop.y >= 0 &&
    crop.width > 0 &&
    crop.height > 0 &&
    crop.x + crop.width <= 1.000001 &&
    crop.y + crop.height <= 1.000001
  );
}
export function cropFromPoints(
  start: { x: number; y: number },
  end: { x: number; y: number },
): Crop {
  const clamp = (n: number) => Math.min(1, Math.max(0, n));
  const x = Math.min(0.995, clamp(Math.min(start.x, end.x)));
  const y = Math.min(0.995, clamp(Math.min(start.y, end.y)));
  return {
    x,
    y,
    width: Math.max(0.005, clamp(Math.max(start.x, end.x)) - x),
    height: Math.max(0.005, clamp(Math.max(start.y, end.y)) - y),
  };
}
export function resolveEffectivePreferRaw(
  asset:
    | Partial<Pick<Asset, 'kind' | 'extension' | 'source_key' | 'availability' | 'cache_pinned'>>
    | undefined,
  options: {
    editActive?: boolean;
    cropMode?: boolean;
    preferRaw?: boolean;
    rawFallback?: boolean;
    rawUnavailable?: boolean;
  },
): boolean {
  if (!asset || asset.kind !== 'raw') return false;
  if (options.rawUnavailable || options.rawFallback) return false;
  // Keep remote NAS/WebDAV/S3 RAWs on streamed/embedded previews unless pinned locally,
  // so neither viewing nor entering Edit mode triggers E_DOWNLOAD_REQUIRED.
  if (asset.source_key && !asset.cache_pinned) return false;
  const ext = (asset.extension || '').toLowerCase();
  if (options.editActive) {
    // True RAW sensor demosaic in Darkroom for WYSIWYG parity with export; skip known embedded-only CR3.
    return ext !== 'cr3';
  }
  if (options.cropMode) return false;
  return Boolean(options.preferRaw);
}

export function imageRequestKey(
  asset: Pick<Asset, 'id' | 'crop' | 'edit' | 'preview_revision' | 'source_revision'>,
  uncropped = false,
  preferRaw = false,
  superResScale: 1 | 2 | 4 = 1,
): string {
  const sr = uncropped && (superResScale === 2 || superResScale === 4) ? superResScale : 1;
  return JSON.stringify({
    id: asset.id,
    crop: uncropped ? null : asset.crop || null,
    ...(uncropped || !asset.edit ? {} : { edit: asset.edit }),
    uncropped,
    // Uncropped Darkroom base pixels never change on edit/crop auto-saves — only on source refresh.
    revision: uncropped ? asset.source_revision || 0 : asset.preview_revision || 0,
    ...(preferRaw ? { preferRaw: true } : {}),
    ...(sr > 1 ? { sr } : {}),
  });
}
/** Request the same base, crop and sensor mode as the displayed frame. */
export function histogramParams(key: string) {
  const { id, preferRaw, uncropped } = JSON.parse(key) as {
    id: string;
    preferRaw?: boolean;
    uncropped: boolean;
  };
  return {
    id,
    ...(preferRaw ? { prefer_raw: true } : {}),
    ...(uncropped ? { uncropped: true } : {}),
  };
}

export function histogramFromPixels(data: ArrayLike<number>): Omit<Histogram, 'source'> {
  const red = Array(256).fill(0),
    green = Array(256).fill(0),
    blue = Array(256).fill(0),
    luminance = Array(256).fill(0);
  let pixels = 0;
  for (let i = 0; i + 3 < data.length; i += 4) {
    if (data[i + 3] === 0) continue;
    red[data[i]]++;
    green[data[i + 1]]++;
    blue[data[i + 2]]++;
    luminance[Math.round(0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2])]++;
    pixels++;
  }
  return { red, green, blue, luminance, pixels };
}
export function histogramPath(bins: number[], ceiling: number): string {
  if (!bins.length || !ceiling) return '';
  return `M0,80 ${bins.map((n, i) => `L${i},${80 - Math.min(1, n / ceiling) * 76}`).join(' ')} L255,80 Z`;
}
export function renderSourceLabel(source: string | undefined, rawUnavailable = false): string {
  if (source === 'embedded_jpeg' || source === 'remote_embedded_jpeg')
    return rawUnavailable ? '相机内嵌预览 · RAW 原始解码不可用' : '相机内嵌预览';
  return source === 'raw_demosaic'
      ? 'RAW 基础显影 · 显示 RGB'
      : source === 'raster'
        ? '原图解码 · 显示 RGB'
        : source || '';
}
export function isTextEntry(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  return (
    !!element &&
    (['INPUT', 'TEXTAREA', 'SELECT'].includes(element.tagName) || element.isContentEditable)
  );
}
export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'object' && error && 'message' in error) return String(error.message);
  if (typeof error === 'string') {
    try {
      return JSON.parse(error).message || error;
    } catch {
      return error;
    }
  }
  return '操作未完成，请检查连接或文件权限后重试。';
}
