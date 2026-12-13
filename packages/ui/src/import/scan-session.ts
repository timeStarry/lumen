import type { ImportPlan, Volume } from '../model';
import { isSharePath, networkLibrary, networkPath } from '../network-path';
export { isSharePath, networkPath } from '../network-path';
import type { ImportDraft } from './review-state';

export interface PlanProgress {
  stage: 'source' | 'dates' | 'destination' | 'compare' | 'verify' | 'confirm';
  source_files: number;
  source_bytes: number;
  formats?: Record<string, { count: number; bytes: number }>;
  done: number;
  total: number | null;
  /** During verify, done/total count source files only. */
  targets_done?: number;
  targets_total?: number;
  current_file: string | null;
  sample_files: string[];
}

export interface ScanStatus {
  scan_id: string;
  status: 'idle' | 'queued' | 'running' | 'stopping' | 'cancelled' | 'completed' | 'failed';
  progress: PlanProgress | null;
}

export interface ScanCommands {
  status: (scan_id: string) => Promise<ScanStatus>;
  cancel: (scan_id: string) => Promise<unknown>;
}

export function newScanId(): string {
  // Some desktop webviews expose getRandomValues but not randomUUID.
  return Array.from(crypto.getRandomValues(new Uint32Array(4)), (n) =>
    n.toString(16).padStart(8, '0'),
  ).join('');
}

/** Delay the first poll so fast cards cost only one invocation. Never overlap polls. */
export function observeScan(id: string, commands: ScanCommands, publish: (s: ScanStatus) => void) {
  let stopped = false;
  let timer = setTimeout(poll, 80);
  async function poll() {
    if (stopped) return;
    try {
      const next = await commands.status(id);
      if (stopped || next?.scan_id !== id) return;
      if (['completed', 'failed', 'cancelled'].includes(next.status)) return;
      if (next.status !== 'idle') publish(next);
    } catch {
      // The plan promise owns success and failure. A progress glitch is non-fatal.
    }
    if (!stopped) timer = setTimeout(poll, 180);
  }
  return (cancel = false) => {
    if (stopped) return;
    stopped = true;
    clearTimeout(timer);
    if (cancel) void commands.cancel(id).catch(() => undefined);
  };
}

export function needsNetworkApproval(
  target: ImportDraft['target'],
  volumes: readonly Volume[] = [],
): boolean {
  return networkLibrary(target) || networkPath(target?.root, volumes);
}

export function canQueueNewFiles(draft: ImportDraft) {
  const target = draft.target;
  return Boolean(
    target &&
      !draft.networkVolume &&
      !needsNetworkApproval(target) &&
      !isSharePath(draft.source) &&
      draft.deduplicate &&
      draft.backup === undefined &&
      (!target.availability ||
        target.availability === 'online' ||
        target.availability === 'unchecked'),
  );
}

// Windows canonicalization may insert the extended-length prefix or normalize
// drive letters. Do not conflate different case-sensitive POSIX paths or aliases.
function sameLocation(a: string, b: string) {
  const normalize = (path: string) => {
    const value = path.replace(/^\\\\\?\\UNC\\/i, '\\\\').replace(/^\\\\\?\\/, '');
    if (/^(?:[a-z]:[\\/]|\\\\)/i.test(value)) {
      return value
        .replace(/\//g, '\\')
        .replace(/\\+$/, '')
        .replace(/^[a-z]:/i, (v) => v.toUpperCase());
    }
    return value.replace(/\/+$/, '') || '/';
  };
  return normalize(a) === normalize(b);
}

/** An explicit, one-scan shortcut. Only a clean, fully reviewed set may bypass the list. */
export function readyForNewFiles(
  draft: ImportDraft,
  plan: ImportPlan,
  selected: ReadonlySet<string>,
): boolean {
  if (
    !canQueueNewFiles(draft) ||
    !draft.target ||
    !selected.size ||
    plan.warnings.length ||
    plan.backup_destination ||
    plan.deduplicate !== true ||
    plan.likely_duplicate_count ||
    plan.destination_location ||
    (plan.library_id && plan.library_id !== draft.target.id) ||
    !sameLocation(plan.source, draft.source.trim()) ||
    !sameLocation(plan.destination, draft.target.root)
  )
    return false;
  let pending = 0;
  for (const item of plan.items) {
    if (item.status === 'duplicate') continue;
    if (item.status !== 'pending' || !selected.has(item.source)) return false;
    pending++;
  }
  return pending === selected.size;
}
