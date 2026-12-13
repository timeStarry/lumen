import type { ImportItem, ImportPlan, Library, OrganizeRules } from '../model';
import { companionGroupKey } from '../workspace';
import { safeStorageMessage } from '../storage-error';
import { isSelectableImportStatus } from './import-plan-stats';

export interface ImportDraft {
  source: string;
  target?: Library;
  rules: OrganizeRules;
  deduplicate: boolean;
  backup?: string;
  /** Mapped volumes can look like plain local paths. */
  networkVolume?: boolean;
}

/** Includes the actual binding, not just a library ID that can be rebound. */
export function destinationKey(target?: Library): string {
  return JSON.stringify([
    target?.id,
    target?.source_kind,
    target?.root,
    target?.storage_id,
    target?.source_endpoint,
    target?.source_revision,
    target?.source_prefix,
  ]);
}

export function reviewedLocation(target: Library) {
  return {
    library_id: target.id,
    expected_revision: target.source_revision,
    expected_prefix: target.source_prefix,
  };
}

export function importProblem(error: unknown): string {
  const message = safeStorageMessage(error);
  if (/Storage location changed|Library folder changed/i.test(message))
    return '目标连接或目录已更改。请刷新图片库，核对目标后重新扫描来源。';
  if (/remote duplicate changed|Missing duplicate key/i.test(message))
    return '图片库中的重复项已变化或无法核实。请重新扫描来源并核对计划。';
  if (/Import source changed after planning/i.test(message))
    return '来源已更换。请核对存储卡并重新扫描来源。';
  if (/Plan not found/i.test(message)) return '上一次导入计划已失效，请重新扫描来源。';
  return message;
}

export function reviewKey(draft: ImportDraft): string {
  return JSON.stringify([
    draft.source.trim(),
    destinationKey(draft.target),
    draft.rules,
    draft.deduplicate,
    draft.backup?.trim(),
    draft.networkVolume || false,
  ]);
}

const isXmp = (path: string) => /\.xmp$/i.test(path);

/** The service attaches only a same-directory, same-stem XMP to an image.
 * A JPEG and a RAW can be chosen separately, even when they share a sidecar. */
export function importSelection(items: readonly ImportItem[], includeLikely: boolean) {
  const selectable = items.filter((item) => isSelectableImportStatus(item, includeLikely));
  const sidecars = new Map<string, string[]>();
  for (const item of selectable) {
    if (!isXmp(item.source)) continue;
    const key = companionGroupKey(item.source);
    const paths = sidecars.get(key) ?? [];
    paths.push(item.source);
    sidecars.set(key, paths);
  }

  function required(selection: ReadonlySet<string>) {
    const linked = new Set<string>();
    if (sidecars.size)
      for (const path of selection) {
        if (isXmp(path)) continue;
        for (const xmp of sidecars.get(companionGroupKey(path)) ?? []) linked.add(xmp);
      }
    return linked;
  }

  function select(previous: ReadonlySet<string>, paths: readonly string[], checked: boolean) {
    const next = new Set(previous);
    for (const path of paths) {
      if (checked) next.add(path);
      else {
        next.delete(path);
        // Drop the sidecar only when its last selected image goes away.
        if (sidecars.size && !isXmp(path))
          for (const xmp of sidecars.get(companionGroupKey(path)) ?? []) next.delete(xmp);
      }
    }
    for (const path of required(next)) next.add(path);
    return next;
  }

  return { selectable, required, select };
}

export interface ReviewedSelection {
  source: string;
  selected: ReadonlySet<string>;
  /** A user-narrowed selection must never silently grow when rules change. */
  narrowed: boolean;
}

/**
 * Only a deliberate checkbox edit may widen a narrowed review. Files hidden by
 * a rule or reclassified as duplicates retain their previous permission.
 */
export function rememberSelection(
  items: readonly ImportItem[],
  source: string,
  chosen: ReadonlySet<string>,
  includeLikely: boolean,
  previous?: ReviewedSelection,
): ReviewedSelection | undefined {
  const keep = previous?.narrowed && previous.source === source ? previous.selected : undefined;
  if (
    !keep &&
    !items.some((item) => isSelectableImportStatus(item, includeLikely) && !chosen.has(item.source))
  )
    return undefined;
  const selected = new Set(chosen.size ? keep : undefined);
  for (const item of items) {
    if (!isSelectableImportStatus(item, includeLikely)) continue;
    if (chosen.has(item.source)) selected.add(item.source);
    else selected.delete(item.source);
  }
  return { source, selected, narrowed: true };
}

export function selectionForPlan(
  plan: Pick<ImportPlan, 'items'>,
  source: string,
  previous?: ReviewedSelection,
): Set<string> {
  const keep = previous?.narrowed && previous.source === source ? previous.selected : undefined;
  if (!keep) {
    const all = new Set<string>();
    for (const item of plan.items) if (item.status === 'pending') all.add(item.source);
    return all;
  }
  const { selectable, select } = importSelection(plan.items, false);
  const chosen = selectable.filter((item) => keep.has(item.source));
  return select(
    new Set(),
    chosen.map((item) => item.source),
    true,
  );
}

/** Count only existing files that this submission may send to the backup disk. */
export function backupReview(
  plan: ImportPlan | undefined,
  includeLikely: boolean,
  scope?: ReadonlySet<string>,
) {
  let count = 0;
  let pending = false;
  if (plan?.backup_destination) {
    for (const item of plan.items) {
      if (scope && !scope.has(item.source)) continue;
      if (item.status === 'duplicate') count++;
      if (isSelectableImportStatus(item, includeLikely)) pending = true;
    }
  }
  return { count, repairOnly: count > 0 && !pending };
}

/** Omission means the entire plan, including existing files. A narrowed review
 * must send an explicit subset even when every remaining checkbox is checked. */
export function executionSubset(
  items: readonly ImportItem[],
  selected: ReadonlySet<string>,
  includeLikely: boolean,
  scope?: ReadonlySet<string>,
  backup = false,
): string[] | undefined {
  const chosen: string[] = [];
  let complete = !scope;
  let existing = false;
  for (const item of items) {
    if (isSelectableImportStatus(item, includeLikely)) {
      if (selected.has(item.source) && (!scope || scope.has(item.source))) chosen.push(item.source);
      else complete = false;
    } else if (backup && item.status === 'duplicate') {
      existing = true;
      if (scope?.has(item.source)) chosen.push(item.source);
    }
  }
  if (!chosen.length && !(complete && existing)) throw new Error('请先勾选要导入的文件。');
  return complete ? undefined : chosen;
}

/** Show a path from the selected, server-reviewed items. Prefer media over
 * a compulsory sidecar, even when the source enumerates the XMP first. */
export function selectedDestinations(items: readonly ImportItem[], selected: ReadonlySet<string>) {
  const groups = new Map<string, number>();
  let media: string | undefined;
  let first: string | undefined;
  for (const item of items) {
    if (!selected.size) break;
    if (!selected.has(item.source)) continue;
    const path = item.relative_path;
    first ??= path;
    if (!media && !isXmp(path)) media = path;
    const slash = path.lastIndexOf('/');
    const folder = slash < 0 ? '（根目录）' : path.slice(0, slash);
    groups.set(folder, (groups.get(folder) ?? 0) + 1);
  }
  return {
    example: media ?? first,
    folders: [...groups].sort((a, b) => b[1] - a[1]),
  };
}
