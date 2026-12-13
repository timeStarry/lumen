import { batch, createEffect, createMemo, createSignal, on, onCleanup } from 'solid-js';
import type { ImportPlan, Library } from '../model';
import { isRemoteLibrary } from '../workspace';
import {
  canQueueNewFiles,
  newScanId,
  observeScan,
  readyForNewFiles,
  type ScanCommands,
  type ScanStatus,
} from './scan-session';
import {
  importProblem,
  rememberSelection,
  reviewedLocation,
  reviewKey,
  selectionForPlan,
  type ImportDraft,
  type ReviewedSelection,
} from './review-state';

interface PlanController {
  draft: () => ImportDraft;
  canPlan: () => boolean;
  settled: () => boolean;
  executing: () => boolean;
  execute: (params: Record<string, unknown>) => Promise<ImportPlan>;
  apply: (plan: ImportPlan, target: Library, selected: Set<string>) => void;
  includeLikely: () => boolean;
  onError: (error: string) => void;
  onStart: () => void;
  scans?: ScanCommands;
  onReady?: () => boolean;
}

/**
 * Only the reviewed snapshot can be executed. A draft change invalidates it
 * synchronously (before debounce); a slow response cannot make it current again.
 */
export function createPlanController(options: PlanController) {
  const [plan, setPlan] = createSignal<ImportPlan>();
  const [planning, setPlanning] = createSignal(false);
  const key = createMemo(() => reviewKey(options.draft()));
  const [reviewedKey, setReviewedKey] = createSignal('');
  const current = () => !!plan() && key() === reviewedKey();
  let generation = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lastSource = '';
  let requestedKey = '';
  const [previous, setPrevious] = createSignal<ReviewedSelection>();
  let followRules = false;
  let stopObserving: ((cancel?: boolean) => void) | undefined;
  const [scan, setScan] = createSignal<ScanStatus>();
  const [queuedId, setQueuedId] = createSignal('');
  const [reviewNotice, setReviewNotice] = createSignal('');

  function endScan(cancel: boolean) {
    stopObserving?.(cancel);
    stopObserving = undefined;
    setScan(undefined);
    setQueuedId('');
  }

  const scope = () => {
    const selection = previous();
    return selection?.source === lastSource ? selection.selected : undefined;
  };

  const canQueue = () =>
    Boolean(
      options.onReady &&
        scan() &&
        planning() &&
        !plan() &&
        !scope() &&
        requestedKey === key() &&
        options.canPlan() &&
        canQueueNewFiles(options.draft()),
    );
  const queued = () => !!queuedId() && queuedId() === scan()?.scan_id;
  function queueNewFiles() {
    if (canQueue()) setQueuedId(scan()!.scan_id);
  }

  function recordSelection(chosen: ReadonlySet<string>) {
    const reviewed = plan();
    if (!reviewed || !current()) return;
    setPrevious(
      rememberSelection(reviewed.items, lastSource, chosen, options.includeLikely(), previous()),
    );
  }

  function invalidate(remember = true) {
    generation++;
    clearTimeout(timer);
    endScan(true);
    setReviewNotice('');
    if (!remember) setPrevious(undefined);
    requestedKey = '';
    setReviewedKey('');
    setPlan(undefined);
    setPlanning(false);
  }

  function reset(remember = false) {
    followRules = false;
    invalidate(remember);
  }

  async function generatePlan(event?: SubmitEvent) {
    event?.preventDefault();
    if (!options.canPlan() || options.executing() || (planning() && requestedKey === key())) return;
    const { source, target, rules, backup, deduplicate } = options.draft();
    if (!target) return;
    invalidate();
    const token = generation;
    const snapshot = key();
    requestedKey = snapshot;
    const fresh = () => generation === token && key() === snapshot;
    const scanId = newScanId();
    followRules = true;
    lastSource = source.trim();
    setPlanning(true);
    options.onStart();
    setScan({ scan_id: scanId, status: 'idle', progress: null });
    if (options.scans) stopObserving = observeScan(scanId, options.scans, setScan);
    try {
      const next = await options.execute({
        source: lastSource,
        scan_id: scanId,
        ...(isRemoteLibrary(target)
          ? { ...reviewedLocation(target), expected_storage_id: target.storage_id }
          : { destination: target.root }),
        ...(backup?.trim() ? { backup_destination: backup.trim() } : {}),
        rules,
        deduplicate,
      });
      if (!fresh()) return;
      const selected = selectionForPlan(next, lastSource, previous());
      const requested = queued();
      const eligible = requested && canQueue() && readyForNewFiles(options.draft(), next, selected);
      // Commit the review and consume the one-shot intent together. A queued
      // transfer must not display a transient "ready for review" notification.
      batch(() => {
        options.apply(next, target, selected);
        setReviewedKey(snapshot);
        setPlan(next);
        endScan(false);
        setPlanning(false);
        if (requested && fresh() && current() && !(eligible && options.onReady?.())) {
          setReviewNotice(
            !next.warnings.length && next.items.every((item) => item.status === 'duplicate')
              ? '没有需要导入的新文件。'
              : '自动导入已暂停，请先核对文件与提示。',
          );
        }
      });
    } catch (error) {
      if (fresh())
        batch(() => {
          endScan(false);
          setPlanning(false);
          options.onError(importProblem(error));
        });
    }
  }

  createEffect(
    on(
      key,
      () => {
        if (options.executing() || options.settled()) return;
        if (options.draft().source.trim() !== lastSource) {
          reset();
          return;
        }
        if (!followRules || current() || requestedKey === key()) return;
        invalidate();
        if (!options.canPlan()) return;
        setPlanning(true);
        timer = setTimeout(() => {
          if (followRules && !options.settled() && !options.executing() && options.canPlan())
            void generatePlan();
          else setPlanning(false);
        }, 260);
      },
      { defer: true },
    ),
  );
  onCleanup(() => {
    generation++;
    clearTimeout(timer);
    endScan(true);
  });

  return {
    plan,
    setPlan,
    current,
    planning,
    generatePlan,
    reset,
    recordSelection,
    scope,
    scan,
    queued,
    canQueue,
    queueNewFiles,
    unqueue: () => setQueuedId(''),
    reviewNotice,
  };
}
