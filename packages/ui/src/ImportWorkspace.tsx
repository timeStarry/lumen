import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, type JSX } from 'solid-js';
import { chooseDirectory, desktop, execute, listVolumes } from './api';
import {
  bytes,
  errorMessage,
  type Card,
  type CardIdentification,
  type ImportBatch,
  type ImportPlan,
  type ImportPreset,
  type ImportResult,
  type Library,
  type OrganizeRules,
  type ScanResult,
  type StorageConfig,
  type Volume,
  type WriteCapability,
  type WriteCheck,
} from './model';
import {
  readImportPreferences,
  writeImportPreferences,
} from './preferences';
import {
  availabilityPresentation,
  defaultOrganizeRules,
  displayDate,
  importTargets,
  isRemoteLibrary,
  libraryLocation,
  matchVolumeForPath,
  organizeExample,
  renamePrefixError,
  sourceKind,
  subfolderError,
} from './workspace';
import {
  companionGroupKey,
  DualBackupSection,
  ImportLiveProgress,
  ImportPostActions,
  isSelectableImportItem,
  RenameRuleSection,
} from './import/ImportExtras';
import ImportPlanView, {
  computeImportPlanStats,
  type ReviewFilter,
} from './import/ImportPlanView';
import Icon from './Icon';
import {
  Badge,
  Banner,
  Button,
  Checkbox,
  DataTable,
  Dialog,
  Drawer,
  EmptyState,
  Field,
  Group,
  IconButton,
  ListRow,
  PageHeader,
  Select,
  Spinner,
  SplitPage,
  StatusDot,
  Switch,
  TextInput,
} from './ui';
import './import/import.css';

function sameRules(a: OrganizeRules, b: OrganizeRules): boolean {
  return (
    a.date_basis === b.date_basis &&
    (a.date_layout ?? 'Y-M-D') === (b.date_layout ?? 'Y-M-D') &&
    a.type_split === b.type_split &&
    a.unknown_date === b.unknown_date &&
    (a.subfolder ?? '') === (b.subfolder ?? '') &&
    (a.rename_mode ?? 'keep') === (b.rename_mode ?? 'keep') &&
    (a.rename_prefix ?? '') === (b.rename_prefix ?? '') &&
    (a.include_videos !== false) === (b.include_videos !== false)
  );
}

export default function ImportWorkspace(props: {
  active: boolean;
  libraries: Library[];
  externalImportRequest?: { seq: number; path: string };
  onCreateLibrary: () => void;
  onImported: (library: Library, result: ImportResult) => void;
  onOpenLibrary: (library: Library) => void;
  onCull?: (library: Library, batch: ImportBatch) => void;
  /** Saved locations, used to sync a NAS target's connection and write status. */
  sources?: StorageConfig[];
  onWriteChecked?: (library: Library, check: WriteCheck) => void;
  onRetryConnection?: (library: Library) => Promise<void>;
  onReconnectSource?: (library: Library) => void;
}) {
  const initialPrefs = readImportPreferences();
  const [volumes, setVolumes] = createSignal<Volume[]>([]);
  const [showAll, setShowAllState] = createSignal(initialPrefs.showAll);
  const [volumeError, setVolumeError] = createSignal('');
  const [source, setSource] = createSignal('');
  const [targetId, setTargetIdState] = createSignal(initialPrefs.targetId);
  const [rules, setRulesState] = createSignal<OrganizeRules>(initialPrefs.rules);
  const [deduplicate, setDeduplicateState] = createSignal(initialPrefs.deduplicate);
  const [backupEnabled, setBackupEnabledState] = createSignal(initialPrefs.backupEnabled);
  const [backupPath, setBackupPathState] = createSignal(initialPrefs.backupPath);
  const [presetId, setPresetIdState] = createSignal(
    initialPrefs.defaultPresetMode !== 'last'
      ? initialPrefs.defaultPresetMode
      : initialPrefs.presetId,
  );
  const [defaultPresetMode, setDefaultPresetModeState] = createSignal<'last' | string>(
    initialPrefs.defaultPresetMode,
  );
  const [advancedOpen, setAdvancedOpen] = createSignal(false);
  const [selectedSources, setSelectedSources] = createSignal<Set<string>>(new Set());
  const [cards, setCards] = createSignal<Card[]>([]);
  const [presets, setPresets] = createSignal<ImportPreset[]>([]);
  const [presetName, setPresetName] = createSignal('');
  const [savingPreset, setSavingPreset] = createSignal(false);
  const [identified, setIdentified] = createSignal<CardIdentification>();
  const [cardName, setCardName] = createSignal('');
  const [bindId, setBindId] = createSignal('');
  const [plan, setPlan] = createSignal<ImportPlan>();
  const [plannedTarget, setPlannedTarget] = createSignal<Library>();
  const [result, setResult] = createSignal<ImportResult>();
  const [history, setHistory] = createSignal<ImportResult[]>([]);
  const [planning, setPlanning] = createSignal(false);
  const [executing, setExecuting] = createSignal(false);
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [scanMessage, setScanMessage] = createSignal('');
  const [checkingTargetIds, setCheckingTargetIds] = createSignal<ReadonlySet<string>>(new Set());
  const [targetWriteCapabilities, setTargetWriteCapabilities] = createSignal<
    Record<string, WriteCapability>
  >({});
  const [targetWriteErrors, setTargetWriteErrors] = createSignal<Record<string, string>>({});
  const [filter, setFilter] = createSignal<ReviewFilter>('all');
  const [includeLikely, setIncludeLikely] = createSignal(false);
  const [historyOpen, setHistoryOpen] = createSignal(false);

  const autoCheckedKeys = new Set<string>();
  let initialized = false;
  let planRequestSeq = 0;
  let replanTimer: ReturnType<typeof setTimeout> | undefined;
  let appliedLockedPreset = false;
  let lastExternalImportSeq = 0;
  let autoPlanPendingSource = '';

  const setShowAll = (next: boolean) => {
    setShowAllState(next);
    writeImportPreferences({ showAll: next });
  };
  const setTargetId = (next: string) => {
    setTargetIdState(next);
    writeImportPreferences({ targetId: next });
  };
  const updateRules = (patch: Partial<OrganizeRules>) => {
    const next = { ...rules(), ...patch };
    setRulesState(next);
    writeImportPreferences({ rules: next });
  };
  const setDeduplicate = (next: boolean) => {
    setDeduplicateState(next);
    writeImportPreferences({ deduplicate: next });
  };
  const setBackupEnabled = (next: boolean) => {
    setBackupEnabledState(next);
    writeImportPreferences({ backupEnabled: next });
  };
  const setBackupPath = (next: string) => {
    setBackupPathState(next);
    writeImportPreferences({ backupPath: next });
  };
  const setPresetId = (next: string) => {
    setPresetIdState(next);
    writeImportPreferences({ presetId: next });
  };
  const setDefaultPresetMode = (next: 'last' | string) => {
    setDefaultPresetModeState(next);
    writeImportPreferences({ defaultPresetMode: next });
  };

  const targets = () => importTargets(props.libraries);
  const selectedTarget = () => targets().find((library) => library.id === targetId());
  const selectedVolume = () => volumes().find((volume) => volume.path === source());
  const shownVolumes = () => volumes().filter((volume) => showAll() || volume.removable);
  const locationOf = (library?: Library) =>
    props.sources?.find((item) => item.id === library?.storage_id);
  const knownCard = () => {
    const value = identified();
    return value?.status === 'known' ? value.card : undefined;
  };
  const candidates = () => {
    const value = identified();
    return value && value.status !== 'known' ? value.candidates : [];
  };
  const activePreset = () => presets().find((item) => item.id === presetId());
  const presetModified = () => {
    const preset = activePreset();
    if (!preset) return false;
    const presetRules = { ...defaultOrganizeRules(), ...preset.rules };
    return (
      !sameRules(rules(), presetRules) ||
      deduplicate() !== preset.deduplicate ||
      (targets().some((l) => l.id === preset.library_id) && targetId() !== preset.library_id)
    );
  };
  const historyJobs = () => history().filter((job) => job.id !== result()?.id);

  function applyPreset(id: string) {
    setPresetId(id);
    const preset = presets().find((item) => item.id === id);
    if (!preset) return;
    const merged = { ...defaultOrganizeRules(), ...preset.rules };
    setRulesState(merged);
    setDeduplicateState(preset.deduplicate);
    const validTarget = targets().some((library) => library.id === preset.library_id)
      ? preset.library_id
      : targetId();
    if (validTarget !== targetId()) setTargetIdState(validTarget);
    writeImportPreferences({
      presetId: id,
      rules: merged,
      deduplicate: preset.deduplicate,
      targetId: validTarget,
    });
  }

  async function refreshCards() {
    if (!desktop) return;
    try {
      const [cardList, presetList] = await Promise.all([
        execute<Card[]>('card.list'),
        execute<ImportPreset[]>('preset.list'),
      ]);
      setCards(cardList);
      setPresets(presetList);
      const locked = defaultPresetMode();
      if (locked !== 'last' && !appliedLockedPreset && !knownCard()?.default_preset_id) {
        if (presetList.some((p) => p.id === locked)) {
          appliedLockedPreset = true;
          applyPreset(locked);
        } else {
          setDefaultPresetMode('last');
        }
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  async function identify(volume: Volume) {
    setSource(volume.path);
    setIdentified(undefined);
    setBindId('');
    setResult(undefined);
    if (desktop && volume.removable) {
      try {
        const value = await execute<CardIdentification>('card.identify', {
          mount_path: volume.path,
          volume_label: volume.name || null,
        });
        setIdentified(value);
        if (value.status === 'known') {
          if (value.card.default_preset_id) applyPreset(value.card.default_preset_id);
        } else {
          setCardName(volume.name || '存储卡');
          setBindId(value.candidates[0]?.id || '');
        }
      } catch (e) {
        setError(errorMessage(e));
      }
    }
    if (canPlanPath(volume.path)) {
      void generatePlan();
    }
  }

  async function registerCard(bind: boolean) {
    const volume = volumes().find((item) => item.path === source());
    if (!volume) return;
    setBusy(bind ? '正在绑定存储卡…' : '正在登记存储卡…');
    setError('');
    try {
      const card = await execute<Card>(bind ? 'card.bind' : 'card.register', {
        mount_path: volume.path,
        volume_label: volume.name || null,
        ...(bind ? { card_id: bindId() } : { name: cardName().trim() }),
      });
      setIdentified({ status: 'known', card });
      if (card.default_preset_id) applyPreset(card.default_preset_id);
      await refreshCards();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy('');
    }
  }

  async function savePreset() {
    const name = presetName().trim();
    if (!name || !targetId()) return;
    setBusy('正在保存导入方案…');
    try {
      const existing = presets().find((item) => item.name === name);
      const saved = await execute<ImportPreset>('preset.save', {
        id: existing?.id,
        name,
        library_id: targetId(),
        rules: rules(),
        deduplicate: deduplicate(),
      });
      await refreshCards();
      setPresetId(saved.id);
      setPresetName('');
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy('');
    }
  }

  async function setCardDefault() {
    const card = knownCard();
    if (!card) return;
    try {
      const updated = await execute<Card>('card.update', {
        id: card.id,
        default_preset_id: presetId() || null,
      });
      setIdentified({ status: 'known', card: updated });
      await refreshCards();
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  createEffect(() => {
    const available = targets();
    if (!available.some((l) => l.id === targetId())) {
      const fallback = available[0]?.id || '';
      setTargetIdState(fallback);
    }
  });

  createEffect(() => {
    const currentSource = source();
    const currentTarget = targetId();
    if (
      autoPlanPendingSource &&
      currentTarget &&
      currentSource === autoPlanPendingSource &&
      canPlanPath(currentSource) &&
      !plan() &&
      !planning() &&
      !executing()
    ) {
      autoPlanPendingSource = '';
      void generatePlan();
    }
  });

  createEffect(
    on(
      () => props.externalImportRequest,
      (req) => {
        if (!req || !req.path.trim() || req.seq <= lastExternalImportSeq) return;
        lastExternalImportSeq = req.seq;
        if (executing()) {
          setScanMessage('当前导入任务正在执行，完成后可在左侧选择新接入的存储卡。');
          return;
        }
        void applyExternalImport(req.path.trim());
      },
    ),
  );

  async function applyExternalImport(incomingPath: string) {
    const needInit = !initialized;
    if (needInit) {
      initialized = true;
      void refreshHistory();
    }
    const [freshVolumes] = await Promise.all([
      refreshVolumes(),
      needInit ? refreshCards() : Promise.resolve(),
    ]);
    const matched = matchVolumeForPath(freshVolumes, incomingPath);
    if (matched) {
      if (!matched.removable && !showAll()) setShowAll(true);
      autoPlanPendingSource = matched.path;
      await identify(matched);
      return;
    }
    setSource(incomingPath);
    setIdentified(undefined);
    setBindId('');
    setResult(undefined);
    setPlan(undefined);
    setError('');
    autoPlanPendingSource = incomingPath;
    if (canPlanPath(incomingPath)) {
      void generatePlan();
    }
  }

  // Auto-reset completed settlement screen whenever the user leaves Import (while idle),
  // and refresh removable volumes whenever entering Import.
  createEffect(
    on(
      () => props.active,
      (active, prevActive) => {
        if (!active) {
          if (prevActive && !executing() && result()) {
            setResult(undefined);
            setScanMessage('');
          }
          return;
        }
        void refreshVolumes();
        if (!initialized) {
          initialized = true;
          void refreshHistory();
          void refreshCards();
        }
      },
    ),
  );

  onCleanup(() => {
    if (replanTimer) clearTimeout(replanTimer);
  });

  async function refreshVolumes(): Promise<Volume[]> {
    if (!desktop) return [];
    setVolumeError('');
    try {
      const next = await listVolumes();
      setVolumes(next);
      return next;
    } catch (e) {
      setVolumeError(errorMessage(e));
      return volumes();
    }
  }

  async function refreshHistory() {
    if (!desktop) return;
    try {
      setHistory(await execute<ImportResult[]>('import.history'));
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  async function chooseSource() {
    try {
      const path = await chooseDirectory('选择 SD 卡、DCIM 或来源文件夹', source().trim() || undefined);
      if (path) {
        setSource(path);
        setIdentified(undefined);
        setResult(undefined);
        if (canPlanPath(path)) void generatePlan();
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  function canPlanPath(pathValue: string): boolean {
    return (
      !executing() &&
      desktop &&
      !!targetId() &&
      !!pathValue.trim() &&
      !subfolderError(rules().subfolder) &&
      !renamePrefixError(rules().rename_prefix) &&
      (!backupEnabled() || !!backupPath().trim())
    );
  }

  const canPlan = () => canPlanPath(source());

  async function generatePlan(event?: SubmitEvent) {
    event?.preventDefault();
    const target = targets().find((l) => l.id === targetId());
    const src = source().trim();
    if (!target || !src || executing()) return;
    autoPlanPendingSource = '';
    if (replanTimer) {
      clearTimeout(replanTimer);
      replanTimer = undefined;
    }
    const seq = ++planRequestSeq;
    setPlanning(true);
    setBusy('正在扫描来源并核对内容…');
    setError('');
    setResult(undefined);
    setScanMessage('');
    try {
      const next = await execute<ImportPlan>('import.plan', {
        source: src,
        ...(isRemoteLibrary(target) ? { library_id: target.id } : { destination: target.root }),
        ...(backupEnabled() && backupPath().trim()
          ? { backup_destination: backupPath().trim() }
          : {}),
        rules: rules(),
        deduplicate: deduplicate(),
      });
      if (seq !== planRequestSeq) return;
      setIncludeLikely(false);
      setFilter('all');
      setSelectedSources(
        new Set(next.items.filter((item) => item.status === 'pending').map((item) => item.source)),
      );
      const liveTarget = targets().find((l) => l.id === target.id) || target;
      setPlannedTarget({ ...liveTarget });
      const verified = targetWriteCapabilities()[target.id];
      setPlan(
        next.write_capability === 'unverified' && verified === 'verified'
          ? { ...next, write_capability: 'verified' }
          : next,
      );
    } catch (e) {
      if (seq === planRequestSeq) setError(errorMessage(e));
    } finally {
      if (seq === planRequestSeq) {
        setPlanning(false);
        setBusy('');
      }
    }
  }

  // Live-refresh the existing plan whenever rules, target, deduplicate, or backup config changes.
  createEffect(
    on(
      () => [
        targetId(),
        deduplicate(),
        backupEnabled(),
        backupPath(),
        JSON.stringify(rules()),
      ],
      () => {
        if (!plan() || result() || executing()) return;
        if (!canPlan()) return;
        if (replanTimer) clearTimeout(replanTimer);
        replanTimer = setTimeout(() => {
          replanTimer = undefined;
          if (!executing() && !result() && canPlan()) void generatePlan();
        }, 260);
      },
      { defer: true },
    ),
  );

  async function runImport() {
    if (!plan() || !plannedTarget() || !canRun()) return;
    setExecuting(true);
    setBusy('正在复制并校验…');
    setError('');
    try {
      const selectable = (plan()!.items || []).filter((item) =>
        isSelectableImportItem(item, includeLikely()),
      );
      const subset =
        selectedSources().size < selectable.length ? [...selectedSources()] : undefined;
      const completed = await execute<ImportResult>('import.execute', {
        plan_id: plan()!.id,
        library_id: plannedTarget()!.id,
        ...(knownCard() ? { card_id: knownCard()!.id } : {}),
        ...(includeLikely() ? { include_likely_duplicates: true } : {}),
        ...(subset ? { selected_sources: subset } : {}),
      });
      if (completed.batch_error) setError(`导入批次未记录：${completed.batch_error}`);
      setResult(completed);
      if (
        completed.status === 'completed' ||
        completed.status === 'partial' ||
        (completed.status === 'cancelled' && completed.copied > 0)
      ) {
        setBusy('正在更新目标图片库索引…');
        try {
          if (completed.indexing_error) throw new Error(completed.indexing_error);
          const scan =
            completed.indexing ||
            (await execute<ScanResult>('library.scan', {
              library_id: plannedTarget()!.id,
            }));
          setScanMessage(
            `图片库已更新${scan.errors.length ? `，${scan.errors.length} 项异常` : ''}。`,
          );
          if (scan.errors.length)
            setError(
              scan.errors
                .slice(0, 3)
                .map((item) => `${item.path}：${item.message}`)
                .join('\n'),
            );
        } catch (e) {
          setError(`导入已结束，图片库更新未完成：${errorMessage(e)}`);
        }
        props.onImported(plannedTarget()!, completed);
      }
      await refreshHistory();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setExecuting(false);
      setBusy('');
    }
  }

  function resetForAnotherSource() {
    planRequestSeq++;
    if (replanTimer) {
      clearTimeout(replanTimer);
      replanTimer = undefined;
    }
    setFilter('all');
    setPlan(undefined);
    setResult(undefined);
    setSource('');
    setIdentified(undefined);
    setError('');
    setScanMessage('');
  }

  const statusName = (status: string) =>
    (
      ({
        pending: '待复制',
        duplicate: '重复跳过',
        likely_duplicate: '疑似重复',
        skipped: '未勾选跳过',
        copied: '已复制',
        failed: '失败',
        completed: '已完成',
        partial: '部分完成',
        cancelled: '已取消',
        interrupted: '已中断',
      }) as Record<string, string>
    )[status] || status;

  const sourceLabel = () => {
    if (knownCard()) return knownCard()!.name;
    const volume = selectedVolume();
    if (volume) return volume.name || volume.path;
    const path = source().trim();
    return path ? path.split(/[\\/]/).filter(Boolean).pop() || path : '';
  };

  const basisName = (basis: OrganizeRules['date_basis']) =>
    ({ capture: '按拍摄日期', import: '按导入日期', preserve: '保留卡内目录', none: '不分日期' })[
      basis
    ];

  const ruleSummaryText = () => {
    const r = rules();
    const parts = [basisName(r.date_basis)];
    if (r.date_basis === 'capture' || r.date_basis === 'import') {
      parts.push(r.date_layout ?? 'Y-M-D');
    }
    if (r.type_split === 'by_kind') parts.push('按类型分目录');
    if ((r.rename_mode ?? 'keep') !== 'keep') parts.push('自动重命名');
    if (r.subfolder?.trim()) parts.push(r.subfolder.trim());
    return parts.join(' · ');
  };

  const planStats = createMemo(() =>
    computeImportPlanStats(plan()?.items || [], selectedSources(), includeLikely()),
  );

  const folders = () => {
    const groups = new Map<string, number>();
    for (const item of plan()?.items || []) {
      if (item.status !== 'pending') continue;
      const folder = item.relative_path.includes('/')
        ? item.relative_path.slice(0, item.relative_path.lastIndexOf('/'))
        : '（根目录）';
      groups.set(folder, (groups.get(folder) || 0) + 1);
    }
    return [...groups.entries()].sort((a, b) => b[1] - a[1]);
  };

  const isCheckingTarget = (library?: Library) =>
    !!library && checkingTargetIds().has(library.id);

  const writeStatus = (library?: Library): WriteCapability | undefined => {
    if (!library || !isRemoteLibrary(library)) return undefined;
    return (
      targetWriteCapabilities()[library.id] ??
      library.write_capability ??
      locationOf(library)?.write_capability ??
      'unverified'
    );
  };

  async function recheckTarget(library: Library, manual = false) {
    if (!desktop || !isRemoteLibrary(library) || !library.storage_id) return;
    if (checkingTargetIds().has(library.id)) return;
    setCheckingTargetIds((previous) => {
      const next = new Set(previous);
      next.add(library.id);
      return next;
    });
    if (manual) {
      setTargetWriteErrors((previous) => {
        const next = { ...previous };
        delete next[library.id];
        return next;
      });
    }
    try {
      if (
        props.onRetryConnection &&
        (manual || !library.availability || library.availability === 'unchecked')
      ) {
        await props.onRetryConnection(library);
      }
      const check = await execute<WriteCheck>('storage.write_check', {
        id: library.storage_id,
        library_id: library.id,
      });
      setTargetWriteCapabilities((previous) => ({
        ...previous,
        [library.id]: check.write_capability,
      }));
      setTargetWriteErrors((previous) => {
        const next = { ...previous };
        if (check.write_capability === 'verified') delete next[library.id];
        else if (check.error) next[library.id] = check.error;
        else next[library.id] = '目标网络位置当前无法安全写入，请检查共享目录读写权限。';
        return next;
      });
      setPlan((current) =>
        current && (current.library_id === library.id || plannedTarget()?.id === library.id)
          ? { ...current, write_capability: check.write_capability }
          : current,
      );
      props.onWriteChecked?.(library, check);
    } catch (e) {
      setTargetWriteErrors((previous) => ({
        ...previous,
        [library.id]: errorMessage(e),
      }));
    } finally {
      setCheckingTargetIds((previous) => {
        const next = new Set(previous);
        next.delete(library.id);
        return next;
      });
    }
  }

  createEffect(() => {
    if (!props.active || !desktop) return;
    const candidate =
      (plan()
        ? targets().find((l) => l.id === plannedTarget()?.id) || plannedTarget()
        : undefined) || selectedTarget();
    if (!candidate || !isRemoteLibrary(candidate) || !candidate.storage_id) return;
    const current = writeStatus(candidate);
    if (current && current !== 'unverified') return;
    const availability = candidate.availability || 'unchecked';
    if (availability === 'auth_required' || availability === 'trust_required') return;
    const key = `${candidate.id}:${availability}`;
    if (autoCheckedKeys.has(key)) return;
    autoCheckedKeys.add(key);
    void recheckTarget(candidate, false);
  });

  const livePlannedTarget = () =>
    targets().find((l) => l.id === plannedTarget()?.id) || plannedTarget() || selectedTarget();

  const writeBlocked = () => {
    const cap = plan()?.write_capability ?? writeStatus(livePlannedTarget());
    return !!cap && cap !== 'verified';
  };

  const canRun = () =>
    !busy() &&
    !planning() &&
    !executing() &&
    !!plan() &&
    selectedSources().size > 0 &&
    !writeBlocked();

  function toggleSourceItem(sourcePath: string, checked: boolean) {
    const group = companionGroupKey(sourcePath);
    const next = new Set(selectedSources());
    for (const item of plan()?.items || []) {
      if (!isSelectableImportItem(item, includeLikely())) continue;
      if (companionGroupKey(item.source) !== group) continue;
      if (checked) next.add(item.source);
      else next.delete(item.source);
    }
    setSelectedSources(next);
  }

  function updateIncludeLikely(checked: boolean) {
    setIncludeLikely(checked);
    const next = new Set(selectedSources());
    for (const item of plan()?.items || []) {
      if (item.status !== 'likely_duplicate') continue;
      if (checked) next.add(item.source);
      else next.delete(item.source);
    }
    setSelectedSources(next);
  }

  const removableVolumePath = () => {
    const raw = (plan()?.source || source()).trim();
    if (!raw) return undefined;
    return volumes().find(
      (v) => v.removable && (raw === v.path || raw.startsWith(`${v.path}/`)),
    )?.path;
  };

  const dateLayouts: { value: NonNullable<OrganizeRules['date_layout']>; label: string }[] = [
    { value: 'Y-M-D', label: '2026-10-22' },
    { value: 'Y/Y-M-D', label: '2026 / 2026-10-22' },
    { value: 'Y/M/Y-M-D', label: '2026 / 10 / 2026-10-22' },
    { value: 'Y/M/D', label: '2026 / 10 / 22' },
  ];

  const Example = () => (
    <code class="organize-example import-example">
      <For each={organizeExample(rules()).split('/')}>
        {(part, index) => (
          <>
            <Show when={index() > 0}>
              <i>/</i>
            </Show>
            <b classList={{ file: index() === organizeExample(rules()).split('/').length - 1 }}>
              {part}
            </b>
          </>
        )}
      </For>
    </code>
  );

  const Summary = (summaryProps: { rows: [string, JSX.Element][] }) => (
    <dl class="import-summary">
      <For each={summaryProps.rows}>
        {([label, value]) => (
          <div>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        )}
      </For>
    </dl>
  );

  return (
    <section class="import-workspace" aria-label="导入工作区">
      <PageHeader
        title="导入"
        actions={
          <Button variant="ghost" icon="history" onClick={() => setHistoryOpen(true)}>
            历史
          </Button>
        }
      />
      <Show when={!desktop || error()}>
        <div class="import-banners">
          <Show when={!desktop}>
            <Banner
              tone="info"
              message="存储卡与持久导入任务需要桌面版。"
              detail="浏览器演示只支持选择单独图片进行查看。"
            />
          </Show>
          <Show when={error()}>
            <Banner tone="error" message={error()} onClose={() => setError('')} />
          </Show>
        </div>
      </Show>

      <Show when={!result()}>
        <SplitPage
          class="import-workbench"
          asideLabel="导入设置与操作"
          asideWidth={380}
          asideMinWidth={320}
          asideMaxWidth={540}
          asideStorageKey="nebulume.import.aside-width"
          main={
            <div class="import-workbench-main">
              <form class="import-source-panel" onSubmit={generatePlan} aria-busy={planning()}>
                <Group
                  title="从哪里导入"
                  action={
                    <>
                      <Button
                        size="sm"
                        variant="ghost"
                        icon="folder-open"
                        onClick={chooseSource}
                        disabled={executing() || !desktop}
                      >
                        其他文件夹…
                      </Button>
                      <IconButton
                        size="sm"
                        icon="refresh"
                        label="刷新设备"
                        disabled={executing() || !desktop}
                        onClick={() => {
                          void refreshVolumes();
                          void refreshHistory();
                        }}
                      />
                    </>
                  }
                  plain
                >
                  <div class="import-sources">
                    <For each={shownVolumes()}>
                      {(volume) => (
                        <button
                          type="button"
                          class="import-source source-tile"
                          aria-pressed={source() === volume.path}
                          onClick={() => void identify(volume)}
                          disabled={executing()}
                        >
                          <span class="import-source-top">
                            <Icon name={volume.removable ? 'sd' : 'device-laptop'} size={20} />
                            <b>{volume.name || volume.path}</b>
                            <Show when={source() === volume.path}>
                              <Icon name="check" size={16} />
                            </Show>
                          </span>
                          <span class="import-source-meta">
                            {volume.available_bytes != null
                              ? `${bytes(volume.available_bytes)} 可用`
                              : volume.removable
                                ? '可移动卷'
                                : volume.kind}
                          </span>
                        </button>
                      )}
                    </For>
                  </div>
                  <Show when={volumeError()}>
                    <p class="import-note">设备检测未完成：{volumeError()}。仍可手动选择文件夹。</p>
                  </Show>
                  <Show when={!shownVolumes().length && desktop}>
                    <p class="import-note">未检测到存储卡。插卡后点刷新，或选择其他文件夹。</p>
                  </Show>
                  <div class="nl-list import-source-rows">
                    <ListRow
                      title="来源路径"
                      labelFor="import-source-path"
                      control={
                        <div class="import-inline-controls">
                          <TextInput
                            id="import-source-path"
                            size="sm"
                            wrapClass="import-path-input"
                            value={source()}
                            onInput={(e) => {
                              setSource(e.currentTarget.value);
                              setIdentified(undefined);
                              if (!e.currentTarget.value.trim()) setPlan(undefined);
                            }}
                            placeholder="/Volumes/NIKON 或 E:\"
                            required
                            disabled={executing()}
                          />
                          <Button
                            type="submit"
                            size="sm"
                            variant="ghost"
                            disabled={!canPlan() || planning()}
                            busy={planning()}
                          >
                            {plan() ? '重新扫描' : '扫描来源'}
                          </Button>
                        </div>
                      }
                    />
                    <ListRow
                      title="显示所有卷"
                      description="包括内置硬盘与网络卷"
                      control={
                        <Switch
                          label="显示所有卷"
                          checked={showAll()}
                          onChange={setShowAll}
                          disabled={executing()}
                        />
                      }
                    />
                  </div>
                  <Show when={identified()}>
                    <div
                      class="nl-list card-identity"
                      classList={{ known: !!knownCard() }}
                      role="status"
                    >
                      <Show
                        when={knownCard()}
                        fallback={
                          <>
                            <ListRow
                              leading="sd"
                              title="未登记的存储卡"
                              description="登记后会在卡根目录写入很小的识别文件 .nebulume/volume.json，用来记住名称和默认方案。照片不会被改动。"
                            />
                            <ListRow
                              title="卡名称"
                              labelFor="import-card-name"
                              control={
                                <div class="import-inline-controls">
                                  <TextInput
                                    id="import-card-name"
                                    size="sm"
                                    value={cardName()}
                                    onInput={(e) => setCardName(e.currentTarget.value)}
                                    disabled={executing()}
                                  />
                                  <Button
                                    size="sm"
                                    disabled={executing() || !cardName().trim()}
                                    onClick={() => void registerCard(false)}
                                  >
                                    登记这张卡
                                  </Button>
                                </div>
                              }
                            />
                            <Show when={cards().length}>
                              <ListRow
                                title={
                                  candidates().length ? '可能是已登记的卡' : '或绑定到已有记录'
                                }
                                description={
                                  candidates().length ? '格式化会丢失识别文件' : undefined
                                }
                                control={
                                  <div class="import-inline-controls">
                                    <Select
                                      size="sm"
                                      aria-label="绑定到已登记的卡"
                                      value={bindId()}
                                      onChange={setBindId}
                                      disabled={executing()}
                                      options={[
                                        { value: '', label: '选择已登记的卡' },
                                        ...cards().map((card) => ({
                                          value: card.id,
                                          label: `${card.name}${candidates().some((item) => item.id === card.id) ? '（可能匹配）' : ''}`,
                                        })),
                                      ]}
                                    />
                                    <Button
                                      size="sm"
                                      disabled={executing() || !bindId()}
                                      onClick={() => void registerCard(true)}
                                    >
                                      绑定到此记录
                                    </Button>
                                  </div>
                                }
                              />
                            </Show>
                          </>
                        }
                      >
                        {(card) => (
                          <ListRow
                            leading="sd"
                            title={card().name}
                            description={
                              <>
                                {card().last_import_at
                                  ? `上次导入 ${displayDate(card().last_import_at!)}`
                                  : '尚未从这张卡导入'}
                                <Show when={card().default_preset_id}>
                                  {' · 默认方案 '}
                                  {presets().find((item) => item.id === card().default_preset_id)
                                    ?.name || ''}
                                </Show>
                              </>
                            }
                          />
                        )}
                      </Show>
                    </div>
                  </Show>
                </Group>
              </form>

              <Show when={planning() && !plan()}>
                <div class="import-scanning-state" role="status">
                  <Spinner />
                  <span>正在扫描来源并统计待导入照片与重复项…</span>
                </div>
              </Show>

              <Show
                when={plan()}
                fallback={
                  <Show when={!planning()}>
                    <EmptyState
                      icon="sd"
                      title="选择存储卡或文件夹以预览待导入内容"
                      description="选择上方设备或任意目录后，系统会自动分析拍摄日期、RAW / JPEG / 视频分布与去重状态，确认无误后一键导入。"
                    />
                  </Show>
                }
              >
                {(currentPlan) => (
                  <ImportPlanView
                    plan={currentPlan()}
                    filter={filter()}
                    includeLikely={includeLikely()}
                    selectedSources={selectedSources()}
                    disabled={executing() || planning()}
                    statusName={statusName}
                    onFilterChange={setFilter}
                    onSelectedChange={setSelectedSources}
                    onToggleItem={toggleSourceItem}
                  />
                )}
              </Show>
            </div>
          }
          aside={
            <div class="import-rail">
              <div class="import-rail-section">
                <h3 class="import-aside-title">导入到</h3>
                <Show
                  when={targets().length}
                  fallback={
                    <Button size="sm" onClick={props.onCreateLibrary}>
                      新建图片库
                    </Button>
                  }
                >
                  <Select
                    id="import-target"
                    size="sm"
                    aria-label="目标图片库"
                    value={targetId()}
                    onChange={setTargetId}
                    required
                    disabled={executing()}
                    options={[
                      { value: '', label: '选择图片库', disabled: true },
                      ...targets().map((library) => ({
                        value: library.id,
                        label: `${library.name} — ${libraryLocation(library)}`,
                      })),
                    ]}
                  />
                </Show>
                <Show when={selectedTarget()}>
                  {(library) => {
                    const state = () => availabilityPresentation(library());
                    const checking = () => isCheckingTarget(library());
                    const capability = () => writeStatus(library());
                    const probeError = () => targetWriteErrors()[library().id];
                    return (
                      <div class="import-target-status">
                        <StatusDot
                          showLabel
                          state={
                            library().availability === 'online'
                              ? 'ok'
                              : state().usable
                                ? 'off'
                                : 'bad'
                          }
                          label={`${sourceKind(library().source_kind)} · ${state().label}`}
                        />
                        <Show when={isRemoteLibrary(library())}>
                          <Show
                            when={!checking()}
                            fallback={
                              <Badge tone="neutral">
                                <Spinner size="sm" />
                                检测写入…
                              </Badge>
                            }
                          >
                            <Badge
                              tone={
                                capability() === 'verified'
                                  ? 'pick'
                                  : capability() === 'unsupported'
                                    ? 'reject'
                                    : probeError() || !state().usable
                                      ? 'warn'
                                      : 'neutral'
                              }
                            >
                              {capability() === 'verified'
                                ? '可写入'
                                : capability() === 'unsupported'
                                  ? '不可写入'
                                  : probeError() || !state().usable
                                    ? '暂不可写'
                                    : '自动检测'}
                            </Badge>
                          </Show>
                          <Show
                            when={
                              state().action?.kind === 'reconnect' && props.onReconnectSource
                            }
                          >
                            <Button
                              size="sm"
                              onClick={() => props.onReconnectSource!(library())}
                              disabled={executing()}
                            >
                              {state().action!.label}
                            </Button>
                          </Show>
                          <IconButton
                            icon="refresh"
                            size="xs"
                            label="刷新连接与写入状态"
                            title="重新检测连接与写入状态"
                            disabled={checking() || executing()}
                            onClick={() => void recheckTarget(library(), true)}
                          />
                        </Show>
                      </div>
                    );
                  }}
                </Show>
              </div>

              <div class="import-rail-section">
                <div class="import-rail-head">
                  <h3 class="import-aside-title">导入方案</h3>
                  <Show when={presetModified() && activePreset()}>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={executing()}
                      onClick={() => applyPreset(activePreset()!.id)}
                    >
                      还原方案
                    </Button>
                  </Show>
                </div>
                <Select
                  size="sm"
                  aria-label="导入方案"
                  value={presetId()}
                  disabled={executing()}
                  onChange={(value) => {
                    if (value === '__save') {
                      setPresetName('');
                      setSavingPreset(true);
                    } else if (value === '__card') void setCardDefault();
                    else if (value) applyPreset(value);
                    else setPresetId('');
                  }}
                  options={[
                    { value: '', label: '手动设置' },
                    ...presets().map((preset) => ({ value: preset.id, label: preset.name })),
                    { value: '__save', label: '另存为方案…' },
                    ...(knownCard() && knownCard()!.default_preset_id !== (presetId() || null)
                      ? [
                          {
                            value: '__card',
                            label: presetId() ? '设为这张卡的默认方案' : '清除这张卡的默认方案',
                          },
                        ]
                      : []),
                  ]}
                />
                <Show when={presets().length > 0}>
                  <div class="import-preset-policy">
                    <span class="import-note">打开导入时默认</span>
                    <Select
                      size="sm"
                      aria-label="打开导入时的默认方案"
                      value={defaultPresetMode()}
                      disabled={executing()}
                      onChange={(value) => {
                        setDefaultPresetMode(value);
                        if (value !== 'last') applyPreset(value);
                      }}
                      options={[
                        { value: 'last', label: '跟随上次使用（推荐）' },
                        ...presets().map((preset) => ({
                          value: preset.id,
                          label: `锁定：${preset.name}`,
                        })),
                      ]}
                    />
                  </div>
                </Show>
              </div>

              <div class="nl-list import-rail-list">
                <ListRow
                  title="跳过库中已有照片"
                  description="按文件内容判重，同名异内容另存"
                  control={
                    <Switch
                      label="跳过图片库里已有的照片"
                      checked={deduplicate()}
                      onChange={setDeduplicate}
                      disabled={executing()}
                    />
                  }
                />
                <ListRow
                  title="包含视频文件"
                  description="MP4 / MOV / MTS 等片段"
                  control={
                    <Switch
                      label="包含视频文件"
                      checked={rules().include_videos !== false}
                      onChange={(on) => updateRules({ include_videos: on })}
                      disabled={executing()}
                    />
                  }
                />
                <DualBackupSection
                  enabled={backupEnabled()}
                  path={backupPath()}
                  disabled={executing()}
                  stacked
                  onToggle={setBackupEnabled}
                  onPathChange={setBackupPath}
                />
              </div>

              <div class="import-rail-section">
                <div class="import-rail-head">
                  <h3 class="import-aside-title">整理规则</h3>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-expanded={advancedOpen()}
                    onClick={() => setAdvancedOpen((v) => !v)}
                  >
                    {advancedOpen() ? '收起高级规则' : '高级整理规则'}
                  </Button>
                </div>
                <p class="import-note">{ruleSummaryText()}</p>
                <div class="import-preview">
                  <Example />
                  <small>
                    {(rules().rename_mode ?? 'keep') === 'keep'
                      ? '保留相机原文件名，原卡文件只读不动。'
                      : '同组 RAW + JPEG + XMP 自动保持同号主文件名。'}
                  </small>
                </div>
                <Show when={advancedOpen()}>
                  <div class="nl-list import-advanced-panel" aria-label="高级整理规则">
                    <div class="import-stacked-row">
                      <Field label="分类依据">
                        {(id) => (
                          <Select
                            id={id}
                            size="sm"
                            aria-label="分类依据"
                            value={rules().date_basis}
                            disabled={executing()}
                            onChange={(value) =>
                              updateRules({ date_basis: value as OrganizeRules['date_basis'] })
                            }
                            options={[
                              { value: 'capture', label: '按拍摄日期（EXIF 拍摄时间）' },
                              { value: 'import', label: '按导入日期' },
                              { value: 'preserve', label: '保留卡内原目录结构' },
                              { value: 'none', label: '不分日期（全部平铺）' },
                            ]}
                          />
                        )}
                      </Field>
                    </div>
                    <Show when={rules().date_basis === 'capture' || rules().date_basis === 'import'}>
                      <div class="import-stacked-row">
                        <Field
                          label="日期层级"
                          help={
                            rules().date_basis === 'import' ? '导入日在扫描来源时确定。' : undefined
                          }
                        >
                          {(id, describedBy) => (
                            <Select
                              id={id}
                              size="sm"
                              aria-label="日期层级"
                              aria-describedby={describedBy}
                              value={rules().date_layout ?? 'Y-M-D'}
                              disabled={executing()}
                              onChange={(value) =>
                                updateRules({ date_layout: value as OrganizeRules['date_layout'] })
                              }
                              options={dateLayouts}
                            />
                          )}
                        </Field>
                      </div>
                    </Show>
                    <Show when={rules().date_basis === 'capture'}>
                      <ListRow
                        title="无拍摄时间时用修改日期"
                        description="默认放进 unknown-date"
                        control={
                          <Switch
                            label="无拍摄时间时用修改日期"
                            checked={rules().unknown_date === 'modified_time'}
                            disabled={executing()}
                            onChange={(on) =>
                              updateRules({ unknown_date: on ? 'modified_time' : 'folder' })
                            }
                          />
                        }
                      />
                    </Show>
                    <div class="import-stacked-row">
                      <Field
                        label="子目录"
                        error={subfolderError(rules().subfolder) || undefined}
                        help={subfolderError(rules().subfolder) ? undefined : '可选，例如 Camera/Z8'}
                      >
                        {(id, describedBy) => (
                          <TextInput
                            id={id}
                            size="sm"
                            aria-label="子目录（可选）"
                            aria-describedby={describedBy}
                            value={rules().subfolder ?? ''}
                            disabled={executing()}
                            onInput={(e) => updateRules({ subfolder: e.currentTarget.value.trim() })}
                            placeholder="例如 Camera/Z8"
                            invalid={!!subfolderError(rules().subfolder)}
                          />
                        )}
                      </Field>
                    </div>
                    <ListRow
                      title="按类型分目录"
                      description="RAW / JPG / TIFF / VIDEO"
                      control={
                        <Switch
                          label="按类型分目录"
                          checked={rules().type_split === 'by_kind'}
                          disabled={executing()}
                          onChange={(on) => updateRules({ type_split: on ? 'by_kind' : 'none' })}
                        />
                      }
                    />
                    <RenameRuleSection
                      rules={rules()}
                      disabled={executing()}
                      stacked
                      onChange={updateRules}
                    />
                  </div>
                </Show>
              </div>

              <Show when={plan() && folders().length > 0}>
                <div class="import-preview">
                  <span>新文件将放入</span>
                  <For each={folders().slice(0, 6)}>
                    {([folder, count]) => (
                      <code class="import-folder">
                        {folder}
                        <b>{count}</b>
                      </code>
                    )}
                  </For>
                  <Show when={folders().length > 6}>
                    <small>等 {folders().length} 个文件夹</small>
                  </Show>
                </div>
              </Show>

              <Show when={plan() && writeBlocked()}>
                <Banner
                  tone={isCheckingTarget(livePlannedTarget()) ? 'info' : 'warn'}
                  message={
                    plan()!.write_capability === 'unsupported'
                      ? '这个网络位置无法保证不覆盖已有文件，Lumen 不会向它导入。'
                      : isCheckingTarget(livePlannedTarget())
                        ? '正在自动验证该网络位置的安全写入权限，完成后即可开始导入…'
                        : (livePlannedTarget() && targetWriteErrors()[livePlannedTarget()!.id]) ||
                          '当前网络位置尚未通过安全写入验证，请检查读写权限或连接状态后刷新重试。'
                  }
                  action={
                    <Show when={livePlannedTarget() && isRemoteLibrary(livePlannedTarget())}>
                      <Show
                        when={
                          livePlannedTarget() &&
                          availabilityPresentation(livePlannedTarget()!).action?.kind ===
                            'reconnect' &&
                          props.onReconnectSource
                        }
                      >
                        <Button
                          size="sm"
                          onClick={() => props.onReconnectSource!(livePlannedTarget()!)}
                          disabled={executing()}
                        >
                          {availabilityPresentation(livePlannedTarget()!).action!.label}
                        </Button>
                      </Show>
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={isCheckingTarget(livePlannedTarget()) || executing()}
                        onClick={() =>
                          livePlannedTarget() && void recheckTarget(livePlannedTarget()!, true)
                        }
                      >
                        {isCheckingTarget(livePlannedTarget()) ? '正在检测…' : '重新检测'}
                      </Button>
                    </Show>
                  }
                />
              </Show>

              <For each={plan()?.warnings || []}>
                {(warning) => <Banner tone="warn" message={warning} />}
              </For>

              <Show when={plan() && planStats().likelyCount > 0}>
                <Checkbox
                  checked={includeLikely()}
                  onChange={updateIncludeLikely}
                  disabled={executing()}
                  help="文件名、大小与拍摄日期相同，但内容未经校验。"
                >
                  仍然导入疑似重复项（{planStats().likelyCount} 项）
                </Checkbox>
              </Show>
            </div>
          }
          asideFooter={
            <>
              <ImportLiveProgress running={executing()} label={busy()} />
              <Show
                when={plan()}
                fallback={
                  <Button
                    variant="primary"
                    size="lg"
                    disabled={!canPlan() || planning()}
                    busy={planning()}
                    onClick={() => void generatePlan()}
                  >
                    扫描来源
                  </Button>
                }
              >
                <Button
                  variant="primary"
                  size="lg"
                  disabled={!canRun()}
                  busy={executing()}
                  onClick={() => void runImport()}
                >
                  {planStats().selectedCount > 0
                    ? `开始导入（${planStats().selectedCount} 项）`
                    : '开始导入'}
                </Button>
              </Show>
              <span class="import-foot-note" role="status">
                {executing()
                  ? '正在复制并逐字节校验，请勿拔出存储卡'
                  : planning()
                    ? '正在扫描来源并核对目标库…'
                    : plan()
                      ? planStats().selectedCount > 0
                        ? `将导入 ${planStats().selectedCount} 项 · ${bytes(planStats().selectedBytes)} · 原卡只读保留`
                        : '当前没有勾选待导入的新文件'
                      : `目标：${selectedTarget()?.name || '尚未选择'} · 来源：${sourceLabel() || '尚未选择'}`}
              </span>
            </>
          }
        />
      </Show>

      <Show when={result()}>
        <SplitPage
          class="import-result"
          asideLabel="导入结果摘要"
          main={
            <section class="import-result-main" aria-label="导入结果">
              <EmptyState
                icon={result()!.failed ? 'alert-triangle' : 'circle-check'}
                title={statusName(result()!.status)}
                description={
                  <>
                    已导入 {result()!.copied} 个文件到 {plannedTarget()?.name}
                    {result()!.duplicates ? `，跳过 ${result()!.duplicates} 个已有文件` : ''}
                    {result()!.skipped_unselected
                      ? `，未勾选跳过 ${result()!.skipped_unselected} 个`
                      : ''}
                    {result()!.failed ? `，${result()!.failed} 个失败` : ''}。卡上原片已保留。
                  </>
                }
              />
              <ImportPostActions
                result={result()!}
                removableSource={removableVolumePath()}
                onEjected={() => {
                  void refreshVolumes();
                  resetForAnotherSource();
                }}
              />
              <Show when={scanMessage()}>
                <p class="import-result-note" role="status">
                  {scanMessage()}
                </p>
              </Show>
              <Show when={result()!.items.some((item) => item.status === 'failed')}>
                <DataTable
                  label="失败的文件"
                  rows={result()!.items.filter((item) => item.status === 'failed')}
                  columns={[
                    {
                      key: 'file',
                      label: '文件',
                      render: (item) => (
                        <span class="review-path">
                          {item.destination}
                          <small class="result-file-error">{item.error}</small>
                        </span>
                      ),
                    },
                    {
                      key: 'size',
                      label: '大小',
                      align: 'end',
                      render: (item) => bytes(item.size),
                    },
                  ]}
                />
              </Show>
            </section>
          }
          aside={
            <>
              <h3 class="import-aside-title">本次导入</h3>
              <Summary
                rows={[
                  ['来源', sourceLabel() || result()!.source],
                  ['目标', plannedTarget()?.name || ''],
                  ['已导入', `${result()!.copied}`],
                  ['已跳过', `${result()!.duplicates}`],
                  ['失败', `${result()!.failed}`],
                ]}
              />
            </>
          }
          asideFooter={
            <>
              <Show
                when={result()?.batch?.asset_count && props.onCull}
                fallback={
                  <Button
                    variant="primary"
                    size="lg"
                    disabled={executing()}
                    onClick={() => {
                      const target = plannedTarget();
                      setResult(undefined);
                      if (target) props.onOpenLibrary(target);
                    }}
                  >
                    查看目标图片库
                  </Button>
                }
              >
                <Button
                  variant="primary"
                  size="lg"
                  icon="flag"
                  disabled={executing()}
                  onClick={() => {
                    const target = plannedTarget();
                    const batch = result()?.batch;
                    setResult(undefined);
                    if (target && batch) props.onCull!(target, batch);
                  }}
                >
                  开始选图（{result()!.batch!.asset_count} 张）
                </Button>
                <Button
                  disabled={executing()}
                  onClick={() => {
                    const target = plannedTarget();
                    setResult(undefined);
                    if (target) props.onOpenLibrary(target);
                  }}
                >
                  查看目标图片库
                </Button>
              </Show>
              <Button variant="ghost" disabled={executing()} onClick={resetForAnotherSource}>
                导入其他来源
              </Button>
            </>
          }
        />
      </Show>

      <Show when={savingPreset()}>
        <Dialog
          title="另存为导入方案"
          onClose={() => setSavingPreset(false)}
          busy={!!busy()}
          footer={
            <>
              <Button variant="ghost" onClick={() => setSavingPreset(false)}>
                取消
              </Button>
              <Button
                variant="primary"
                disabled={
                  !!busy() ||
                  !presetName().trim() ||
                  !targetId() ||
                  !!subfolderError(rules().subfolder)
                }
                onClick={() => void savePreset().then(() => setSavingPreset(false))}
              >
                保存方案
              </Button>
            </>
          }
        >
          <Field label="方案名称" help="方案记住目标图片库、整理方式和去重选项；同名会覆盖。">
            {(id, describedBy) => (
              <TextInput
                id={id}
                aria-describedby={describedBy}
                value={presetName()}
                onInput={(e) => setPresetName(e.currentTarget.value)}
                placeholder="例如 NAS 归档"
              />
            )}
          </Field>
        </Dialog>
      </Show>

      <Show when={historyOpen()}>
        <Drawer title="导入历史" onClose={() => setHistoryOpen(false)}>
          <For
            each={historyJobs()}
            fallback={
              <EmptyState icon="history" title={result() ? '暂无其他导入记录' : '暂无导入记录'} />
            }
          >
            {(job) => (
              <details class={`import-history-item ${job.status}`}>
                <summary>
                  <StatusDot
                    state={
                      job.status === 'completed' ? 'ok' : job.status === 'failed' ? 'bad' : 'warn'
                    }
                    label={statusName(job.status)}
                  />
                  <span class="import-history-text">
                    <b>{statusName(job.status)}</b>
                    <small>{displayDate(job.started_at)}</small>
                  </span>
                  <span class="import-history-count">{job.copied} 张</span>
                </summary>
                <p>
                  复制 {job.copied} · 重复 {job.duplicates} · 失败 {job.failed}
                </p>
                <p class="history-destination">{job.destination}</p>
                <For each={job.items?.filter((item) => item.status === 'failed')}>
                  {(item) => (
                    <p class="history-failure">
                      {item.source}：{item.error}
                    </p>
                  )}
                </For>
              </details>
            )}
          </For>
        </Drawer>
      </Show>
    </section>
  );
}
