import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  type JSX,
} from 'solid-js';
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
  type Volume,
  type WriteCheck,
} from './model';
import { readImportPreferences, writeImportPreferences } from './preferences';
import {
  availabilityPresentation,
  defaultOrganizeRules,
  displayDate,
  importTargets,
  isRemoteLibrary,
  libraryLocation,
  matchVolumeForPath,
  removableSourceForPath,
  organizeExample,
  renamePrefixError,
  sourceKind,
  subfolderError,
} from './workspace';
import {
  DualBackupSection,
  ImportLiveProgress,
  ImportPostActions,
  RenameRuleSection,
} from './import/ImportExtras';
import ImportPlanView from './import/ImportPlanView';
import {
  summarizeImportPlan,
  withSelectedTotals,
  type ReviewFilter,
} from './import/import-plan-stats';
import { createImportAccess } from './import/target-access';
import { createPlanController } from './import/plan-controller';
import { receiptBatch } from './library/batch-navigation';
import ImportHistory from './import/ImportHistory';
import { createImportHistory } from './import/history';
import { ImportScan } from './import/ImportScan';
import ImportSources from './import/ImportSources';
import { duplicateHint } from './import/scan-presentation';
import { trackBackgroundImport } from './import/scan-activity';
import { KEYS } from './keymap';
import { createWriteVerification } from './import/write-verification';
import { importOutcome } from './import/result-state';
import {
  backupReview,
  destinationKey,
  executionSubset,
  importProblem,
  importSelection,
  reviewedLocation,
  selectedDestinations,
} from './import/review-state';
import Icon from './Icon';
import {
  Badge,
  Banner,
  Button,
  Checkbox,
  DataTable,
  Dialog,
  EmptyState,
  Field,
  ListRow,
  PageHeader,
  Select,
  Spinner,
  SplitPage,
  Steps,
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
  droppedSource?: { path: string };
  onCreateLibrary: () => void;
  onImported: (library: Library, result: ImportResult) => void;
  onOpenLibrary: (library: Library) => void;
  onBrowse: () => void;
  onBatch: (library: Library, batch: ImportBatch, route: 'overview' | 'cull') => void;
  onCreateWork: (batch: ImportBatch) => void;
  creatingWork: boolean;
  onWriteChecked?: (library: Library, check: WriteCheck) => void;
  onWriteWarning: (message: string) => void;
  onReconnectSource?: (library: Library) => void;
}) {
  const initialPrefs = readImportPreferences();
  const [volumes, setVolumes] = createSignal<Volume[]>([]);
  const [showAll, setShowAllState] = createSignal(initialPrefs.showAll);
  const [volumeError, setVolumeError] = createSignal('');
  const [refreshingVolumes, setRefreshingVolumes] = createSignal(false);
  const [volumesReady, setVolumesReady] = createSignal(false);
  const [source, setSource] = createSignal('');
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
  const [showSource, setShowSource] = createSignal(true);
  const [selectedSources, setSelectedSources] = createSignal<Set<string>>(new Set());
  const [cards, setCards] = createSignal<Card[]>([]);
  const [presets, setPresets] = createSignal<ImportPreset[]>([]);
  const [presetName, setPresetName] = createSignal('');
  const [savingPreset, setSavingPreset] = createSignal(false);
  const [identified, setIdentified] = createSignal<CardIdentification>();
  const [cardName, setCardName] = createSignal('');
  const [bindId, setBindId] = createSignal('');
  const [plannedTarget, setPlannedTarget] = createSignal<Library>();
  const [result, setResult] = createSignal<ImportResult>();
  const completedBatch = () => result() && receiptBatch(result()!, props.libraries);
  function showBatch(route: 'overview' | 'cull') {
    const linked = completedBatch();
    if (!linked) return;
    setResult(undefined);
    props.onBatch(linked.library, linked.item, route);
  }
  const outcome = createMemo(() => {
    const job = result();
    return job && importOutcome(job);
  });
  const history = createImportHistory(() =>
    desktop ? execute<ImportResult[]>('import.history', { summary: true }) : Promise.resolve([]),
  );
  let volumeRequest: Promise<Volume[]> | undefined;
  let cardsRequest: Promise<void> | undefined;
  const [executing, setExecuting] = createSignal(false);
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [scanMessage, setScanMessage] = createSignal('');
  const [filter, setFilter] = createSignal<ReviewFilter>('all');
  const [includeLikely, setIncludeLikely] = createSignal(false);

  // A saved target or a card preset is not permission to contact a server this session.
  let initialized = false;
  let sourceRequest = 0;
  const [identifying, setIdentifying] = createSignal(false);
  const [scanStopped, setScanStopped] = createSignal(false);
  // A locked startup preset may point somewhere other than the last-used
  // destination. Resolve it once before any manual or automatic planning.
  const [pendingDefault, setPendingDefault] = createSignal(
    desktop && initialPrefs.defaultPresetMode !== 'last',
  );
  let lastExternalImportSeq = 0;
  let defaultRequest = 0;
  const [autoPlanPendingSource, setAutoPlanPendingSource] = createSignal('');
  const targets = () => importTargets(props.libraries);
  const access = createImportAccess({
    initialId: initialPrefs.targetId,
    targets,
    source,
    volumes,
    ready: volumesReady,
    volumeError,
    backup: () => (backupEnabled() ? backupPath() : undefined),
  });
  const { targetId, targetNotice, unknownVolume, needsBackupApproval, permitted } = access;
  const selectedTarget = () => (pendingDefault() ? undefined : access.selectedTarget());

  const setShowAll = (next: boolean) => {
    setShowAllState(next);
    writeImportPreferences({ showAll: next });
  };
  const setTargetId = (next: string) => {
    access.choose(next);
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

  const selectedVolume = () => volumes().find((volume) => volume.path === source());
  const shownVolumes = () => volumes().filter((volume) => showAll() || volume.removable);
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
      targetId() !== preset.library_id
    );
  };

  function holdDestination(message: string) {
    access.holdDestination(message);
    setPresetIdState('');
    setPendingDefault(false);
  }

  function applyPreset(id: string) {
    const preset = presets().find((item) => item.id === id);
    if (!preset) {
      holdDestination('没有读到默认方案。请核对设置，手动选择目标图片库。');
      return;
    }
    setPresetId(id);
    const merged = { ...defaultOrganizeRules(), ...preset.rules };
    setRulesState(merged);
    setDeduplicateState(preset.deduplicate);
    access.restore(preset.library_id);
    writeImportPreferences({
      presetId: id,
      rules: merged,
      deduplicate: preset.deduplicate,
      targetId: preset.library_id,
    });
  }

  function loadCards() {
    return (cardsRequest ??= refreshCards(true).finally(() => {
      cardsRequest = undefined;
      setPendingDefault(false);
    }));
  }

  async function refreshCards(startup = false) {
    if (!desktop) return;
    try {
      const [cardList, presetList] = await Promise.all([
        execute<Card[]>('card.list'),
        execute<ImportPreset[]>('preset.list'),
      ]);
      setCards(cardList);
      setPresets(presetList);
      const locked = defaultPresetMode();
      if (startup && pendingDefault() && !knownCard()?.default_preset_id) {
        if (presetList.some((p) => p.id === locked)) {
          applyPreset(locked);
        } else {
          setDefaultPresetMode('last');
          holdDestination('默认方案已不可用。请手动选择目标图片库。');
        }
      }
    } catch (e) {
      if (startup && pendingDefault())
        holdDestination('读取默认方案失败。请核对设置，手动选择目标图片库。');
      setError(errorMessage(e));
    }
  }

  function changeSource(path: string) {
    ++sourceRequest;
    setScanStopped(false);
    setAutoPlanPendingSource('');
    setIdentifying(false);
    setShowSource(true);
    planner.reset(path.trim() === source().trim());
    setSource(path);
    setIdentified(undefined);
    setBindId('');
    setResult(undefined);
    setError('');
  }

  async function identify(volume: Volume) {
    changeSource(volume.path);
    setShowSource(false);
    const token = sourceRequest;
    setIdentifying(true);
    if (desktop && volume.removable) {
      try {
        const value = await execute<CardIdentification>('card.identify', {
          mount_path: volume.path,
          volume_label: volume.name || null,
        });
        // A fast card can be identified before the initial preset list arrives.
        if (value.status === 'known' && value.card.default_preset_id && cardsRequest)
          await cardsRequest;
        if (token !== sourceRequest) return;
        setIdentified(value);
        if (value.status === 'known') {
          if (value.card.default_preset_id) applyPreset(value.card.default_preset_id);
        } else {
          setCardName(volume.name || '存储卡');
          setBindId(value.candidates[0]?.id || '');
        }
      } catch (e) {
        if (token !== sourceRequest) return;
        setIdentifying(false);
        holdDestination('没有识别出这张卡的设置。请手动选择目标图片库。');
        setError(errorMessage(e));
        setShowSource(true);
        return;
      }
    }
    if (token !== sourceRequest) return;
    setIdentifying(false);
    if (canPlanPath(volume.path) && permitted()) void planner.generatePlan();
    else setAutoPlanPendingSource(volume.path);
  }

  async function registerCard(bind: boolean) {
    const volume = volumes().find((item) => item.path === source());
    if (!volume || busy() || executing()) return;
    const token = sourceRequest;
    setBusy(bind ? '正在绑定存储卡…' : '正在登记存储卡…');
    setError('');
    try {
      const card = await execute<Card>(bind ? 'card.bind' : 'card.register', {
        mount_path: volume.path,
        volume_label: volume.name || null,
        ...(bind ? { card_id: bindId() } : { name: cardName().trim() }),
      });
      if (token !== sourceRequest) return;
      setIdentified({ status: 'known', card });
      if (card.default_preset_id) applyPreset(card.default_preset_id);
      await refreshCards();
    } catch (e) {
      if (token === sourceRequest) setError(errorMessage(e));
    } finally {
      setBusy('');
    }
  }

  async function savePreset() {
    const name = presetName().trim();
    if (!name || !selectedTarget()) return;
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
    const request = ++defaultRequest;
    const sourceToken = sourceRequest;
    const current = () =>
      request === defaultRequest && sourceToken === sourceRequest && knownCard()?.id === card.id;
    try {
      const updated = await execute<Card>('card.update', {
        id: card.id,
        default_preset_id: presetId() || null,
      });
      if (!current() || updated.id !== card.id) return;
      setIdentified({ status: 'known', card: updated });
      await refreshCards();
    } catch (e) {
      if (current()) setError(errorMessage(e));
    }
  }

  createEffect(() => {
    const currentSource = source();
    const currentTarget = selectedTarget();
    if (
      autoPlanPendingSource() &&
      currentTarget &&
      currentSource === autoPlanPendingSource() &&
      permitted() &&
      canPlanPath(currentSource) &&
      !plan() &&
      !planning() &&
      !executing()
    ) {
      setAutoPlanPendingSource('');
      void planner.generatePlan();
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

  createEffect(
    on(
      () => props.droppedSource,
      (drop) => {
        if (!props.active || !drop?.path) return;
        if (executing()) {
          setError('当前导入还没有结束。请在完成后再拖入新来源。');
          return;
        }
        const volume = matchVolumeForPath(volumes(), drop.path);
        if (volume) void identify(volume);
        else chooseFolder(drop.path);
      },
    ),
  );

  function chooseFolder(path: string) {
    changeSource(path);
    setShowSource(false);
    if (canPlanPath(path) && permitted()) void planner.generatePlan();
    else setAutoPlanPendingSource(path);
  }

  async function applyExternalImport(incomingPath: string) {
    changeSource(incomingPath);
    setShowSource(false);
    const token = sourceRequest;
    setIdentifying(true);
    const needInit = !initialized;
    if (needInit) initialized = true;
    const [freshVolumes] = await Promise.all([
      refreshVolumes(),
      needInit ? loadCards() : cardsRequest,
    ]);
    if (token !== sourceRequest) return;
    const matched = matchVolumeForPath(freshVolumes, incomingPath);
    if (matched) {
      if (!matched.removable && !showAll()) setShowAll(true);
      await identify(matched);
      return;
    }
    setIdentifying(false);
    if (canPlanPath(incomingPath) && permitted()) void planner.generatePlan();
    else setAutoPlanPendingSource(incomingPath);
  }

  // Auto-reset completed settlement screen whenever the user leaves Import (while idle),
  // and refresh removable volumes whenever entering Import.
  createEffect(
    on(
      () => props.active,
      (active, prevActive) => {
        if (!active) {
          history.close();
          if (prevActive && !executing() && result()) {
            setResult(undefined);
            setScanMessage('');
          }
          return;
        }
        void refreshVolumes();
        if (!initialized) {
          initialized = true;
          void loadCards();
        }
      },
    ),
  );

  onCleanup(() => {
    sourceRequest++;
  });

  function refreshVolumes(): Promise<Volume[]> {
    return (volumeRequest ??= readVolumes().finally(() => {
      volumeRequest = undefined;
    }));
  }

  async function readVolumes(): Promise<Volume[]> {
    if (!desktop) return [];
    // Keep the last failure in force until we have a fresh map of network drives.
    setRefreshingVolumes(true);
    try {
      const next = await listVolumes();
      setVolumes(next);
      setVolumeError('');
      return next;
    } catch (e) {
      setVolumeError(errorMessage(e));
      return volumes();
    } finally {
      setRefreshingVolumes(false);
      setVolumesReady(true);
    }
  }

  async function chooseSource() {
    const token = sourceRequest;
    try {
      const path = await chooseDirectory(
        '选择 SD 卡、DCIM 或来源文件夹',
        source().trim() || undefined,
      );
      if (path && token === sourceRequest && !executing()) {
        chooseFolder(path);
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  function canPlanPath(pathValue: string): boolean {
    return (
      !executing() &&
      !identifying() &&
      !pendingDefault() &&
      !refreshingVolumes() &&
      desktop &&
      !!selectedTarget() &&
      !!pathValue.trim() &&
      !subfolderError(rules().subfolder) &&
      !renamePrefixError(rules().rename_prefix) &&
      (!backupEnabled() || !!backupPath().trim())
    );
  }

  const canPlan = () => canPlanPath(source());
  const planner = createPlanController({
    draft: () => ({
      source: source(),
      target: selectedTarget(),
      rules: rules(),
      deduplicate: deduplicate(),
      backup: backupEnabled() ? backupPath() : undefined,
      networkVolume: access.networkVolume(),
    }),
    canPlan: () => canPlan() && permitted(),
    executing,
    settled: () => !!result(),
    includeLikely,
    execute: (params) => execute<ImportPlan>('import.plan', params),
    scans: {
      status: (scan_id) => execute('import.plan.status', { scan_id }),
      cancel: (scan_id) => execute('import.plan.cancel', { scan_id }),
    },
    onReady: (): boolean => {
      if (!canRun() || !permitted() || includeLikely() || backupEnabled() || !deduplicate())
        return false;
      void runImport();
      return true;
    },
    onStart: () => {
      setScanStopped(false);
      setAutoPlanPendingSource('');
      setError('');
      setResult(undefined);
      setScanMessage('');
    },
    onError: setError,
    apply: (next, target, selected) => {
      setIncludeLikely(false);
      setFilter('all');
      setSelectedSources(selected);
      setPlannedTarget({ ...target });
      setShowSource(false);
      const verified = verification.capability();
      if (next.write_capability === 'unverified' && verified === 'verified')
        next.write_capability = 'verified';
    },
  });
  const { plan, setPlan, planning } = planner;
  const resolvingDefault = () => pendingDefault() && !!autoPlanPendingSource();
  const scanning = () => identifying() || resolvingDefault() || planning();

  function stopScan() {
    if (!scanning() || executing()) return;
    sourceRequest++;
    setAutoPlanPendingSource('');
    planner.reset(true);
    setIdentifying(false);
    setShowSource(true);
    setScanStopped(true);
  }

  function showSources() {
    if (scanning()) stopScan();
    setShowSource(true);
  }

  function generatePlan(event?: SubmitEvent) {
    event?.preventDefault();
    if (!canPlan() || scanning()) return;
    setAutoPlanPendingSource('');
    access.approveScan();
    return planner.generatePlan();
  }

  async function runImport() {
    const reviewed = plan();
    const target = plannedTarget();
    if (!reviewed || !target || !canRun()) return;
    setShowSource(false);
    setExecuting(true);
    setBusy('正在复制并校验');
    setError('');
    try {
      const subset = executionSubset(
        reviewed.items,
        selectedSources(),
        includeLikely(),
        planner.scope(),
        !!reviewed.backup_destination,
      );
      const completed = await execute<ImportResult>('import.execute', {
        plan_id: reviewed.id,
        library_id: target.id,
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
          const scan = completed.indexing;
          if (!scan) throw new Error('没有收到本次入库结果，请在图片库中手动刷新。');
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
    } catch (e) {
      setError(`导入未完成，请核对历史记录并重新扫描来源。${importProblem(e)}`);
    } finally {
      void history.refresh();
      planner.reset(true);
      setExecuting(false);
      setBusy('');
    }
  }

  function resetForAnotherSource() {
    changeSource('');
    setFilter('all');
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

  const planItems = createMemo(() => plan()?.items ?? []);
  const choices = createMemo(() => importSelection(planItems(), includeLikely()));
  const summary = createMemo(() => summarizeImportPlan(planItems(), includeLikely()));
  const planStats = createMemo(() =>
    withSelectedTotals(summary(), choices().selectable, selectedSources()),
  );

  const destinations = createMemo(() => selectedDestinations(planItems(), selectedSources()));
  const folders = () => destinations().folders;
  const previewPath = createMemo(() =>
    plan() ? destinations().example : organizeExample(rules()),
  );

  const verification = createWriteVerification({
    target: selectedTarget,
    active: () => desktop && props.active && !executing(),
    check: (library) =>
      execute<WriteCheck>('storage.write_check', {
        id: library.storage_id,
        ...reviewedLocation(library),
      }),
    apply: (library, result) => {
      setPlan((current) =>
        current && destinationKey(plannedTarget()) === destinationKey(library)
          ? { ...current, write_capability: result.write_capability }
          : current,
      );
      props.onWriteChecked?.(library, result);
    },
    leftover: props.onWriteWarning,
  });
  const writeBlocked = () =>
    isRemoteLibrary(selectedTarget()) &&
    (verification.failure() ||
      (plan()?.write_capability ?? verification.capability()) !== 'verified');

  const backup = createMemo(() => backupReview(plan(), includeLikely(), planner.scope()));
  const repairBackup = () => backup().repairOnly;
  const canRun = () =>
    !busy() &&
    !planning() &&
    !executing() &&
    planner.current() &&
    canPlan() &&
    !verification.checking() &&
    (planStats().selectedCount > 0 || repairBackup()) &&
    !writeBlocked();

  createEffect(() => {
    if (!props.active) return;
    function submit(event: KeyboardEvent) {
      if (
        event.key !== 'Enter' ||
        !(event.ctrlKey || event.metaKey) ||
        event.isComposing ||
        event.repeat ||
        event.shiftKey ||
        event.altKey ||
        event.defaultPrevented ||
        document.querySelector('[role="dialog"], [role="listbox"], [role="menu"]')
      )
        return;
      if (canRun()) {
        event.preventDefault();
        void runImport();
      } else if (planner.canQueue() && !planner.queued()) {
        event.preventDefault();
        planner.queueNewFiles();
      }
    }
    window.addEventListener('keydown', submit);
    onCleanup(() => window.removeEventListener('keydown', submit));
  });

  const [copiedFraction, setCopiedFraction] = createSignal<number>();
  trackBackgroundImport({
    visible: () => props.active,
    scanning,
    found: () => planner.scan()?.progress?.source_files ?? 0,
    scanProgress: () => planner.scan()?.progress,
    copying: executing,
    progress: copiedFraction,
    result: () => {
      const job = result();
      if (!job) return;
      if (job.status === 'cancelled') return '本次导入已取消';
      return `导入完成 · 已复制 ${job.copied} 个文件`;
    },
    review: () => plan() && planStats().selectedCount,
    attention: () => !!error() || !!outcome()?.warning || !!plan()?.warnings.length,
  });

  function updateSelection(selected: Set<string>) {
    planner.recordSelection(selected);
    setSelectedSources(selected);
  }

  function updateIncludeLikely(checked: boolean) {
    const scope = planner.scope();
    const paths = (plan()?.items ?? [])
      .filter(
        (item) =>
          item.status === 'likely_duplicate' && (!checked || !scope || scope.has(item.source)),
      )
      .map((item) => item.source);
    setIncludeLikely(checked);
    setSelectedSources(choices().select(selectedSources(), paths, checked));
  }

  const removableVolumePath = () =>
    removableSourceForPath(volumes(), result()?.source || plan()?.source || source());

  const dateLayouts: { value: NonNullable<OrganizeRules['date_layout']>; label: string }[] = [
    { value: 'Y-M-D', label: '2026-10-22' },
    { value: 'Y/Y-M-D', label: '2026 / 2026-10-22' },
    { value: 'Y/M/Y-M-D', label: '2026 / 10 / 2026-10-22' },
    { value: 'Y/M/D', label: '2026 / 10 / 22' },
  ];

  const Example = () => (
    <Show when={previewPath()}>
      {(path) => (
        <>
          <span>{plan() ? '所选文件的计划路径' : '路径示例'}</span>
          <code class="organize-example import-example" title={path()}>
            <For each={path().split('/')}>
              {(part, index) => (
                <>
                  <Show when={index() > 0}>
                    <i>/</i>
                  </Show>
                  <b>{part}</b>
                </>
              )}
            </For>
          </code>
        </>
      )}
    </Show>
  );

  const Summary = (summaryProps: { rows: [string, JSX.Element][] }) => (
    <dl class="import-summary">
      <For each={summaryProps.rows}>
        {([label, value]) => (
          <div>
            <dt>{label}</dt>
            <dd title={typeof value === 'string' ? value : undefined}>{value}</dd>
          </div>
        )}
      </For>
    </dl>
  );

  return (
    <section class="import-workspace" aria-label="导入工作区">
      <PageHeader
        title="导入"
        center={() => (
          <Steps
            label="导入进度"
            steps={['选择来源', '核对文件', '复制校验', '查看结果']}
            current={result() ? 3 : executing() ? 2 : plan() || planning() ? 1 : 0}
          />
        )}
        actions={
          <Button variant="ghost" icon="history" onClick={history.show}>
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
              <Show when={(plan() || scanning()) && !showSource()}>
                <div class="import-route">
                  <Icon name={selectedVolume() ? 'sd' : 'folder-open'} size={18} />
                  <b title={source()}>{sourceLabel() || source()}</b>
                  <Show when={identified() && !knownCard() && !scanning() && !executing()}>
                    <Button size="sm" variant="ghost" onClick={showSources} disabled={executing()}>
                      未登记的存储卡
                    </Button>
                  </Show>
                  <Show when={!executing()}>
                    <Button size="sm" variant="ghost" onClick={showSources}>
                      更换来源
                    </Button>
                  </Show>
                </div>
              </Show>
              <ImportLiveProgress
                running={executing()}
                label={busy()}
                planId={plan()?.id}
                onProgress={setCopiedFraction}
              />
              <Show when={scanning() && !plan()}>
                <ImportScan
                  identifying={identifying()}
                  resolvingDefault={resolvingDefault()}
                  status={planner.scan()}
                  target={selectedTarget()?.name}
                  queued={planner.queued()}
                  onStop={stopScan}
                />
              </Show>
              <Show when={(!plan() && !scanning()) || showSource()}>
                <form class="import-source-panel" onSubmit={generatePlan} aria-busy={planning()}>
                  <ImportSources
                    volumes={shownVolumes()}
                    source={source()}
                    showAll={showAll()}
                    volumeError={volumeError()}
                    desktop={desktop}
                    disabled={executing()}
                    refreshing={refreshingVolumes()}
                    reviewed={!!plan()}
                    canRescan={canPlan() && !scanning()}
                    onVolume={identify}
                    onShowAll={setShowAll}
                    onChange={changeSource}
                    onRefresh={refreshVolumes}
                    onChoose={chooseSource}
                  />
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
                                    disabled={executing() || !!busy() || !cardName().trim()}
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
                                      disabled={executing() || !!busy() || !bindId()}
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
                </form>
              </Show>

              <Show when={scanStopped() && !plan() && !scanning()}>
                <p class="import-note" role="status">
                  已取消本次扫描，不会复制文件。可以重新扫描或更换来源。
                </p>
              </Show>
              <Show when={planner.reviewNotice() && plan() && !executing()}>
                <Banner tone="info" message={planner.reviewNotice()} />
              </Show>
              <Show when={!executing() && plan()}>
                {(currentPlan) => (
                  <ImportPlanView
                    plan={currentPlan()}
                    filter={filter()}
                    includeLikely={includeLikely()}
                    selectedSources={selectedSources()}
                    disabled={executing() || planning()}
                    statusName={statusName}
                    onFilterChange={setFilter}
                    onSelectedChange={updateSelection}
                    choices={choices()}
                    stats={planStats()}
                  />
                )}
              </Show>
            </div>
          }
          aside={
            <div class="import-rail">
              <Show
                when={!executing()}
                fallback={
                  <div class="import-rail-section" aria-label="本次导入">
                    <h3 class="import-aside-title">本次导入</h3>
                    <Summary
                      rows={[
                        ['来源', sourceLabel() || source()],
                        ['目标', plannedTarget()?.name || ''],
                        [
                          '已选文件',
                          `${planStats().selectedCount} 项 · ${bytes(planStats().selectedBytes)}`,
                        ],
                        ['整理方式', ruleSummaryText()],
                      ]}
                    />
                    <Show when={plannedTarget()}>
                      {(target) => (
                        <div class="import-preview">
                          <span>目标位置</span>
                          <code class="import-example" title={libraryLocation(target())}>
                            {libraryLocation(target())}
                          </code>
                        </div>
                      )}
                    </Show>
                    <Show when={plan()?.backup_destination}>
                      {(path) => (
                        <div class="import-preview">
                          <span>同时备份到</span>
                          <code class="import-example" title={path()}>
                            {path()}
                          </code>
                        </div>
                      )}
                    </Show>
                  </div>
                }
              >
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
                      value={selectedTarget()?.id ?? ''}
                      onChange={setTargetId}
                      required
                      disabled={executing() || pendingDefault() || identifying()}
                      options={[
                        { value: '', label: '选择图片库', disabled: true },
                        ...targets().map((library) => ({
                          value: library.id,
                          label: `${library.name} — ${libraryLocation(library)}`,
                        })),
                      ]}
                    />
                  </Show>
                  <Show when={(pendingDefault() && !resolvingDefault()) || targetNotice()}>
                    <p class="import-write-note" role="status">
                      {pendingDefault() ? '正在读取默认方案' : targetNotice()}
                    </p>
                  </Show>
                  <Show when={selectedTarget()}>
                    {(library) => {
                      const state = () => availabilityPresentation(library());
                      const { checking, capability, failure: probeError } = verification;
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
                            label={`${access.targetIsRemote() && !isRemoteLibrary(library()) ? '网络文件夹' : sourceKind(library().source_kind)} · ${state().label}`}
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
                                      : '尚未检测'}
                              </Badge>
                            </Show>
                            <Show
                              when={state().action?.kind === 'reconnect' && props.onReconnectSource}
                            >
                              <Button
                                size="sm"
                                onClick={() => props.onReconnectSource!(library())}
                                disabled={executing()}
                              >
                                {state().action!.label}
                              </Button>
                            </Show>
                            <Button
                              size="sm"
                              variant="secondary"
                              disabled={checking() || executing()}
                              onClick={() => void verification.verify()}
                            >
                              {probeError()
                                ? '重新检测'
                                : capability() === 'verified'
                                  ? '重新验证'
                                  : '验证写入'}
                            </Button>
                            <Show when={!checking() && capability() !== 'verified'}>
                              <p class="import-note import-write-note">
                                在目标目录创建小型测试文件，确认不会覆盖同名文件，然后删除测试文件。
                              </p>
                            </Show>
                            <Show when={probeError()}>
                              <p class="import-write-error" role="alert">
                                {probeError()}
                              </p>
                            </Show>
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
                    disabled={executing() || pendingDefault() || identifying()}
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
                    description={duplicateHint(deduplicate(), access.targetIsRemote(), isRemoteLibrary(selectedTarget()))}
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
                      <Show
                        when={rules().date_basis === 'capture' || rules().date_basis === 'import'}
                      >
                        <div class="import-stacked-row">
                          <Field
                            label="日期层级"
                            help={
                              rules().date_basis === 'import'
                                ? '导入日在扫描来源时确定。'
                                : undefined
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
                                  updateRules({
                                    date_layout: value as OrganizeRules['date_layout'],
                                  })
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
                          help={
                            subfolderError(rules().subfolder) ? undefined : '可选，例如 Camera/Z8'
                          }
                        >
                          {(id, describedBy) => (
                            <TextInput
                              id={id}
                              size="sm"
                              aria-label="子目录（可选）"
                              aria-describedby={describedBy}
                              value={rules().subfolder ?? ''}
                              disabled={executing()}
                              onInput={(e) =>
                                updateRules({ subfolder: e.currentTarget.value.trim() })
                              }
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
              </Show>
              <Show when={plan() && folders().length > 0}>
                <div class="import-preview">
                  <span>{executing() ? '本批目标文件夹' : '已勾选文件将放入'}</span>
                  <For each={folders().slice(0, 6)}>
                    {([folder, count]) => (
                      <code class="import-folder" title={folder}>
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

              <For each={executing() ? [] : plan()?.warnings || []}>
                {(warning) => <Banner tone="warn" message={warning} />}
              </For>

              <Show when={!executing() && plan() && planStats().likelyCount > 0}>
                <Checkbox
                  checked={includeLikely()}
                  onChange={updateIncludeLikely}
                  disabled={executing()}
                  help={
                    planner.scope()
                      ? '内容未经校验。已保留手动选择，请在列表中勾选要导入的疑似项。'
                      : '文件名、大小与拍摄日期相同，但内容未经校验。'
                  }
                >
                  仍然导入疑似重复项（{planStats().likelyCount} 项）
                </Checkbox>
              </Show>
            </div>
          }
          asideFooter={
            <>
              <Show
                when={!executing()}
                fallback={
                  <Button variant="primary" size="lg" onClick={props.onBrowse}>
                    返回图片库
                  </Button>
                }
              >
                <Show
                  when={plan()}
                  fallback={
                    <Show
                      when={scanning()}
                      fallback={
                        <Button
                          variant="primary"
                          size="lg"
                          disabled={!canPlan()}
                          onClick={() => void generatePlan()}
                        >
                          扫描来源
                        </Button>
                      }
                    >
                      <Show when={planner.canQueue() || planner.queued()}>
                        <Show
                          when={planner.queued()}
                          fallback={
                            <Button
                              variant="primary"
                              size="lg"
                              shortcut={KEYS.importFiles}
                              onClick={planner.queueNewFiles}
                            >
                              扫描后导入新文件
                            </Button>
                          }
                        >
                          <Button size="lg" onClick={planner.unqueue}>
                            取消自动导入
                          </Button>
                        </Show>
                      </Show>
                      <Button
                        variant={planner.canQueue() && !planner.queued() ? 'ghost' : 'primary'}
                        size="lg"
                        icon="photo"
                        onClick={props.onBrowse}
                      >
                        返回图片库
                      </Button>
                    </Show>
                  }
                >
                  <Button
                    variant="primary"
                    size="lg"
                    disabled={!canRun()}
                    shortcut={KEYS.importFiles}
                    onClick={() => void runImport()}
                  >
                    {repairBackup()
                      ? '核验并补齐备份'
                      : planStats().selectedCount > 0
                        ? `开始导入（${planStats().selectedCount} 项）`
                        : '开始导入'}
                  </Button>
                </Show>
              </Show>
              <span class="import-foot-note" role="status">
                {executing()
                  ? '可以离开此页。导入会在后台继续，完成后会在应用内提醒你。'
                  : scanning()
                    ? planner.queued()
                      ? `将自动导入到「${selectedTarget()?.name}」 · 仅本次`
                      : '离开后会继续扫描，原卡文件保留。'
                    : plan() && writeBlocked()
                      ? verification.checking()
                        ? '正在验证网络目录的写入权限…'
                        : '请在“导入到”中验证写入权限，验证通过后即可开始导入。'
                      : plan()
                        ? repairBackup()
                          ? `核验 ${backup().count} 项已有文件，按需补写主库和副盘。请保留来源连接。`
                          : planStats().selectedCount > 0
                            ? `将导入 ${planStats().selectedCount} 项 · ${bytes(planStats().selectedBytes)}` +
                              (backup().count
                                ? ` · 另核验 ${backup().count} 项已有文件`
                                : ' · 原卡只读保留')
                            : '当前没有勾选待导入的新文件'
                        : !source().trim()
                          ? '选择卡或文件夹即可扫描，原片保留在来源中。'
                          : !permitted() && selectedTarget()
                            ? unknownVolume()
                              ? '尚未确认磁盘类型。请核对位置后扫描。'
                              : needsBackupApproval()
                                ? '扫描将核对目标图片库和网络备份目录。'
                                : `扫描将核对网络目标「${selectedTarget()?.name}」中的文件。`
                            : `目标：${selectedTarget()?.name || '尚未选择'} · 来源：${sourceLabel()}`}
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
                icon={outcome()!.warning ? 'alert-triangle' : 'circle-check'}
                title={outcome()!.title ?? statusName(result()!.status)}
                description={
                  <>
                    已导入 {result()!.copied} 个文件到 {plannedTarget()?.name}
                    {outcome()!.skipped ? `，${outcome()!.skipped}` : ''}
                    {result()!.failed ? `，${result()!.failed} 个失败` : ''}。卡上原片已保留。
                  </>
                }
              />
              <Show when={outcome()?.note}>
                {(note) => <Banner tone="warn" message={note()} />}
              </Show>
              <Show when={result()?.journal_error}>
                <Banner
                  tone="error"
                  message="导入记录未完整保存。请核对已复制的文件，再重新扫描来源。"
                  detail={result()!.journal_error}
                />
              </Show>
              <ImportPostActions
                result={result()!}
                backup={outcome()!.backup}
                disabled={executing()}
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
              <Show when={result()!.items?.some((item) => item.status === 'failed')}>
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
                  ...outcome()!.skipRows,
                  ['失败', `${result()!.failed}`],
                ]}
              />
            </>
          }
          asideFooter={
            <>
              <Show
                when={completedBatch()}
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
                  onClick={() => showBatch('cull')}
                >
                  开始选片
                </Button>
                <Button disabled={executing()} onClick={() => showBatch('overview')}>
                  查看本次导入
                </Button>
                <Button
                  icon="list-check"
                  disabled={executing()}
                  onClick={() => {
                    const target = completedBatch();
                    if (target) props.onCreateWork(target.item);
                  }}
                >
                  新建工作
                </Button>
              </Show>
              <Show when={outcome()!.warning}>
                <Button disabled={executing() || !canPlan()} onClick={() => void generatePlan()}>
                  重新扫描此来源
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
                  !selectedTarget() ||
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

      <Show when={history.open()}>
        <div hidden={props.creatingWork}>
          <ImportHistory
            history={history}
            currentId={result()?.id}
            statusName={statusName}
            libraries={props.libraries}
            onBatch={props.onBatch}
            onCreateWork={props.onCreateWork}
          />
        </div>
      </Show>
    </section>
  );
}
