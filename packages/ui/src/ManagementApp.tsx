import {
  For,
  Show,
  Suspense,
  batch as updateTogether,
  createEffect,
  createMemo,
  createResource,
  createSignal,
  lazy,
  on,
  onCleanup,
  onMount,
  untrack,
} from 'solid-js';
import { createStore, reconcile } from 'solid-js/store';
import { listen } from '@tauri-apps/api/event';
import { createWorkspaceSection } from './workspace-section';
import { createWorkspaceDrop } from './workspace-drop';
import {
  AI_OPEN_SETTINGS_EVENT,
  IMPORT_SOURCE_EVENT,
  chooseDirectory,
  chooseExternalApp,
  chooseImage,
  desktop,
  execute,
  openExternal,
  openViewerWindow,
  revealInFolder,
  takePendingImport,
  watchLibraries,
  type ImportSourceRequest,
} from './api';
import { createRemoteAccess } from './library/remote-access';
import { ConfirmDialog, LibraryDialog, StorageDialog } from './Dialogs';
import ExportDialog from './ExportDialog';
import OriginalExportDialog from './OriginalExportDialog';
import type { ExportRecipe } from './export-presets';
import AssetInspector from './AssetInspector';
import LibrarySidebar, {
  readSidebarCollapsed,
  writeSidebarCollapsed,
  type FolderAction,
} from './LibrarySidebar';
import AppShell from './AppShell';
import LibrariesOverview from './LibrariesOverview';
import BatchDock from './BatchDock';
import { readEditSavePreferences, resolveSaveDestination } from './edit-preferences';
import { computeSuperResExportDims, normalizeRecipe } from './edit/recipe';
import TaskPill from './TaskPill';
import { createTaskCenter } from './tasks';
import { captureIndexMenuTitle, createIndexJobs } from './library/index-jobs';
import { createMarkActions } from './library/mark-actions';
import { createTrashActions } from './library/trash-actions';
import PermanentDeleteDialog, {
  type PermanentDeleteRequest,
} from './library/PermanentDeleteDialog';
import { createSelectionReader } from './library/selection-files';
import { createBatchEdits } from './library/batch-edits';
import { createPregeneration } from './library/pregenerate';
import { createScanCompletion, scanDetail } from './library/scan-result';
import { createCatalogUpdates, createMarkPatcher } from './library/catalog-updates';
import { isOpenShortcut, KEYS } from './keymap';
import { createCatalogReader } from './library/catalog-reader';
import PhotoStatus from './library/PhotoStatus';
import { createGridMemory } from './library/grid-anchor';
import { createLastPlace, savePlace } from './library/last-place';
import { networkLibrary } from './network-path';
import LibraryStart, { LibraryReadError } from './library/LibraryStart';
import { createLibraryDirectory } from './library/library-directory';
import {
  allowsPhotoShortcuts,
  focusDrawer,
  gridMarkShortcut,
  guardOffscreenAction,
  guardPendingSelection,
  onSearchKey,
} from './library/keyboard';
import { createGalleryState, createSelectAll } from './library/gallery-state';
import {
  Banner,
  Button,
  Chip,
  EmptyState,
  IconButton,
  PageHeader,
  Segmented,
  Select,
  Slider,
  Spinner,
  TextInput,
  Toggle,
  Toolbar,
} from './ui';
import type { MenuEntry } from './ui';
import './library/library.css';
import './library/filter-toolbar.css';
import './library/wall.css';
import type { OverviewPick } from './LibraryOverview';
import { resolveOverviewPick } from './overview-model';
import { afterManualFilter, overviewFilterChips } from './overview-selection';
import {
  exportOriginals,
  exportPhotos,
  exportSummary,
  originalExportSummary,
  resolveOriginalExportPlan,
  targetsForOriginalChoice,
  type OriginalExportPlan,
  type OriginalExportTarget,
} from './photo-actions';
import { Thumbnail } from './Thumbnail';
import { gridTier, watchDevicePixelRatio } from './preview-url';
import WorkspaceSlot from './WorkspaceSlot';
import { createWorkBridge } from './workflow/bridge';
import { createBatchNavigation, batchLabel } from './library/batch-navigation';
import { FLAG_LABELS, rejectVisibility } from './library/photo-scope';
import EmptyPhotos from './library/EmptyPhotos';
import { createPhotoActions, createPhotoNavigation } from './library/photo-navigation';
import { createViewerOpening, initialViewerId, type ViewerOpen } from './library/viewer-opening';
import EmbeddedViewer, { loadViewer } from './EmbeddedViewer';
import Icon from './Icon';
import OverflowMenu from './OverflowMenu';
import ContextMenu, { type ContextMenuState } from './ContextMenu';
import JustifiedGrid, { type JustifiedGridApi } from './JustifiedGrid';
import CommandPalette from './CommandPalette';
import type { CommandAction } from './command-palette';
import { CollectionEditorDialog, CollectionPickerDialog } from './library/CollectionDialogs';
import { createCollectionActions } from './library/collection-actions';
import LibraryFilterBar from './library/LibraryFilterBar';
import LibraryViewOptions, { SORT_OPTIONS, sortSelectTitle } from './library/LibraryViewOptions';
import {
  DEFAULT_SORT_CHANGED_EVENT,
  DEFAULT_THUMB_SIZE,
  readDefaultLibrarySort,
  type LibrarySortPreference,
} from './sort-preferences';
import {
  clearLibraryViewPref,
  readGridInfoOpen,
  readLastOriginalExportDir,
  readLibrarySyncPolicy,
  readLibraryViewPref,
  writeGridInfoOpen,
  writeLastOriginalExportDir,
  writeLibraryViewPref,
} from './preferences';
import DateScrubber from './wall/DateScrubber';
import { fitRect, fly } from './zoom-transition';
import { createFeedback, FeedbackStack } from './feedback';
import { COLOR_LABEL_NAMES } from './undo';
import { UpdatePrompt } from './UpdatePanel';
import { updates } from './updates';
import {
  errorMessage,
  isTextEntry,
  type Asset,
  type AssetFacets,
  type AssetIdsResult,
  type AssetListOptions,
  type AssetListResult,
  type Availability,
  type ColorLabel,
  type ColorLabelFilter,
  type FlagFilter,
  type ImportBatch,
  type Library,
  type LibraryFolders,
  type ScanResult,
  type ScanStatus,
  type StorageCheck,
  type StorageConfig,
  type WriteCheck,
  type XmpSyncReport,
} from './model';
import {
  availabilityPresentation,
  libraryLocation,
  variantViewerIds,
  type WorkspaceSection,
  LAST_LIBRARY_KEY,
  pickInitialLibrary,
} from './workspace';
import {
  changedAssetFields,
  mergePendingUpdate,
  needsCatalogReconcile,
  type AssetUpdated,
  type AssetChange,
} from './management-sync';

const WorkPage = lazy(() => import('./workflow/WorkPage'));
const StorageWorkspace = lazy(() => import('./StorageWorkspace'));
const ImportWorkspace = lazy(() => import('./ImportWorkspace'));
const Settings = lazy(() => import('./SettingsWorkspace'));
const LibraryOverview = lazy(() => import('./LibraryOverview'));

type Dialog = 'library' | 'storage' | null;
export default function ManagementApp() {
  const [section, setSection] = createWorkspaceSection();
  const [navigationOpen, setNavigationOpen] = createSignal(false);
  const [compactNavigation, setCompactNavigation] = createSignal(false);
  const [libraries, setLibraries] = createSignal<Library[]>([]);
  const [sources, setSources] = createSignal<StorageConfig[]>([]);
  const [system, setSystem] = createSignal<Record<string, unknown>>();
  const [libraryId, setLibraryId] = createSignal<string>();
  const [assetStore, setAssetStore] = createStore<{ items: Asset[] }>({ items: [] });
  const assets = () => assetStore.items;
  function setAssets(next: Asset[] | ((previous: Asset[]) => Asset[])) {
    setAssetStore(
      'items',
      reconcile(typeof next === 'function' ? next(assets()) : next, { key: 'id' }),
    );
  }
  const [total, setTotal] = createSignal(0);
  const [fileTotal, setFileTotal] = createSignal<number>();
  const initialSort = readDefaultLibrarySort();
  const [defaultSort, setDefaultSort] = createSignal<LibrarySortPreference>(initialSort);
  const [sort, setSort] = createSignal<NonNullable<AssetListOptions['sort_by']>>(
    initialSort.sortBy,
  );
  const [direction, setDirection] = createSignal<NonNullable<AssetListOptions['sort_direction']>>(
    initialSort.direction,
  );
  const [burstStacks, setBurstStacks] = createSignal(readBurstStacks());
  const [expandedStacks, setExpandedStacks] = createSignal<ReadonlySet<string>>(new Set());
  function toggleBurstStacks(next?: boolean) {
    const enabled = next ?? !burstStacks();
    setBurstStacks(enabled);
    if (!enabled) setExpandedStacks(new Set<string>());
    const activeLib = libraryId();
    if (activeLib) writeLibraryViewPref(activeLib, { burstStacks: enabled });
    try {
      localStorage.setItem(BURST_STACKS_KEY, String(enabled));
    } catch {
      /* Preference applies to this session. */
    }
  }
  function chooseSortField(next: NonNullable<AssetListOptions['sort_by']>) {
    setSort(next);
    const activeLib = libraryId();
    if (activeLib) writeLibraryViewPref(activeLib, { sortBy: next });
  }
  function toggleSortDirection() {
    const next = direction() === 'desc' ? 'asc' : 'desc';
    setDirection(next);
    const activeLib = libraryId();
    if (activeLib) writeLibraryViewPref(activeLib, { direction: next });
  }
  function toggleHideRejected(on: boolean) {
    if (rejectsView().locked) return;
    chooseFlag(on ? 'not_reject' : 'any');
    const activeLib = libraryId();
    if (activeLib) writeLibraryViewPref(activeLib, { hideRejected: on });
  }
  function toggleStackExpanded(stackId: string) {
    setExpandedStacks((prev) => {
      const next = new Set(prev);
      if (next.has(stackId)) next.delete(stackId);
      else next.add(stackId);
      return next;
    });
  }
  const {
    selection,
    displayAssets,
    burstByAssetId,
    selectedIds,
    selected,
    indexOf,
    sharedSelectionRating,
    byId: assetById,
  } = createGalleryState(assets, expandedStacks, () => burstStacks() && sort() === 'captured_at');
  const {
    selectedId,
    setSelectedId,
    picked,
    setPicked,
    clearPicked,
    select: selectAsset,
  } = selection;
  const tasks = createTaskCenter();
  const [sidebarCollapsed, setSidebarCollapsed] = createSignal(readSidebarCollapsed());
  function toggleSidebar() {
    const next = !sidebarCollapsed();
    setSidebarCollapsed(next);
    writeSidebarCollapsed(next);
  }
  const [contextMenu, setContextMenu] = createSignal<ContextMenuState>();
  const [query, setQuery] = createSignal('');
  const [rating, setRating] = createSignal(0);
  const [format, setFormat] = createSignal<NonNullable<AssetListOptions['format']>>('all');
  const [flag, setFlag] = createSignal<FlagFilter>('any');
  const [colorLabel, setColorLabel] = createSignal<ColorLabelFilter>('any');
  const [keyword, setKeyword] = createSignal('');
  const [commandPaletteOpen, setCommandPaletteOpen] = createSignal(false);
  const [camera, setCamera] = createSignal('');
  const [lens, setLens] = createSignal('');
  const [capturedFrom, setCapturedFrom] = createSignal('');
  const [capturedTo, setCapturedTo] = createSignal('');

  // A compound/range filter picked from an overview chart, shown as one removable chip.
  const [extra, setExtra] = createSignal<OverviewPick>();
  const [captureIndexRev, setCaptureIndexRev] = createSignal(0);
  const [toolbarWidth, setToolbarWidth] = createSignal(1200);
  const toolbarDensity = createMemo<'wide' | 'medium' | 'narrow'>(() =>
    toolbarWidth() >= 920 ? 'wide' : toolbarWidth() >= 620 ? 'medium' : 'narrow',
  );
  let toolbarObserver: ResizeObserver | undefined;
  function bindLibraryToolbar(el: HTMLDivElement) {
    toolbarObserver?.disconnect();
    if (el.clientWidth > 0) setToolbarWidth(el.clientWidth);
    if (typeof ResizeObserver !== 'undefined') {
      toolbarObserver = new ResizeObserver(() => {
        if (el.clientWidth > 0) setToolbarWidth(el.clientWidth);
      });
      toolbarObserver.observe(el);
    }
  }

  // 照片 shows the grid, 概览 the statistics for the same filter; 选片 opens culling.
  const [view, changeView] = createSignal<'photos' | 'overview'>('photos');
  const setView = (next: 'photos' | 'overview') => {
    if (next !== view()) memory.flush();
    changeView(next);
  };
  // 全部图片库: a card overview of every library, opened from the foot of the sidebar.
  const [allLibraries, setAllLibraries] = createSignal(false);
  // Culling started from a folder waits for that folder's first page.
  const [facets, setFacets] = createSignal<AssetFacets>();
  const [filtersOpen, setFiltersOpen] = createSignal(readFiltersOpen());
  const [thumbSize, setThumbSize] = createSignal(readThumbSize());
  const [devicePixelRatio, setDevicePixelRatio] = createSignal(window.devicePixelRatio || 1);
  const [info, setInfo] = createSignal(readGridInfoOpen());
  function setGridInfo(next: boolean | ((previous: boolean) => boolean)) {
    const resolved = typeof next === 'function' ? next(info()) : next;
    setInfo(resolved);
    writeGridInfoOpen(resolved);
  }
  const [ready, setReady] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  // Stops automatic paging after a failure so a scroll cannot retry in a loop.
  const [autoPagingFailed, setAutoPagingFailed] = createSignal(false);
  // The sentinel near the grid's end is in range. Kept as state, not a one-shot callback, so a
  // page that finishes while the user is already at the end immediately loads the next one.
  const [nearEnd, setNearEnd] = createSignal(false);
  // Intersection reports are asynchronous: a value from before a page landed is stale. Clear it
  // when a load starts and ask the observer for a fresh report when it ends.
  let rearmPaging: (() => void) | undefined;
  createEffect(
    on(loading, (busy) => {
      setNearEnd(false);
      if (!busy) rearmPaging?.();
    }),
  );
  createEffect(() => {
    if (view() === 'photos' && nearEnd() && !loading() && !autoPagingFailed() && catalog.first() + assets().length < total())
      void untrack(() => loadAssets(true));
  });
  const feedback = createFeedback();
  const { busy, setBusy, setError, setNotice, setSyncError, action } = feedback;
  const place = createLastPlace({
    current: libraryId,
    read: (id) => execute<LibraryFolders>('library.folders', { library_id: id }),
    notice: setNotice,
  });
  const { folder, folders, select: setFolder, refresh: refreshFolders } = place;
  const [dialog, setDialog] = createSignal<Dialog>(null);
  const [exportDialogIds, setExportDialogIds] = createSignal<string[] | null>(null);
  const [originalExportPlan, setOriginalExportPlan] = createSignal<OriginalExportPlan | null>(null);
  const [editingSource, setEditingSource] = createSignal<StorageConfig>();
  const [editingLibrary, setEditingLibrary] = createSignal<Library>();
  const [removing, setRemoving] = createSignal<
    { kind: 'library'; item: Library } | { kind: 'source'; item: StorageConfig }
  >();
  const removalReferences = createMemo(() =>
    removing()?.kind === 'source'
      ? libraries().filter((library) => library.storage_id === removing()?.item.id)
      : [],
  );
  const [librarySource, setLibrarySource] = createSignal<StorageConfig>();
  const [libraryPrefix, setLibraryPrefix] = createSignal('');
  const [libraryRoot, setLibraryRoot] = createSignal<string>();
  const [overlay, setOverlay] = createSignal<ViewerOpen>();
  // The photo the in-window viewer shows, so closing zooms back to its tile.
  let viewerCurrent: string | undefined;
  let fileInput!: HTMLInputElement;
  let searchInput: HTMLInputElement | undefined;
  let navigationButton: HTMLButtonElement | undefined;
  let navigationElement: HTMLElement | undefined;
  let collectionScroll: HTMLDivElement | undefined;
  let photoGrid: JustifiedGridApi | undefined;
  const revisions = new Map<string, number>();
  const recentUpdates = createCatalogUpdates();
  const pendingUpdates = new Map<string, AssetUpdated>();
  const dirtyLibraries = new Set<string>();
  let drainingUpdates = false;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  let registeringListener = false;
  let openAfterImport = false;
  const visibleLibraries = createMemo(() => libraries().filter((library) => !library.hidden));
  const removableLibraries = createMemo(() =>
    visibleLibraries().filter((library) => library.removable),
  );
  const currentLibrary = createMemo(() =>
    libraries().find((library) => library.id === libraryId()),
  );
  const batchNav = createBatchNavigation({
    library: libraryId,
    options: listOptions,
    read: (id) => execute<ImportBatch[]>('import.batches', { library_id: id }),
    enter: (library) => enterLibrary(library, true, true),
    overview: () => setView('overview'),
    cull: () => viewer.afterLoad(),
    unfiltered: () => {
      place.scopeRoot();
      setCollectionId('');
      clearSearchAndFilters();
    },
    imported: (library) => {
      work.invalidate();
      dirtyLibraries.add(library.id);
      void refreshLibraries();
      if (libraryId() !== library.id) return;
      setCaptureIndexRev((value) => value + 1);
      void loadFacets(library.id);
      void collectionActions.refreshCollections(library.id);
      void collectionActions.refreshKeywords(library.id);
      if (section() === 'libraries' && !allLibraries()) catalog.changed(loading());
    },
  });
  const { list: batches, id: batchId, select: setBatchId } = batchNav;
  const collectionActions = createCollectionActions({
    library: libraryId,
    selected: selectedIds,
    active: () => section() === 'libraries' && !allLibraries() && view() === 'photos',
    afterSelection: (apply) => selectAllMatching.afterSelection(apply),
    clearFolder: (fromBatch) => {
      work.leaveScope();
      place.scopeRoot();
      if (fromBatch) {
        setQuery('');
        clearAllFilters();
      } else setBatchId('');
    },
    refreshGrid: () => catalog.refresh(),
    execute,
    notice: setNotice,
    error: setError,
  });
  const {
    collections,
    keywords: libraryKeywords,
    collectionId,
    setCollectionId,
    activeCollection,
    editor: collectionEditor,
    picker: collectionPicker,
  } = collectionActions;
  onCleanup(collectionActions.reset);
  const filtered = () =>
    !!(
      query() ||
      rating() ||
      format() !== 'all' ||
      flag() !== 'any' ||
      colorLabel() !== 'any' ||
      keyword() ||
      (batchId() && !work.boundBatch()) ||
      camera() ||
      lens() ||
      capturedFrom() ||
      capturedTo() ||
      extra()
    );
  const [detail, { mutate: mutateDetail, refetch: refetchDetail }] = createResource(
    () => info() && section() === 'libraries' && selected()?.id,
    async (id): Promise<{ asset: Asset | null; error: string }> => {
      const updates = recentUpdates.capture();
      try {
        const fetched = await execute<Asset>('asset.get', { id });
        return {
          asset: {
            ...marks.overlay(updates.apply(fetched)),
            preview_revision: revisions.get(id) ?? fetched.preview_revision,
          },
          error: '',
        };
      } catch (e) {
        return { asset: null, error: errorMessage(e) };
      } finally {
        updates.release();
      }
    },
  );
  const remoteAccess = createRemoteAccess(
    currentLibrary,
    (id, expected_revision) => execute<StorageCheck>('storage.check', { id, expected_revision }),
    updateSource,
    setError,
  );
  const checkingSourceIds = remoteAccess.checking;
  const directory = createLibraryDirectory({
    read: () => execute<Library[]>('library.list'),
    current: libraries,
    accept: setLibraries,
    error: setError,
  });
  const refreshLibraries = directory.reload;
  async function refreshSources() {
    try {
      setSources(await execute<StorageConfig[]>('storage.list'));
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  function updateSource(source: StorageConfig) {
    setSources((previous) => [...previous.filter((item) => item.id !== source.id), source]);
    if (source.connected !== undefined || source.availability) {
      const nextAvailability: Availability =
        source.availability ?? (source.connected ? 'online' : 'unchecked');
      if (nextAvailability !== 'unchecked') {
        setLibraries((previous) =>
          previous.map((library) =>
            library.storage_id === source.id
              ? {
                  ...library,
                  connected: nextAvailability === 'online',
                  availability: nextAvailability,
                }
              : library,
          ),
        );
      }
    }
  }
  createEffect(
    on(visibleLibraries, () => {
      if (section() === 'libraries' && ready()) untrack(openInitialLibrary);
    }),
  );
  async function boot() {
    const results = await Promise.allSettled([
      execute<StorageConfig[]>('storage.list'),
      execute<Record<string, unknown>>('system.info'),
      refreshLibraries(),
    ]);
    const initialSources = results[0].status === 'fulfilled' ? results[0].value : [];
    if (results[0].status === 'fulfilled') setSources(initialSources);
    else setError(errorMessage(results[0].reason));
    if (results[1].status === 'fulfilled') setSystem(results[1].value);
    setReady(true);
    if (section() === 'libraries') openInitialLibrary();
  }
  function listOptions(): AssetListOptions {
    return work.protect({
      library_id: libraryId(),
      query: query().trim() || undefined,
      rating: rating() || undefined,
      format: format(),
      flag: flag() === 'any' ? undefined : flag(),
      color_label: colorLabel() === 'any' ? undefined : colorLabel(),
      keyword: keyword() || undefined,
      collection_id: collectionId() || undefined,
      import_batch_id: batchId() || undefined,
      camera: camera() || undefined,
      lens: lens() || undefined,
      captured_from: capturedFrom() || undefined,
      captured_to: capturedTo() || undefined,
      folder: folder() || undefined,
      ...extra()?.options,
      sort_by: sort(),
      sort_direction: direction(),
    });
  }
  const work = createWorkBridge({
    desktop,
    section,
    libraries: visibleLibraries,
    current: currentLibrary,
    options: listOptions,
    navigate,
    enter: (library) => enterLibrary(library, true, true),
    folder: place.scopeRoot,
    clear: () => clearSearchAndFilters(),
    openBatch: batchNav.open,
    photos: () => setView('photos'),
    apply: applyOverviewPick,
    cull: () => viewer.afterLoad(),
    preview: (id) => void viewer.open({ id }, [id], { useLibraryQueue: true }),
    undo: () => void feedback.requestUndo(),
    error: setError,
  });
  const memory = createGridMemory({
    grid: () => photoGrid,
    visible: displayAssets,
    all: assets,
    place,
    query: listOptions,
    active: () => section() === 'libraries' && view() === 'photos' && !allLibraries() && !overlay(),
  });
  const catalog = createCatalogReader({
    memory,
    busy: loading,
    active: () => section() === 'libraries' && !allLibraries() && ready(),
    list: listOptions,
    items: assets,
    setItems: setAssets,
    setTotal,
    setFileTotal,
    read: (options) => execute<AssetListResult>('asset.list', { ...options }),
    ids: (options) => execute<AssetIdsResult>('asset.ids', { ...options }),
    selection,
    loading: setLoading,
    stopPaging: setAutoPagingFailed,
    updates: recentUpdates,
    overlay: (item) =>
      marks.overlay({ ...item, preview_revision: revisions.get(item.id) ?? item.preview_revision }),
    scroller: () => collectionScroll,
    error: setError,
    dirty: dirtyLibraries,
  });
  const loadAssets = catalog.load;
  function closeNavigation() {
    const wasOpen = navigationOpen();
    setNavigationOpen(false);
    if (wasOpen && compactNavigation()) navigationButton?.focus();
  }
  function navigate(next: WorkspaceSection) {
    memory.flush();
    setSection(next);
    closeNavigation();
    setError('');
    setNotice('');
    setAllLibraries(false);
    if (next === 'libraries') openInitialLibrary();
  }
  function openInitialLibrary() {
    const list = visibleLibraries();
    if (libraryId() && list.some((library) => library.id === libraryId())) return;
    let last: string | null = null;
    try {
      last = localStorage.getItem(LAST_LIBRARY_KEY);
    } catch {
      /* No saved choice. */
    }
    const pick = pickInitialLibrary(list, last);
    if (pick) enterLibrary(pick, true);
    else {
      catalog.reset();
      collectionActions.reset();
      setLibraryId(undefined);
      setAssets([]);
      setInfo(false);
      setLoading(false);
    }
  }
  function enterLibrary(library: Library, restoring = false, rootOnly = false) {
    memory.flush();
    work.leaveScope();
    if (!restoring) remoteAccess.allow(library);
    closeNavigation();
    setAllLibraries(false);
    try {
      localStorage.setItem(LAST_LIBRARY_KEY, library.id);
    } catch {
      /* Only affects which library opens next time. */
    }
    viewer.cancel();
    catalog.reset();
    const preferredSort = readDefaultLibrarySort();
    const libPref = readLibraryViewPref(library.id);
    setDefaultSort(preferredSort);
    setSort(libPref.sortBy ?? preferredSort.sortBy);
    setDirection(libPref.direction ?? preferredSort.direction);
    setBurstStacks(libPref.burstStacks ?? readBurstStacks());
    setAssets([]);
    setTotal(0);
    selection.reset(undefined);
    setQuery('');
    setRating(0);
    setFormat('all');
    setFlag(libPref.hideRejected ? 'not_reject' : 'any');
    setColorLabel('any');
    setKeyword('');
    collectionActions.reset();
    setExpandedStacks(new Set<string>());
    batchNav.reset();
    place.enter(library.id, rootOnly);
    setExtra(undefined);
    setView('photos');
    clearMetadataFilters();
    setFacets(undefined);
    void loadFacets(library.id);
    void collectionActions.refreshCollections(library.id);
    void collectionActions.refreshKeywords(library.id);
    setInfo(readGridInfoOpen());
    const sameLibrary = libraryId() === library.id;
    setLibraryId(library.id);
    if (sameLibrary) void refreshFolders();
    if (desktop) {
      void indexJobs.capture.probe(library);
      scheduleQuickSync(library, 'open');
      void batchNav.refresh(library.id);
    }
    setSection('libraries');
    setError('');
    setNotice('');
  }
  function toggleFilters() {
    const next = !filtersOpen();
    setFiltersOpen(next);
    try {
      localStorage.setItem(FILTERS_OPEN_KEY, String(next));
    } catch {
      // The choice still applies for this session.
    }
  }
  const rejectsView = createMemo(() => rejectVisibility(listOptions()));
  const clearSearchAndFilters = () => updateTogether(() => {
    setQuery('');
    clearAllFilters();
  });
  const FORMAT_LABELS: Record<string, string> = {
    photo: '仅照片',
    video: '视频',
    raw: 'RAW',
    jpeg: 'JPEG',
  };
  /** Active filters as removable chips, so a closed panel never hides what is applied. */
  const activeFilters = createMemo(() => {
    const chips: { label: string; clear: () => void }[] = [];
    if (rating())
      chips.push({ label: `${'★'.repeat(rating())} 及以上`, clear: () => setRating(0) });
    if (flag() !== 'any')
      chips.push({ label: FLAG_LABELS[flag()] || flag(), clear: () => setFlag('any') });
    if (colorLabel() !== 'any')
      chips.push({
        label: COLOR_LABEL_NAMES[colorLabel() as ColorLabel] || colorLabel(),
        clear: () => setColorLabel('any'),
      });
    if (format() !== 'all')
      chips.push({
        label: FORMAT_LABELS[format()] || format().toUpperCase(),
        clear: () => setFormat('all'),
      });
    if (camera()) chips.push({ label: camera(), clear: () => setCamera('') });
    if (lens()) chips.push({ label: lens(), clear: () => setLens('') });
    if (keyword()) chips.push({ label: `关键词：${keyword()}`, clear: () => setKeyword('') });
    if (capturedFrom() || capturedTo())
      chips.push({
        label: `${capturedFrom() || '…'} – ${capturedTo() || '…'}`,
        clear: () => {
          setCapturedFrom('');
          setCapturedTo('');
        },
      });
    const activeBatch = batchNav.active();
    if (batchId()) chips.push({
      label: activeBatch ? `导入 · ${batchLabel(activeBatch)}` : '本次导入',
      clear: () => setBatchId(''),
    });
    chips.push(...overviewFilterChips(extra(), setExtra));
    return chips;
  });
  function chooseRating(next: number) {
    setExtra(afterManualFilter(extra(), 'rating'));
    setRating(next);
  }
  function chooseFlag(next: FlagFilter) {
    setExtra(afterManualFilter(extra(), 'flag'));
    setFlag(next);
  }
  function applyOverviewPick(pick: OverviewPick) {
    const patch = resolveOverviewPick(pick, extra(), listOptions());
    if (patch.flag !== undefined) setFlag(patch.flag);
    if (patch.rating !== undefined) setRating(patch.rating);
    if (patch.camera !== undefined) setCamera(patch.camera);
    if (patch.lens !== undefined) setLens(patch.lens);
    if (patch.capturedFrom !== undefined) setCapturedFrom(patch.capturedFrom);
    if (patch.capturedTo !== undefined) setCapturedTo(patch.capturedTo);
    if (patch.extra === null) setExtra(undefined);
    else if (patch.extra !== undefined) setExtra(patch.extra);
  }
  function clearAllFilters() {
    setRating(0);
    setFlag('any');
    setColorLabel('any');
    setKeyword('');
    setFormat('all');
    setBatchId(work.boundBatch());
    setExtra(undefined);
    clearMetadataFilters();
  }
  function clearMetadataFilters() {
    setCamera('');
    setLens('');
    setCapturedFrom('');
    setCapturedTo('');
  }
  async function loadFacets(id: string) {
    try {
      const result = await execute<AssetFacets>('asset.facets', { library_id: id });
      if (libraryId() === id) setFacets(result);
    } catch {
      // Filters stay usable without suggestions; the date inputs still work.
    }
  }
  async function relocateLibrary(library: Library) {
    const root = desktop ? await chooseDirectory(`重新定位“${library.name}”目录`) : null;
    if (!root) return;
    await action(`正在重定位 ${library.name}…`, async () => {
      const updated = await execute<Library>('library.relocate', { id: library.id, root });
      setLibraries((list) => list.map((item) => (item.id === updated.id ? updated : item)));
      if (libraryId() === updated.id) {
        await loadAssets();
        void refreshFolders();
      }
      setNotice(`已将“${updated.name}”重新关联至 ${updated.root}，历史标记与精选集完整保留。`);
    });
  }
  function newLibrary(source?: StorageConfig, prefix = '', root?: string) {
    setEditingLibrary(undefined);
    setLibrarySource(source);
    setLibraryPrefix(prefix);
    setLibraryRoot(root);
    setDialog('library');
  }
  const drop = createWorkspaceDrop({
    section, libraries, action,
    blocked: () => !!(dialog() || removing() || busy() || overlay() || work.active() || work.draft()),
    enter: enterLibrary,
    create: (root) => newLibrary(undefined, '', root),
    open: openViewerWindow,
    notice: setNotice,
    error: setError,
  });
  function editLibrary(library: Library) {
    setEditingLibrary(library);
    setLibrarySource(undefined);
    setLibraryPrefix('');
    setDialog('library');
  }
  async function removeItem() {
    const target = removing();
    if (!target) return;
    await execute(target.kind === 'library' ? 'library.remove' : 'storage.remove', {
      id: target.item.id,
      ...(target.kind === 'source' && { expected_revision: target.item.revision }),
    });
    if (target.kind === 'library') {
      savePlace(target.item.id);
      setLibraries((items) => items.filter((item) => item.id !== target.item.id));
      if (libraryId() === target.item.id) navigate('libraries');
    } else setSources((items) => items.filter((item) => item.id !== target.item.id));
    setNotice(`已移除 ${target.item.name}，原始文件保持不变。`);
  }
  function editSource(source?: StorageConfig) {
    setEditingSource(source);
    setDialog('storage');
  }
  /** Copies original files untouched (direct when unambiguous RAW/JPEG; prompts when paired or mixed). */
  async function executeOriginalExport(targets: OriginalExportTarget[]) {
    if (!targets.length || tasks.isRunning('export')) return;
    const directory = desktop
      ? await chooseDirectory('选择原片导出文件夹', readLastOriginalExportDir())
      : '';
    if (desktop && !directory) return;
    if (directory) writeLastOriginalExportDir(directory);
    setError('');
    setNotice('');
    try {
      const result = await tasks.run(
        {
          kind: 'export',
          title: `导出 ${targets.length} 个原片`,
          processed: 0,
          total: targets.length,
        },
        ({ progress }) =>
          exportOriginals(targets, directory ?? '', (done, count) =>
            progress({ processed: done, total: count, detail: `${done} / ${count}` }),
          ),
        (res) =>
          `已导出 ${res.exported} 个原片${res.failures.length ? `，${res.failures.length} 个失败` : ''}`,
      );
      const summary = originalExportSummary(result, directory ?? '', desktop);
      if (summary.error) setError(summary.error);
      else setNotice(summary.notice!);
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  const selectionFiles = createSelectionReader(listOptions, assetById, (params) =>
    execute<AssetListResult>('asset.list', { ...params }),
  );
  async function exportSelection(ids = selectedIds()) {
    if (!ids.length || tasks.isRunning('export')) return;
    setError('');
    try {
      const plan = await resolveOriginalExportPlan(ids, await selectionFiles(ids));
      if (!plan.allTargets.length) return;
      if (plan.needsFormatChoice) {
        setOriginalExportPlan(plan);
        return;
      }
      await executeOriginalExport(plan.allTargets);
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function exportWithRecipe(
    ids: string[],
    recipe: ExportRecipe,
    directory: string,
    createParentDir = false,
  ) {
    if (!ids.length || tasks.isRunning('export')) return;
    setError('');
    setNotice('');
    try {
      const result = await tasks.run(
        {
          kind: 'export',
          title: `导出成片 ${ids.length} 张`,
          processed: 0,
          total: ids.length,
        },
        async ({ progress }) =>
          exportPhotos(
            ids,
            directory,
            await selectionFiles(ids),
            (done, count) =>
              progress({ processed: done, total: count, detail: `${done} / ${count}` }),
            recipe,
            createParentDir,
          ),
        (res) =>
          `已导出 ${res.exported} 张${res.failures.length ? `，${res.failures.length} 张失败` : ''}`,
      );
      setExportDialogIds(null);
      const summary = exportSummary(result, directory, desktop);
      if (summary.error) setError(summary.error);
      else setNotice(summary.notice!);
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function syncXmp(
    mode: 'write' | 'read',
    target: { ids?: string[]; libraryId?: string; label?: string },
  ) {
    if (tasks.isRunning('xmp', target.libraryId)) return;
    const payload = target.libraryId ? { library_id: target.libraryId } : { ids: target.ids ?? [] };
    const title =
      mode === 'write'
        ? `写入 .xmp 伴随文件${target.label ? `（${target.label}）` : ''}`
        : `读取 .xmp 伴随文件${target.label ? `（${target.label}）` : ''}`;
    setError('');
    try {
      const report = await tasks.run(
        {
          kind: 'xmp',
          libraryId: target.libraryId,
          title,
          detail: mode === 'write' ? '正在同步标记到 .xmp…' : '正在检查 .xmp 伴随变更…',
        },
        () =>
          execute<XmpSyncReport>(mode === 'write' ? 'asset.xmp.write' : 'asset.xmp.read', payload),
        (res) =>
          mode === 'read'
            ? res.updated
              ? `已同步 ${res.updated} 张照片`
              : '无新增变更'
            : `已写入 ${res.written ?? 0} 个文件`,
      );
      if (mode === 'read') {
        const now = Date.now();
        if (target.ids?.length) {
          for (const id of target.ids) {
            revisions.set(id, now);
            recentUpdates.delete(id);
          }
        } else {
          recentUpdates.clear();
        }
        if (!target.libraryId || target.libraryId === libraryId()) {
          await loadAssets(false, true);
          if (selectedId()) void refetchDetail();
        }
        setNotice(
          report.updated
            ? `已从 .xmp 同步 ${report.updated} 张照片的标记与裁剪。`
            : '未检测到新的 .xmp 伴随变更。',
        );
      } else {
        setNotice(
          `已写入 ${report.written ?? 0} 个 .xmp 伴随文件${target.label ? `（${target.label}）` : ''}。`,
        );
      }
      if (report.errors.length) {
        setError(
          report.errors
            .slice(0, 3)
            .map((item) => `${item.path}：${item.message}`)
            .join('\n'),
        );
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  const [permanentDelete, setPermanentDelete] = createSignal<PermanentDeleteRequest | null>(null);
  const { canTrash, trashSelection } = createTrashActions({
    library: currentLibrary,
    ids: selectedIds,
    items: assets,
    setItems: setAssets,
    list: listOptions,
    selection,
    total,
    setTotal,
    fileTotal,
    setFileTotal,
    busy,
    setBusy,
    error: setError,
    notice: setNotice,
    confirmPermanent: setPermanentDelete,
    history: feedback.history,
    clear: feedback.clearMessages,
    focus: focusThumbnail,
    beforeWrite: () => marks.settled(),
    reload: () => loadAssets(false, true),
    refreshFolders: () => {
      collectionActions.membershipChanged();
      return refreshFolders();
    },
    cancelRead: catalog.cancel,
    active: () => !disposed && section() === 'libraries' && !allLibraries() && !overlay(),
  });
  const { batchAutoBusy, batchAutoEdits, batchPasteEdits, batchResetEdits } = createBatchEdits({
    selected: selectedIds,
    library: libraryId,
    files: selectionFiles,
    execute,
    history: feedback.history,
    refresh: () => loadAssets(false, true),
    error: setError,
    notice: setNotice,
  });

  const indexJobs = createIndexJobs({
    tasks,
    current: libraryId,
    error: setError,
    notice: setNotice,
    refresh(id) {
      setCaptureIndexRev((v) => v + 1);
      if (libraryId() === id) {
        catalog.refresh();
        if (info()) void refetchDetail();
      } else dirtyLibraries.add(id);
    },
  });

  function reconnectLibrarySource(library: Library) {
    if (!library.storage_id || !library.source_kind || library.source_kind === 'local') return;
    const target =
      sources().find((item) => item.id === library.storage_id) ??
      ({
        id: library.storage_id,
        name: library.source_name || library.name,
        kind: library.source_kind,
        endpoint: library.source_endpoint || '',
      } as StorageConfig);
    editSource(target);
  }

  function handleWriteChecked(library: Library, check: WriteCheck) {
    setLibraries((previous) =>
      previous.map((item) =>
        item.id === library.id ? { ...item, write_capability: check.write_capability } : item,
      ),
    );
    if (
      library.storage_id &&
      (!library.source_prefix || check.write_capability === 'unsupported')
    ) {
      setSources((previous) =>
        previous.map((item) =>
          item.id === library.storage_id
            ? {
                ...item,
                write_capability: check.write_capability,
              }
            : item,
        ),
      );
    }
  }

  async function retryLibraryConnection(library: Library) {
    if (library.storage_id && library.source_kind && library.source_kind !== 'local') {
      const target =
        sources().find((item) => item.id === library.storage_id) ??
        ({
          id: library.storage_id,
          revision: library.source_revision,
          name: library.source_name || library.name,
          kind: library.source_kind,
          endpoint: library.source_endpoint || '',
        } as StorageConfig);
      await remoteAccess.verify(target);
    }
    await refreshLibraries();
  }

  const pregeneration = createPregeneration(tasks, () => gridTier(thumbSize(), devicePixelRatio()));
  const finishScan = createScanCompletion({
    current: libraryId,
    invalidate: work.invalidate,
    refreshLibraries,
    membershipChanged: collectionActions.membershipChanged,
    loadFacets,
    reload: (preserve) => loadAssets(false, preserve),
    pregenerate: pregeneration.start,
    notice: setNotice,
  });
  const quickSyncTimestamps = new Map<string, number>();
  const quickSyncInFlight = new Set<string>();
  const LOCAL_QUICK_SYNC_COOLDOWN_MS = 60_000;
  const REMOTE_QUICK_SYNC_COOLDOWN_MS = 10 * 60_000;
  function scheduleQuickSync(target: Library | undefined, reason: 'open' | 'focus') {
    if (!desktop || !target || disposed) return;
    if (target.availability && target.availability !== 'online') return;
    if (tasks.isRunning('scan', target.id) || quickSyncInFlight.has(target.id)) return;
    const remote = networkLibrary(target);
    const policy = readLibrarySyncPolicy(target.id, undefined, remote);
    if (policy === 'manual') return;
    if (policy === 'on_open' && reason === 'focus') return;
    if (remote && (reason === 'focus' || remoteAccess.cachedOnly())) return;
    const cooldown = remote ? REMOTE_QUICK_SYNC_COOLDOWN_MS : LOCAL_QUICK_SYNC_COOLDOWN_MS;
    const now = Date.now();
    const last = quickSyncTimestamps.get(target.id) ?? 0;
    if (now - last < cooldown) return;
    quickSyncTimestamps.set(target.id, now);
    quickSyncInFlight.add(target.id);
    void execute<ScanResult>('library.scan_quick', { library_id: target.id })
      .then((res) => {
        if (!disposed && res) return finishScan(target, res, 'auto');
      })
      .catch(() => {
        /* Silent: manual scan remains available if quick sync is unsupported or offline. */
      })
      .finally(() => {
        quickSyncInFlight.delete(target.id);
      });
  }
  async function scan(library: Library) {
    if (tasks.isRunning('scan', library.id)) return;
    setError('');
    try {
      const result = await tasks.run(
        {
          kind: 'scan',
          libraryId: library.id,
          title: `扫描 ${library.name}`,
          detail: '正在发现文件…',
          cancelLabel: `停止扫描 ${library.name}`,
          onCancel: () => {
            void execute('library.scan.cancel', { library_id: library.id }).catch(() => {});
          },
        },
        async ({ progress }) => {
          let stopped = false;
          let lastIndexedSeen = 0;
          let lastLiveRefreshAt = 0;
          const poll = async () => {
            if (stopped) return;
            try {
              const status = await execute<ScanStatus>('library.scan.status', {
                library_id: library.id,
              });
              if (stopped || !status.active || !status.progress) return;
              const p = status.progress;
              const folderPart = p.current_folder ? ` · ${p.current_folder}` : '';
              const detail = status.cancelling
                ? '正在安全停止扫描…'
                : p.phase === 'discovering'
                  ? `发现 ${p.discovered} 个文件${folderPart}`
                  : p.phase === 'finalizing'
                    ? '正在整理移动与缺失文件…'
                    : p.total > 0
                      ? `已索引 ${p.indexed} 项${folderPart}`
                      : `已扫描 ${p.processed} 项 · 索引 ${p.indexed} 项${folderPart}`;
              progress({
                processed: p.phase === 'discovering' ? undefined : p.processed,
                total: p.total > 0 ? p.total : undefined,
                detail,
                cancelling: status.cancelling || undefined,
              });
              // Progressive grid refresh ("边扫边看图") while viewing this library grid.
              const now = Date.now();
              if (
                p.indexed > lastIndexedSeen &&
                now - lastLiveRefreshAt >= 2000 &&
                library.id === libraryId() &&
                section() === 'libraries' &&
                !overlay()
              ) {
                lastIndexedSeen = p.indexed;
                lastLiveRefreshAt = now;
                catalog.refresh();
                void refreshLibraries();
              }
            } catch {
              /* Ignore when running against simplified mocks without scan status. */
            }
          };
          const timer = setInterval(() => void poll(), 400);
          try {
            return await execute<ScanResult>('library.scan', {
              library_id: library.id,
            });
          } finally {
            stopped = true;
            clearInterval(timer);
            void refreshLibraries();
          }
        },
        scanDetail,
      );
      await finishScan(library, result, 'manual');
      if (result.errors.length)
        setError(
          result.errors
            .slice(0, 3)
            .map((item) => `${item.path}：${item.message}`)
            .join('\n'),
        );
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function scanReboundLibrary(library: Library) {
    setAssets([]);
    setTotal(0);
    setFileTotal(undefined);
    selection.reset(undefined);
    setInfo(false);
    mutateDetail({ asset: null, error: '' });
    await catalog.whileScanning(() => scan(library));
  }
  function replaceAsset(asset: Asset, change?: AssetChange) {
    const previous =
      assetById().get(asset.id) ||
      (detail()?.asset?.id === asset.id ? detail()?.asset || undefined : undefined);
    change ||= changedAssetFields(previous, asset) || (!previous ? 'refresh' : undefined);
    if (change === 'crop' || change === 'edit' || change === 'refresh')
      revisions.set(asset.id, asset.preview_revision || Date.now());
    asset = marks.overlay({
      ...asset,
      preview_revision: revisions.get(asset.id) ?? asset.preview_revision,
    });
    const reconcileList = needsCatalogReconcile(listOptions(), change, previous, asset);
    collectionActions.assetChanged(previous, asset, change);
    if (change) work.assetChanged(change);
    if (change && view() === 'overview') setCaptureIndexRev((v) => v + 1);
    recentUpdates.record(asset);
    setAssets((items) =>
      items.map((item) =>
        item.id === asset.id ? { ...asset, variants: asset.variants ?? item.variants } : item,
      ),
    );
    if (asset.id === selectedId()) mutateDetail({ asset, error: '' });
    return reconcileList;
  }
  async function acceptAsset(asset: Asset, change?: AssetChange) {
    if (replaceAsset(asset, change) && libraryId()) dirtyLibraries.add(libraryId()!);
    // Keep a failed membership/order reconciliation pending even after the
    // asset fields themselves have already been patched successfully.
    if (libraryId() && dirtyLibraries.has(libraryId()!)) await loadAssets(false, true);
  }
  const marks = createMarkActions({
    ids: selectedIds,
    list: listOptions,
    get: (id) => assetById().get(id),
    execute,
    history: feedback.history,
    hud: (label, icon) => feedback.hud.show(label, icon),
    notice: setNotice,
    error: setError,
    patch: createMarkPatcher({
      items: assets,
      current: () => detail()?.asset,
      row: (index, value) => setAssetStore('items', index, value),
      detail: (asset) => mutateDetail({ asset, error: '' }),
      updates: recentUpdates,
    }),
    reload: () => loadAssets(false, true),
    refreshCounts: collectionActions.markChanged,
    onSettled: work.marksChanged,
  });
  const { markSelection, rate, setInspectorColorLabel } = marks;
  async function onInspectorKeywordsUpdated(assetId: string, keywords: string[]) {
    const inspected = detail()?.asset;
    const target = inspected?.id === assetId ? inspected : assetById().get(assetId);
    if (!target) return;
    await acceptAsset({ ...target, keywords }, 'keywords');
  }
  function executeCommand(command: CommandAction) {
    switch (command.type) {
      case 'all-libraries':
        setSection('libraries');
        setAllLibraries(true);
        break;
      case 'select-library': {
        const target = libraries().find((item) => item.id === command.libraryId);
        if (target) enterLibrary(target);
        break;
      }
      case 'library-overview':
        setSection('libraries');
        setAllLibraries(false);
        setView('overview');
        break;
      case 'open-import':
        navigate('cards');
        break;
      case 'open-workflow':
        work.back();
        break;
      case 'open-storage':
        navigate('sources');
        break;
      case 'open-settings': {
        const tabMap = {
          general: 'settings-appearance',
          appearance: 'settings-appearance',
          browsing: 'settings-browsing',
          shortcuts: 'settings-shortcuts',
          edit: 'settings-edit',
          cache: 'settings-cache',
          ai: 'settings-ai',
          about: 'settings-about',
        } as const;
        history.replaceState(null, '', `#${tabMap[command.section]}`);
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        navigate('settings');
        break;
      }
      case 'select-collection':
        setSection('libraries');
        setAllLibraries(false);
        place.scopeRoot();
        setBatchId('');
        setCollectionId(command.collectionId);
        setView('photos');
        break;
      case 'create-collection':
        if (libraryId()) collectionActions.edit(command.kind);
        break;
      case 'select-folder':
        setSection('libraries');
        setAllLibraries(false);
        setCollectionId('');
        setBatchId('');
        setFolder(command.path);
        setView('photos');
        break;
      case 'filter-flag':
        setSection('libraries');
        setAllLibraries(false);
        setView('photos');
        chooseFlag(command.flag);
        break;
      case 'filter-rating':
        setSection('libraries');
        setAllLibraries(false);
        setView('photos');
        chooseRating(command.rating ?? 0);
        break;
      case 'filter-color':
        setSection('libraries');
        setAllLibraries(false);
        setView('photos');
        setColorLabel(command.colorLabel);
        break;
      case 'clear-filters':
        setQuery('');
        clearAllFilters();
        break;
      case 'toggle-burst-stacks':
        toggleBurstStacks();
        break;
    }
  }
  async function resetCrop() {
    if (!selected()) return;
    const id = selected()!.id;
    await action('重置裁剪…', async () =>
      acceptAsset(await execute<Asset>('asset.reset_crop', { id }), 'crop'),
    );
  }
  async function refreshOriginal() {
    const id = selected()?.id;
    if (!id || !desktop || busy()) return;
    await action('正在重新读取原图…', async () => {
      await acceptAsset(
        {
          ...(await execute<Asset>('asset.refresh', { id })),
          preview_revision: Date.now(),
        },
        'refresh',
      );
      setNotice('已重新读取原图，评级与裁剪配方已保留。');
    });
  }
  function tileImage(id: string) {
    return collectionScroll?.querySelector<HTMLImageElement>(
      `[data-asset-id="${CSS.escape(id)}"] img:not([style*="hidden"])`,
    );
  }
  const viewer = createViewerOpening({
    desktop,
    list: listOptions,
    items: assets,
    total,
    selected,
    view,
    active: () => section() === 'libraries' && !allLibraries() && !overlay(),
    pending: () => catalog.changing() || (loading() && !assets().length),
    failed: () => !!catalog.failure(),
    empty: () => setNotice('当前范围内没有可选的照片。'),
    inlineLimit: () => setNotice('所选照片超过独立窗口上限，已在当前窗口打开全部所选照片。'),
    inline: showOverlay,
    native: (request) => action('正在打开查看窗口…', async () => {
      await openViewerWindow(request.id, request.ids, request);
    }),
  });
  const { open: openAsset, start: startCulling } = viewer;
  function showOverlay(asset: ViewerOpen) {
    memory.flush();
    viewerCurrent = initialViewerId(asset);
    const image = viewerCurrent && view() === 'photos' ? tileImage(viewerCurrent) : undefined;
    setOverlay(asset);
    if (image)
      void loadViewer()
        .then(() => {
          if (!image.isConnected || overlay()?.id !== asset.id) return;
          fly(image, image.getBoundingClientRect(), () => {
            const wrapRect = document
              .querySelector('.viewer-overlay .photo-wrap')
              ?.getBoundingClientRect();
            if (wrapRect && wrapRect.width >= 2 && wrapRect.height >= 2) return wrapRect;
            const stage = document
              .querySelector('.viewer-overlay .photo-stage')
              ?.getBoundingClientRect();
            return stage && fitRect(stage, image.naturalWidth / Math.max(1, image.naturalHeight));
          });
        })
        .catch(() => {
          /* EmbeddedViewer presents the loading error in place. */
        });
  }
  const photoNavigation = createPhotoNavigation({
    options: listOptions,
    first: catalog.first,
    total,
    items: assets,
    visible: displayAssets,
    active: () => !disposed && !overlay() && section() === 'libraries' && !allLibraries() && view() === 'photos',
    locate: catalog.locate,
    current: setSelectedId,
    select: (id) => selectAsset(id),
    focus: focusThumbnail,
  });
  function closeOverlay() {
    const id = viewerCurrent;
    const photo = document.querySelector<HTMLImageElement>('.viewer-overlay .main-photo');
    const from = photo?.getBoundingClientRect();
    setOverlay(undefined);
    document.title = 'Lumen';
    if (!id) return;
    void photoNavigation.returned(id);
    if (photo && from) fly(photo, from, () => tileImage(id)?.getBoundingClientRect());
  }
  async function openFile() {
    if (!desktop) {
      openAfterImport = true;
      fileInput.click();
      return;
    }
    await action('正在打开影像…', async () => {
      const path = await chooseImage();
      if (!path) return;
      const asset = await execute<Asset>('file.open', { path });
      await openViewerWindow(asset.id, [asset.id], { fromFile: true });
    });
  }
  async function importBrowser(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const files = Array.from(input.files || []);
    if (!files.length) return;
    const shouldOpen = openAfterImport;
    openAfterImport = false;
    await action('读取所选图片…', async () => {
      const { addBrowserFiles } = await import('./demo');
      const result = await addBrowserFiles(files);
      const libs = await execute<Library[]>('library.list');
      setLibraries(libs);
      const library = libs[0];
      if (library) enterLibrary(library);
      await loadAssets();
      const listing = { items: assets() };
      const asset = result.added_ids[0]
        ? await execute<Asset>('asset.get', { id: result.added_ids[0] })
        : undefined;
      setSelectedId(asset?.id || listing.items[0]?.id);
      setNotice(`已载入 ${result.added} 张图片；本次浏览器会话关闭后清除。`);
      if (result.errors.length) setError(result.errors.join('\n'));
      if (shouldOpen && asset)
        setOverlay({ id: asset.id, ids: listing.items.map((item) => item.id) });
    });
    input.value = '';
  }
  const selectAllMatching = createSelectAll({
    selection,
    list: listOptions,
    assets,
    total,
    active: () =>
      !disposed &&
      section() === 'libraries' &&
      !allLibraries() &&
      view() === 'photos' &&
      !overlay(),
    fetch: (query) => execute<AssetIdsResult>('asset.ids', { ...query, include_companions: true }),
    notice: (message) => feedback.hud.show(message, 'checks'),
    error: setError,
  });
  const photoActions = createPhotoActions({
    active: () => section() === 'libraries' && !allLibraries() && view() === 'photos',
    pending: selectAllMatching.pending,
    deliberate: selection.showActions,
    inspector: info,
    ids: selectedIds,
    selected,
    visible: (id, inset, immediate) => !!photoGrid?.visible(indexOf(id), inset, immediate),
  });
  function keyboard(event: KeyboardEvent) {
    if (event.defaultPrevented || event.isComposing || event.key === 'Process') return;
    if (!commandPaletteOpen() && document.querySelector('[role="dialog"][aria-modal="true"]'))
      return;
    if (
      (event.metaKey || event.ctrlKey) &&
      !event.shiftKey &&
      !event.altKey &&
      event.key.toLowerCase() === 'k' &&
      !dialog() &&
      !exportDialogIds() &&
      !originalExportPlan() &&
      !removing() &&
      !collectionEditor() &&
      !collectionPicker() &&
      !overlay()
    ) {
      event.preventDefault();
      setCommandPaletteOpen((open) => !open);
      return;
    }
    if (navigationOpen() && event.key === 'Escape') {
      event.preventDefault();
      closeNavigation();
      return;
    }
    if (navigationOpen() && compactNavigation() && event.key === 'Tab') {
      focusDrawer(event, navigationElement);
      return;
    }
    if (
      dialog() ||
      exportDialogIds() ||
      originalExportPlan() ||
      removing() ||
      collectionEditor() ||
      collectionPicker() ||
      commandPaletteOpen() ||
      overlay() ||
      isTextEntry(event.target) ||
      event.defaultPrevented
    )
      return;
    if (!navigationOpen() && !contextMenu() && work.shortcut(event)) return;
    if (isOpenShortcut(event) && !contextMenu()) {
      event.preventDefault();
      if (!busy()) {
        closeNavigation();
        void openFile();
      }
      return;
    }
    if (
      !allowsPhotoShortcuts(event, {
        allLibraries: allLibraries(),
        view: view(),
        drawer: navigationOpen(),
        contextMenu: !!contextMenu(),
        changing: catalog.changing() || !!catalog.failure(),
      })
    )
      return;
    if (
      selectAllMatching.pending() &&
      guardPendingSelection(event, selectAllMatching.cancel, () =>
        feedback.hud.show('全选完成后请再试一次', 'checks'),
      )
    )
      return;
    if (
      guardOffscreenAction(event, photoActions.offscreen, () =>
        feedback.hud.show('所选照片已滚出视野，请先选中要操作的照片', 'checks'),
      )
    )
      return;
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.key.toLowerCase() === 'e' &&
      section() === 'libraries' &&
      selectedIds().length
    ) {
      event.preventDefault();
      setExportDialogIds([...selectedIds()]);
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key === ',') {
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      event.preventDefault();
      history.replaceState(null, '', '#settings-appearance');
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      navigate('settings');
      return;
    }
    if (event.key === '?' && !event.ctrlKey && !event.metaKey && !event.altKey) {
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      event.preventDefault();
      history.replaceState(null, '', '#settings-shortcuts');
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      navigate('settings');
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 'f' &&
      section() === 'libraries' &&
      libraryId()
    ) {
      event.preventDefault();
      searchInput?.focus();
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 'b' &&
      section() === 'libraries'
    ) {
      event.preventDefault();
      toggleSidebar();
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      event.key.toLowerCase() === 'a' &&
      section() === 'libraries' &&
      libraryId() &&
      assets().length
    ) {
      event.preventDefault();
      void selectAllMatching.selectAll();
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      ['1', '2', '3'].includes(event.key) &&
      section() === 'libraries' &&
      libraryId()
    ) {
      event.preventDefault();
      if (event.key === '1') setView('photos');
      else if (event.key === '2') void startCulling();
      else setView('overview');
      return;
    }
    if (
      (event.metaKey || event.ctrlKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 'z' &&
      section() === 'libraries'
    ) {
      event.preventDefault();
      void feedback.requestUndo();
      return;
    }
    if (
      (event.metaKey || event.ctrlKey) &&
      (event.key === 'Backspace' || event.key === 'Delete') &&
      section() === 'libraries' &&
      view() === 'photos' &&
      selectedIds().length
    ) {
      event.preventDefault();
      void trashSelection();
      return;
    }
    if (
      event.ctrlKey ||
      event.metaKey ||
      event.altKey ||
      section() !== 'libraries' ||
      !libraryId() ||
      view() === 'overview'
    )
      return;
    const index = indexOf(selectedId());
    if (!event.shiftKey && photoNavigation.jump(event.key)) {
      event.preventDefault();
      return;
    }
    const step = gridStep(event.key, index);
    if (step !== undefined) {
      event.preventDefault();
      const next = displayAssets()[step];
      if (next && next.id !== selectedId()) {
        selectAsset(next.id, event.shiftKey ? { shiftKey: true } : undefined);
        focusThumbnail(next.id);
      }
    } else if (
      (event.key === 'Enter' || event.key === ' ') &&
      !event.repeat &&
      selected() &&
      !(event.target as HTMLElement).closest('button, select, a')
    ) {
      event.preventDefault();
      void openAsset(selected()!);
    } else if (event.key.toLowerCase() === 'i') setGridInfo((value) => !value);
    else if (gridMarkShortcut(event, marks, selectAllMatching.afterSelection)) return;
    else if (event.key === 'Escape') {
      if (picked().size) clearPicked();
      else {
        selection.dismissActions();
        setGridInfo(false);
      }
    } else if (event.shiftKey && event.key.toLowerCase() === 'c' && assets().length) {
      event.preventDefault();
      void startCulling();
    }
  }
  function openAssetMenu(asset: Asset, point: { x: number; y: number }) {
    selectAllMatching.cancel();
    // Right-clicking outside the selection acts on that photo alone, like file managers.
    if (!selection.isSelected(asset.id)) selectAsset(asset.id);
    else setSelectedId(asset.id);
    const count = selectedIds().length;
    const collectionSelection = collectionActions.snapshot();
    const subject = count > 1 ? `所选 ${count} 张照片` : asset.filename;
    const localSingle = desktop && !asset.source_key && count === 1 && !!asset.path;
    setContextMenu({
      x: point.x,
      y: point.y,
      label: `${subject} 操作`,
      returnFocus: document.activeElement as HTMLElement | null,
      items: [
        {
          label: viewer.useWindow() ? '在新窗口中打开' : count > 1 ? '在查看器中打开（所选照片）' : '在查看器中打开',
          icon: 'expand',
          onSelect: () => void openAsset(asset, count > 1 ? selectedIds() : undefined),
        },
        ...(desktop
          ? [
              {
                label: viewer.useWindow() ? '在当前窗口中打开' : '在新窗口中打开',
                icon: 'app-window' as const,
                onSelect: () => void openAsset(asset, count > 1 ? selectedIds() : undefined, {
                  separate: !viewer.useWindow(),
                }),
              },
            ]
          : []),
        {
          label: '从此照片开始选图',
          icon: 'check',
          shortcut: '⇧C',
          onSelect: () => void startCulling(),
        },
        'separator',
        {
          label: count > 1 ? `将所选 ${count} 张加入精选集…` : '加入精选集…',
          icon: 'folder-plus',
          onSelect: () => collectionActions.pick(collectionSelection),
        },
        ...(activeCollection()?.kind === 'manual'
          ? [
              {
                label: '移出当前精选集',
                onSelect: () => void collectionActions.remove(collectionSelection),
              },
            ]
          : []),
        'separator',
        {
          label: count > 1 ? `导出所选 ${count} 张原片…` : '导出原片…',
          icon: 'download',
          disabled: tasks.isRunning('export'),
          onSelect: () => void exportSelection(),
        },
        {
          label: count > 1 ? `导出所选 ${count} 张成片（JPEG）…` : '导出成片（JPEG）…',
          icon: 'export',
          shortcut: '⌘⇧E',
          disabled: tasks.isRunning('export') || (count === 1 && asset.kind === 'video'),
          onSelect: () => setExportDialogIds([...selectedIds()]),
        },
        ...(localSingle || (count === 1 && !!asset.path)
          ? [
              'separator' as const,
              ...(localSingle
                ? [
                    {
                      label: '在文件夹中显示',
                      icon: 'folder-open' as const,
                      onSelect: () =>
                        void revealInFolder(asset.path).catch((e) => setError(errorMessage(e))),
                    },
                    {
                      label: '选择外部精修软件打开…',
                      icon: 'external-link' as const,
                      onSelect: () =>
                        void chooseExternalApp()
                          .then((app) => {
                            if (app) {
                              return openExternal({
                                id: asset.id,
                                path: asset.path,
                                appPath: app,
                              });
                            }
                          })
                          .catch((e) => setError(errorMessage(e))),
                    },
                  ]
                : []),
              ...(count === 1 && asset.path
                ? [
                    {
                      label: '复制文件路径',
                      icon: 'copy' as const,
                      onSelect: () =>
                        void navigator.clipboard
                          .writeText(asset.path)
                          .then(() => setNotice('已复制文件路径。'))
                          .catch(() => setError('无法写入剪贴板。')),
                    },
                  ]
                : []),
            ]
          : []),
        ...(desktop && canTrash(asset)
          ? [
              'separator' as const,
              {
                label: currentLibrary()?.removable
                  ? count > 1
                    ? `永久删除所选 ${count} 张…`
                    : '永久删除…'
                  : count > 1
                    ? `将所选 ${count} 张移到废纸篓`
                    : '移到废纸篓',
                icon: 'trash' as const,
                danger: true,
                disabled: !!busy(),
                onSelect: () => void trashSelection(),
              },
            ]
          : []),
      ],
    });
  }
  /** What a tile shows: the oriented, cropped frame, grouped by day when sorted by a date. */
  function tileShape(asset: Asset) {
    const crop = asset.crop;
    const ratio =
      asset.width && asset.height
        ? (asset.width * (crop?.width ?? 1)) / (asset.height * (crop?.height ?? 1))
        : 1.5;
    const field = sort();
    const stamp =
      field === 'captured_at'
        ? asset.captured_at
        : field === 'created_at'
          ? asset.created_at
          : field === 'modified_at'
            ? asset.modified_at
            : undefined;
    return {
      ratio,
      group:
        field === 'filename' || field === 'rating' ? undefined : stamp?.slice(0, 10) || 'undated',
    };
  }
  const WEEKDAYS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];
  function daySection(key: string, items: Asset[]) {
    const count = `${items.length} 张`;
    if (key === 'undated') return { label: '没有拍摄时间', detail: count };
    const day = new Date(`${key}T00:00:00`);
    if (Number.isNaN(day.getTime())) return undefined;
    const year = day.getFullYear() === new Date().getFullYear() ? '' : `${day.getFullYear()}年`;
    return {
      label: `${year}${day.getMonth() + 1}月${day.getDate()}日 ${WEEKDAYS[day.getDay()]}`,
      detail: count,
    };
  }
  /** Columns in the rendered grid, read from layout so it follows the size slider. */
  function gridColumns() {
    return photoGrid?.columns() ?? 1;
  }
  function gridStep(key: string, index: number): number | undefined {
    if (!displayAssets().length) return undefined;
    return photoGrid?.step(index, key);
  }
  function focusThumbnail(id: string, force = false) {
    // Move DOM focus only when the grid already owns it (or lost it because the
    // focused cell scrolled out and unmounted), so toolbar shortcuts keep focus.
    const owned =
      force ||
      collectionScroll?.contains(document.activeElement) ||
      document.activeElement === document.body;
    photoGrid?.scrollToIndex(indexOf(id));
    // The target row may only mount after the scroll is measured.
    requestAnimationFrame(() => {
      const element = collectionScroll?.querySelector<HTMLElement>(
        `[data-asset-id="${CSS.escape(id)}"]`,
      );
      if (element && owned) element.focus({ preventScroll: true });
    });
  }
  function queueAssetUpdate(update: AssetUpdated) {
    if (!update.id) return;
    pendingUpdates.set(update.id, mergePendingUpdate(pendingUpdates.get(update.id), update));
    void drainAssetUpdates();
  }
  async function drainAssetUpdates() {
    if (drainingUpdates || disposed) return;
    drainingUpdates = true;
    try {
      while (pendingUpdates.size && !disposed) {
        const [id, update] = pendingUpdates.entries().next().value!;
        pendingUpdates.delete(id);
        try {
          const asset =
            update.asset?.id === id ? update.asset : await execute<Asset>('asset.get', { id });
          if (disposed) return;
          await acceptAsset(
            {
              ...asset,
              preview_revision: update.revision ?? asset.preview_revision ?? revisions.get(id),
            },
            update.change,
          );
          setSyncError('');
        } catch (e) {
          if (!pendingUpdates.has(id)) pendingUpdates.set(id, update);
          setSyncError(`影像变更尚未同步：${errorMessage(e)}`);
          break;
        }
      }
    } finally {
      drainingUpdates = false;
    }
  }
  // Local library folders are watched; the backend scans after changes settle and
  // reports here, so the open grid refreshes in place without a manual scan.
  createEffect(on([libraryId, libraries], () => void refreshFolders()));
  /** Scanning needs the location reachable; an access error may clear on retry. */
  function scanBlocked(library: Library) {
    return desktop && !availabilityPresentation(library).usable && library.availability !== 'error';
  }
  function scanReason(library: Library) {
    return `无法扫描：${availabilityPresentation(library).detail}`;
  }
  function libraryMenu(library: Library): MenuEntry[] {
    const blocked = scanBlocked(library);
    const reason = blocked ? scanReason(library) : undefined;
    const scanningThis = tasks.isRunning('scan', library.id);
    const open = (then: () => void) => () => {
      if (libraryId() !== library.id) enterLibrary(library);
      then();
    };
    return [
      {
        label: '图片库设置…',
        ariaLabel: `${library.name} 图片库设置`,
        icon: 'settings',
        disabled: scanningThis || !!busy(),
        onSelect: () => editLibrary(library),
      },
      ...(desktop && library.source_kind && library.source_kind !== 'local' && library.storage_id
        ? ([
            {
              label: '连接设置…',
              ariaLabel: `${library.name} 连接设置`,
              icon: 'cloud',
              disabled: scanningThis || !!busy(),
              onSelect: () => reconnectLibrarySource(library),
            },
          ] as MenuEntry[])
        : []),
      ...(desktop
        ? ([
            {
              label: '扫描更新',
              icon: 'refresh',
              disabled: scanningThis || blocked,
              title: reason,
              onSelect: () => void scan(library),
            },
            {
              label: '预生成缩略图',
              icon: 'photo',
              disabled: tasks.isRunning('pregenerate', library.id) || blocked,
              title: reason,
              onSelect: () => {
                pregeneration.start(library, 'manual');
              },
            },
            {
              label: '补全拍摄时间…',
              icon: 'clock',
              disabled:
                blocked ||
                indexJobs.capture.state(library.id).busy ||
                tasks.isRunning('capture_index', library.id),
              title: reason || captureIndexMenuTitle(indexJobs.capture.state(library.id).status),
              onSelect: () => void indexJobs.startCapture(library),
            },
            {
              label: '内容指纹…',
              icon: 'shield-check',
              disabled: scanningThis || !!busy(),
              onSelect: () => editLibrary(library),
            },
          ] as MenuEntry[])
        : []),
      {
        label: '导出整库 .xmp 伴随文件',
        icon: 'file',
        disabled: scanningThis || blocked || !!busy(),
        title: reason,
        onSelect: () => void syncXmp('write', { libraryId: library.id, label: library.name }),
      },
      {
        label: '从 .xmp 同步外部修改',
        icon: 'refresh',
        disabled: scanningThis || blocked || !!busy(),
        title: reason,
        onSelect: () => void syncXmp('read', { libraryId: library.id, label: library.name }),
      },
      'separator',
      {
        label: '移除图片库…',
        ariaLabel: `移除图片库 ${library.name}`,
        icon: 'trash',
        danger: true,
        disabled: scanningThis || !!busy(),
        onSelect: () => setRemoving({ kind: 'library', item: library }),
      },
    ];
  }
  async function folderAction(kind: FolderAction, path: string) {
    const library = currentLibrary();
    if (!library) return;
    if (kind === 'workflow') return work.fromFolder(library, path);
    setCollectionId('');
    setBatchId('');
    setFolder(path);
    if (kind === 'cull') {
      setView('photos');
      return viewer.afterLoad();
    }
    if (kind === 'scan') return void scan(library);
    if (kind === 'overview') return setView('overview');
    // Every pick in the folder via `asset.ids` in one lightweight call.
    const matched = await execute<AssetIdsResult>('asset.ids', {
      library_id: library.id,
      folder: path,
      flag: 'pick',
    }).catch((e) => {
      setError(errorMessage(e));
      return undefined;
    });
    if (!matched?.ids) return;
    if (!matched.ids.length) return setNotice('这个文件夹里还没有留用的照片。');
    await exportSelection(matched.ids);
  }
  const watchKey = createMemo(() =>
    libraries()
      .filter((library) => library.source_kind === 'local' && library.availability === 'online')
      .map((library) => `${library.id}:${library.root}`)
      .sort()
      .join('|'),
  );
  createEffect(
    on(watchKey, (key, previous) => {
      // Nothing to watch and nothing watched before: no native call.
      if (desktop && (key || previous)) void watchLibraries().catch(() => undefined);
    }),
  );
  const [pendingImportRequest, setPendingImportRequest] = createSignal<
    ImportSourceRequest | undefined
  >(undefined);
  let lastHandledImportSeq = 0;
  function handleIncomingImport(req?: ImportSourceRequest | null) {
    if (!req || !req.path?.trim() || req.seq <= lastHandledImportSeq) return;
    lastHandledImportSeq = req.seq;
    work.afterForm('import', () => {
      closeOverlay();
      setDialog(null);
      setPendingImportRequest(req);
      navigate('cards');
    });
  }
  let stopLibraryWatch: (() => void) | undefined;
  let stopOpenSettingsWatch: (() => void) | undefined;
  let stopImportSourceWatch: (() => void) | undefined;
  async function registerLibraryWatch() {
    if (!desktop) return;
    const stop = await listen<{ library_id: string }>('library-changed', (event) => {
      work.invalidate();
      void refreshLibraries();
      if (event.payload.library_id === libraryId()) {
        catalog.changed(loading());
        collectionActions.membershipChanged();
      }
    }).catch(() => undefined);
    if (stop) {
      if (disposed) stop();
      else stopLibraryWatch = stop;
    }

    const stopSettings = await listen<{ hash?: string }>(AI_OPEN_SETTINGS_EVENT, (event) => {
      const targetHash = event.payload?.hash || '#settings-ai';
      work.afterForm('settings', () => {
        closeOverlay();
        history.replaceState(null, '', targetHash);
        window.dispatchEvent(new HashChangeEvent('hashchange'));
        navigate('settings');
      });
    }).catch(() => undefined);
    if (stopSettings) {
      if (disposed) stopSettings();
      else stopOpenSettingsWatch = stopSettings;
    }

    const stopImport = await listen<ImportSourceRequest>(IMPORT_SOURCE_EVENT, (event) => {
      if (!disposed) handleIncomingImport(event.payload);
    }).catch(() => undefined);
    if (stopImport) {
      if (disposed) stopImport();
      else stopImportSourceWatch = stopImport;
    }
    const pendingImport = await takePendingImport();
    if (!disposed && pendingImport) handleIncomingImport(pendingImport);
  }
  async function registerAssetListener() {
    if (!desktop || disposed || unlisten || registeringListener) return;
    registeringListener = true;
    try {
      const stop = await listen<AssetUpdated>('asset-updated', (event) =>
        queueAssetUpdate(event.payload),
      );
      if (disposed) stop();
      else {
        unlisten = stop;
        setSyncError('');
      }
    } catch (e) {
      setSyncError(
        `无法监听查看器变更：${errorMessage(e)}。可重试连接；此时请手动扫描确认外部变更。`,
      );
    } finally {
      registeringListener = false;
    }
  }
  function focusRefresh() {
    // Focus itself is not a catalog mutation. Only retry a known failed event
    // or listener; never re-read unchanged assets, detail or image resources.
    void registerAssetListener();
    work.refocus();
    void drainAssetUpdates();
    if (section() === 'libraries' && !overlay()) {
      const current = libraries().find((item) => item.id === libraryId());
      scheduleQuickSync(current, 'focus');
    }
  }
  onMount(() => {
    onCleanup(updates.watchActivity({
      overlay, busy, tasks, history: feedback.history, batchEditing: batchAutoBusy,
    }));
    void updates.start();
    void registerLibraryWatch();
    if (desktop) onCleanup(drop.listen());
    const navigationMedia = window.matchMedia('(max-width: 959px)');
    const updateNavigationMode = () => {
      setCompactNavigation(navigationMedia.matches);
      if (!navigationMedia.matches) setNavigationOpen(false);
    };
    updateNavigationMode();
    navigationMedia.addEventListener('change', updateNavigationMode);
    const stopWatchingRatio = watchDevicePixelRatio(setDevicePixelRatio);
    const syncDefaultSort = () => {
      const prev = untrack(defaultSort);
      const next = readDefaultLibrarySort();
      setDefaultSort(next);
      const activeLib = untrack(libraryId);
      const libPref = activeLib ? readLibraryViewPref(activeLib) : {};
      if (
        !libPref.sortBy &&
        !libPref.direction &&
        untrack(sort) === prev.sortBy &&
        untrack(direction) === prev.direction
      ) {
        setSort(next.sortBy);
        setDirection(next.direction);
      }
    };
    void boot();
    window.addEventListener('keydown', keyboard);
    window.addEventListener('focus', focusRefresh);
    window.addEventListener('storage', syncDefaultSort);
    window.addEventListener(DEFAULT_SORT_CHANGED_EVENT, syncDefaultSort);
    void registerAssetListener();
    onCleanup(() => {
      disposed = true;
      void Promise.resolve()
        .then(() => unlisten?.())
        .catch(() => undefined);
      stopOpenSettingsWatch?.();
      stopImportSourceWatch?.();
      stopLibraryWatch?.();
      pregeneration.dispose();
      indexJobs.dispose();
      toolbarObserver?.disconnect();
      window.removeEventListener('keydown', keyboard);
      window.removeEventListener('focus', focusRefresh);
      window.removeEventListener('storage', syncDefaultSort);
      window.removeEventListener(DEFAULT_SORT_CHANGED_EVENT, syncDefaultSort);
      navigationMedia.removeEventListener('change', updateNavigationMode);
      stopWatchingRatio();
    });
  });
  return (
    <AppShell
      section={section()}
      current={section()}
      onSection={(next) => navigate(next)}
      onOpenFile={() => {
        closeNavigation();
        void openFile();
      }}
      openFileDisabled={!!busy()}
      compact={compactNavigation()}
      drawerOpen={navigationOpen()}
      onToggleDrawer={() => {
        const opening = !navigationOpen();
        setNavigationOpen(opening);
        if (opening)
          requestAnimationFrame(() => {
            // Wait until the drawer is visible before moving keyboard focus.
            if (navigationOpen() && document.activeElement === navigationButton)
              navigationElement
                ?.querySelector<HTMLButtonElement>('button')
                ?.focus({ preventScroll: true });
          });
      }}
      onCloseDrawer={() => closeNavigation()}
      drawerButtonRef={(el) => (navigationButton = el)}
      railRef={(el) => (navigationElement = el)}
      sidebar={
        section() === 'libraries' && !sidebarCollapsed() && visibleLibraries().length > 0 ? (
          <LibrarySidebar
            libraries={visibleLibraries()}
            currentId={section() === 'libraries' && !allLibraries() ? libraryId() : undefined}
            overviewOpen={allLibraries()}
            onOverview={() => {
              memory.flush();
              closeNavigation();
              setAllLibraries(true);
            }}
            folder={folder()}
            batchId={batchId()}
            folders={folders()}
            collections={collections()}
            collectionId={collectionId()}
            usable={(library) => availabilityPresentation(library).usable}
            unavailableLabel={(library) => availabilityPresentation(library).label}
            checking={(library) =>
              !!library.storage_id && checkingSourceIds().has(library.storage_id)
            }
            location={libraryLocation}
            demoLabel={!desktop}
            onLibrary={(library) => enterLibrary(library)}
            onFolder={(path) => {
              closeNavigation();
              setCollectionId('');
              setBatchId('');
              setFolder(path);
            }}
            onFolderAction={(kind, path) => void folderAction(kind, path)}
            onCollection={(id) => {
              memory.flush();
              closeNavigation();
              if (id) place.scopeRoot();
              setBatchId('');
              setCollectionId(id);
            }}
            onCreateCollection={(kind) => collectionActions.edit(kind)}
            onEditCollection={(item) => collectionActions.edit(item.kind, item)}
            onDeleteCollection={(item) => void collectionActions.deleteCollection(item)}
            onCommandPalette={() => setCommandPaletteOpen(true)}
            onAddLibrary={() => newLibrary()}
            onCollapse={toggleSidebar}
            libraryMenu={libraryMenu}
          />
        ) : undefined
      }
    >
      <input
        ref={fileInput}
        tabIndex={-1}
        aria-hidden={desktop || undefined}
        class="visually-hidden"
        type="file"
        accept="image/*,video/*,.dng,.cr2,.cr3,.nef,.arw,.raf,.orf,.rw2,.mkv,.mts,.m2ts"
        multiple
        aria-label="选择浏览器演示图片"
        onChange={importBrowser}
      />

      <Show when={drop.active()}>
        <div class="drop-overlay" aria-hidden="true">
          <div class="drop-overlay-card">
            <Icon name="folder" size={28} />
            <strong>{drop.title()}</strong>
            <span>{drop.detail()}</span>
          </div>
        </div>
      </Show>
      <Show when={contextMenu()}>
        {(menu) => <ContextMenu menu={menu()} onClose={() => setContextMenu(undefined)} />}
      </Show>
      <main
        class={`manager-workspace${selectedIds().length > 1 ? ' has-batch-dock' : ''}`}
        aria-label="影像管理工作区"
      >
        <UpdatePrompt />
        <Show when={section() === 'libraries' && allLibraries()}>
          <LibrariesOverview
            libraries={visibleLibraries()}
            desktop={desktop}
            checking={(library) =>
              !!library.storage_id && checkingSourceIds().has(library.storage_id)
            }
            leading={
              sidebarCollapsed() ? (
                <IconButton
                  size="sm"
                  icon="layout-sidebar-right"
                  tipAlign="start"
                  label="展开图片库侧栏（⌘B）"
                  shortcut="Meta+B Control+B"
                  onClick={toggleSidebar}
                />
              ) : undefined
            }
            extraActions={<TaskPill tasks={tasks} />}
            onOpen={(library) => enterLibrary(library)}
            onRelocate={(library) => void relocateLibrary(library)}
            onRetryConnection={(library) => void retryLibraryConnection(library)}
            onReconnectSource={reconnectLibrarySource}
            onCreate={() => {
              if (desktop) newLibrary();
              else {
                openAfterImport = false;
                fileInput.click();
              }
            }}
            libraryMenu={libraryMenu}
          />
        </Show>
        <Show when={section() === 'libraries' && !allLibraries()}>
          <Show
            when={currentLibrary()}
            fallback={
              <Show when={ready() && !visibleLibraries().length}>
                <Show
                  when={!directory.failure()}
                  fallback={
                    <LibraryReadError
                      detail={directory.failure()}
                      busy={directory.reading()}
                      retry={() => void refreshLibraries()}
                    />
                  }
                >
                  <LibraryStart
                    desktop={desktop}
                    onCreate={() => {
                      if (desktop) newLibrary();
                      else {
                        openAfterImport = false;
                        fileInput.click();
                      }
                    }}
                    onImport={() => navigate('cards')}
                    onConnect={() => editSource()}
                    onOpen={() => void openFile()}
                  />
                </Show>
              </Show>
            }
          >
            {(library) => (
              <section class="library-collection" aria-label={`${library().name} 照片`}>
                <PageHeader
                  leading={
                    sidebarCollapsed() ? (
                      <IconButton
                        size="sm"
                        icon="layout-sidebar-right"
                        tipAlign="start"
                        label="展开图片库侧栏（⌘B）"
                        shortcut="Meta+B Control+B"
                        onClick={toggleSidebar}
                      />
                    ) : undefined
                  }
                  title={library().name}
                  subtitle={
                    activeCollection()
                      ? `精选集 · ${activeCollection()!.name}`
                      : folder()
                        ? library().removable
                          ? `${library().volume_label ? `${library().volume_label} · ` : '移动磁盘 · '}${folder().replaceAll('/', ' / ')}`
                          : folder().replaceAll('/', ' / ')
                        : library().removable
                          ? `移动磁盘 · ${library().volume_label ? `${library().volume_label} · ` : ''}${library().root}`
                          : library().source_kind === 'webdav'
                            ? 'WebDAV'
                            : library().source_kind === 's3'
                              ? 'S3'
                              : undefined
                  }
                  center={(narrow) => (
                    <Segmented
                      label="视图"
                      compact={narrow}
                      value={view()}
                      onChange={(next) => (next === 'cull' ? void startCulling() : setView(next))}
                      options={[
                        { value: 'photos', label: '照片', icon: 'grid', shortcut: 'Meta+1' },
                        {
                          value: 'cull',
                          label: '选片',
                          icon: 'flag',
                          shortcut: 'Meta+2',
                          action: true,
                          disabled: !assets().length,
                        },
                        { value: 'overview', label: '概览', icon: 'chart-bar', shortcut: 'Meta+3' },
                      ]}
                    />
                  )}
                  actions={
                    <>
                      <Show when={work.origin()}>
                        {(item) => (
                          <Button
                            variant="ghost"
                            icon="left"
                            shortcut={KEYS.workflow}
                            aria-label="返回工作流"
                            title={item().name}
                            onClick={work.back}
                          >
                            返回工作流
                          </Button>
                        )}
                      </Show>
                      <Show when={!work.origin() && batchNav.subset() && total() > 0}>
                        <Button
                          variant="ghost"
                          icon="left"
                          title="清除临时条件，回到本次导入的完整概览"
                          onClick={batchNav.resume}
                        >
                          回到本次导入
                        </Button>
                      </Show>
                      <TaskPill tasks={tasks} />
                      <Button
                        icon={
                          tasks.isRunning('scan', library().id)
                            ? undefined
                            : desktop
                              ? 'refresh'
                              : 'plus'
                        }
                        disabled={tasks.isRunning('scan', library().id) || scanBlocked(library())}
                        title={scanBlocked(library()) ? scanReason(library()) : undefined}
                        onClick={() => (desktop ? scan(library()) : fileInput.click())}
                      >
                        <Show
                          when={tasks.isRunning('scan', library().id)}
                          fallback={desktop ? '扫描更新' : '载入图片'}
                        >
                          <Spinner size="sm" />
                          正在扫描…
                        </Show>
                      </Button>
                      <OverflowMenu label="更多" items={libraryMenu(library())} />
                    </>
                  }
                />
                <Show
                  when={remoteAccess.cachedOnly() && availabilityPresentation(library()).usable}
                >
                  <div class="library-banner">
                    <Banner
                      message="当前仅显示本机缓存的缩略图。"
                      detail="缺少预览的照片可在连接后加载。打开照片或加载预览时会访问网络位置。"
                      action={
                        <Button size="sm" onClick={() => remoteAccess.allow()}>
                          加载网络预览
                        </Button>
                      }
                    />
                  </div>
                </Show>
                <Show when={!availabilityPresentation(library()).usable}>
                  <div class="library-banner">
                    <Banner
                      class="availability-banner"
                      tone="warn"
                      message={availabilityPresentation(library()).label}
                      detail={availabilityPresentation(library()).detail}
                      action={
                        <>
                          <Show
                            when={
                              desktop &&
                              (library().source_kind === 'local' || !library().source_kind)
                            }
                          >
                            <Button size="sm" onClick={() => void relocateLibrary(library())}>
                              重新定位目录…
                            </Button>
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => void retryLibraryConnection(library())}
                            >
                              重试
                            </Button>
                          </Show>
                          <Show when={desktop && availabilityPresentation(library()).action}>
                            {(fix) => {
                              const checkingThis = () =>
                                !!library().storage_id &&
                                checkingSourceIds().has(library().storage_id!);
                              return (
                                <>
                                  <Show
                                    when={fix().kind === 'reconnect'}
                                    fallback={
                                      <>
                                        <Button
                                          size="sm"
                                          disabled={checkingThis()}
                                          onClick={() => void retryLibraryConnection(library())}
                                        >
                                          {checkingThis() ? '正在检查…' : fix().label}
                                        </Button>
                                        <Button
                                          size="sm"
                                          variant="ghost"
                                          onClick={() => reconnectLibrarySource(library())}
                                        >
                                          连接设置
                                        </Button>
                                      </>
                                    }
                                  >
                                    <Button
                                      size="sm"
                                      onClick={() => reconnectLibrarySource(library())}
                                    >
                                      {fix().label}
                                    </Button>
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      disabled={checkingThis()}
                                      onClick={() => void retryLibraryConnection(library())}
                                    >
                                      {checkingThis() ? '正在重试…' : '重试'}
                                    </Button>
                                  </Show>
                                </>
                              );
                            }}
                          </Show>
                        </>
                      }
                    />
                  </div>
                </Show>
                <Toolbar label="照片工具栏" class="library-toolbar" ref={bindLibraryToolbar}>
                  <div class="library-query">
                    <TextInput
                      ref={(el) => (searchInput = el)}
                      size="sm"
                      icon="search"
                      wrapClass="library-search"
                      value={query()}
                      onInput={(event) => setQuery(event.currentTarget.value)}
                      onKeyDown={(event) =>
                        onSearchKey(
                          event,
                          () => setQuery(''),
                          () => selectedId() && focusThumbnail(selectedId()!, true),
                        )
                      }
                      placeholder="搜索文件名或元数据…"
                      aria-label="搜索照片"
                      maxLength={256}
                    />
                    <Show when={query()}>
                      <IconButton
                        size="xs"
                        icon="close"
                        label="清除搜索"
                        onClick={() => setQuery('')}
                      />
                    </Show>
                  </div>
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="filter"
                    class="filter-toggle"
                    aria-expanded={filtersOpen()}
                    title={filtersOpen() ? '收起筛选条件' : '展开筛选条件'}
                    aria-controls="collection-filters"
                    onClick={() => toggleFilters()}
                  >
                    筛选
                    <Show when={activeFilters().length}>
                      <span class="library-filter-count">{activeFilters().length}</span>
                    </Show>
                    <Icon name="chevron-down" size={12} class="filter-chevron" />
                  </Button>
                  <span class="library-chips" role="group" aria-label="当前筛选">
                    <For each={activeFilters()}>
                      {(chip) => <Chip label={chip.label} onRemove={chip.clear} />}
                    </For>
                  </span>
                  <div class="library-view-tools">
                    <span
                      class="collection-status library-count"
                      aria-live="polite"
                      data-loaded={loading() || catalog.failure() ? undefined : assets().length}
                      title={
                        loading() || catalog.failure()
                          ? undefined
                          : `已载入 ${assets().length} / ${total()} 项${fileTotal() !== undefined && fileTotal() !== total() ? ` · ${fileTotal()} 个匹配文件` : ''}`
                      }
                    >
                      {catalog.failure()
                        ? '读取失败'
                        : loading()
                          ? '正在读取索引…'
                          : `${total().toLocaleString()} 张${fileTotal() !== undefined && fileTotal() !== total() ? ` · ${fileTotal()!.toLocaleString()} 文件` : ''}`}
                    </span>
                    <Show when={view() === 'photos'}>
                      <Show when={toolbarDensity() === 'wide'}>
                        <Show when={sort() === 'captured_at'}>
                          <Toggle
                            pressed={burstStacks()}
                            title="按同机身与相邻拍摄时间（≤ 2 秒）自动折叠连拍组"
                            onChange={(on) => toggleBurstStacks(on)}
                            icon="copy"
                          >
                            折叠连拍
                          </Toggle>
                        </Show>
                        <Toggle
                          pressed={rejectsView().hidden}
                          disabled={rejectsView().locked}
                          title={rejectsView().hint}
                          onChange={(on) => toggleHideRejected(on)}
                          icon="eye-off"
                        >
                          隐藏淘汰
                        </Toggle>
                      </Show>
                      <Show when={toolbarDensity() !== 'narrow'}>
                        <Select
                          size="sm"
                          aria-label="排序字段"
                          value={sort()}
                          title={sortSelectTitle(sort())}
                          onChange={(value) =>
                            chooseSortField(value as NonNullable<AssetListOptions['sort_by']>)
                          }
                          options={SORT_OPTIONS}
                        />
                        <IconButton
                          size="sm"
                          icon={direction() === 'desc' ? 'sort-desc' : 'sort-asc'}
                          label={
                            direction() === 'desc'
                              ? '排序方向：降序，切换为升序'
                              : '排序方向：升序，切换为降序'
                          }
                          onClick={() => toggleSortDirection()}
                        />
                      </Show>
                      <Show
                        when={toolbarDensity() === 'wide'}
                        fallback={
                          <LibraryViewOptions
                            includeSort={toolbarDensity() === 'narrow'}
                            iconOnly={toolbarWidth() > 0 && toolbarWidth() < 490}
                            sort={sort()}
                            onSort={(value) => chooseSortField(value)}
                            direction={direction()}
                            onToggleDirection={() => toggleSortDirection()}
                            defaultSort={defaultSort()}
                            burstStacks={burstStacks()}
                            onBurstStacks={(on) => toggleBurstStacks(on)}
                            hideRejected={rejectsView().hidden}
                            hideRejectedLocked={rejectsView().locked}
                            hideRejectedHint={rejectsView().hint}
                            onHideRejected={(on) => toggleHideRejected(on)}
                            thumbSize={thumbSize()}
                            onThumbSize={(value) => {
                              setThumbSize(value);
                              saveThumbSize(value);
                            }}
                            onReset={() => {
                              const activeLib = libraryId();
                              if (activeLib) clearLibraryViewPref(activeLib);
                              const preferred = readDefaultLibrarySort();
                              setDefaultSort(preferred);
                              setSort(preferred.sortBy);
                              setDirection(preferred.direction);
                              toggleBurstStacks(false);
                              if (flag() === 'not_reject') setFlag('any');
                              setThumbSize(DEFAULT_THUMB_SIZE);
                              saveThumbSize(DEFAULT_THUMB_SIZE);
                            }}
                          />
                        }
                      >
                        <Slider
                          label="缩略图大小"
                          min={150}
                          max={320}
                          step={10}
                          value={thumbSize()}
                          onInput={(value) => {
                            setThumbSize(value);
                            saveThumbSize(value);
                          }}
                        />
                      </Show>
                      <IconButton
                        size="sm"
                        icon="info"
                        tipAlign="end"
                        label="影像详情（I）"
                        shortcut="I"
                        pressed={info()}
                        disabled={!selected()}
                        onClick={() => setGridInfo((value) => !value)}
                      />
                    </Show>
                  </div>
                </Toolbar>
                <Show when={filtersOpen()}>
                  <LibraryFilterBar
                    rating={rating()}
                    onRating={chooseRating}
                    flag={flag()}
                    onFlag={chooseFlag}
                    colorLabel={colorLabel()}
                    onColorLabel={setColorLabel}
                    format={format()}
                    onFormat={setFormat}
                    facets={facets()}
                    camera={camera()}
                    onCamera={setCamera}
                    lens={lens()}
                    onLens={setLens}
                    keywords={libraryKeywords()}
                    keyword={keyword()}
                    onKeyword={setKeyword}
                    capturedFrom={capturedFrom()}
                    onCapturedFrom={setCapturedFrom}
                    capturedTo={capturedTo()}
                    onCapturedTo={setCapturedTo}
                    batches={batches()}
                    batchId={batchId()}
                    onBatchId={setBatchId}
                    hasActiveFilters={activeFilters().length > Number(!!work.boundBatch())}
                    onClearAll={clearAllFilters}
                  />
                </Show>
                <div class="collection-body">
                  <Show when={view() === 'overview'}>
                    <div class="overview-layer">
                      <Suspense fallback={<EmptyState icon="chart-bar" loading role="status" title="正在打开概览…" />}>
                        <LibraryOverview
                          options={{ ...listOptions(), limit: undefined, offset: undefined }}
                          refreshToken={`${total()}/${captureIndexRev()}`}
                          items={catalog.changing() || catalog.failure() ? [] : assets()}
                          batches={batches()}
                          batch={batchNav.active()}
                          cachedOnly={remoteAccess.cachedOnly()}
                          onBatch={(item) => batchNav.open(library(), item, 'overview')}
                          onCollect={collectionActions.fromBatch}
                          onCreateWork={work.fromBatch}
                          onOpen={(item) => void openAsset(item)}
                          onGrid={() => setView('photos')}
                          onClear={filtered() ? clearSearchAndFilters : undefined}
                          onWork={work.origin() ? work.back : undefined}
                          onReturn={batchNav.subset() ? batchNav.resume : undefined}
                          scanning={tasks.isRunning('scan', library().id)}
                          onPick={(pick) => {
                            applyOverviewPick(pick);
                            setView('photos');
                          }}
                          onCull={(pick) => updateTogether(() => {
                            applyOverviewPick(pick);
                            setView('photos');
                            viewer.afterLoad();
                          })}
                        />
                      </Suspense>
                    </div>
                  </Show>
                  <div
                    class="collection-scroll"
                    ref={(element) => {
                      collectionScroll = element;
                      catalog.restore(element);
                    }}
                    onScroll={(event) => catalog.onScroll(event.currentTarget.scrollTop)}
                    onClick={(event) => {
                      if (!(event.target as Element).closest('button, .tile-card, a')) selection.dismissActions();
                    }}
                    inert={catalog.changing() || view() === 'overview' || undefined}
                    aria-hidden={view() === 'overview' || undefined}
                    aria-busy={loading() || undefined}
                  >
                    <Show
                      when={displayAssets().length}
                      fallback={
                        <Show
                          when={!loading()}
                          fallback={
                            <div
                              class="photo-grid skeleton-grid"
                              style={{ '--thumbnail-size': `${thumbSize()}px` }}
                              role="status"
                              aria-label="正在读取图片…"
                            >
                              <For each={Array.from({ length: 12 }, (_, index) => index)}>
                                {() => <div class="skeleton-card" aria-hidden="true" />}
                              </For>
                            </div>
                          }
                        >
                          <Show
                            when={!catalog.failure()}
                            fallback={
                              <EmptyState
                                icon="alert-triangle"
                                title="未能读取照片列表"
                                role="alert"
                                description={<span class="catalog-error">{catalog.failure()}</span>}
                                actions={
                                  <Button onClick={() => void loadAssets()}>重新读取</Button>
                                }
                              />
                            }
                          >
                            <EmptyPhotos
                              desktop={desktop}
                              scanning={tasks.isRunning('scan', library().id)}
                              collection={activeCollection()?.kind}
                              onExitCollection={() => setCollectionId('')}
                              batch={!!batchNav.active()}
                              onWork={work.origin() ? work.back : undefined}
                              onReturn={batchNav.subset() ? batchNav.resume : undefined}
                              onClear={filtered() ? clearSearchAndFilters : undefined}
                              onDefault={() => (desktop ? scan(library()) : fileInput.click())}
                            />
                          </Show>
                        </Show>
                      }
                    >
                      <Show when={catalog.first() > 0}>
                        <div class="load-earlier">
                          <Button size="sm" variant="ghost" disabled={loading()} onClick={() => void catalog.previous()}>
                            载入前面的照片
                          </Button>
                        </div>
                      </Show>
                      <JustifiedGrid
                        items={displayAssets()}
                        isCurrent={(asset) => selectedId() === asset.id}
                        measure={tileShape}
                        section={daySection}
                        rowHeight={thumbSize()}
                        scroller={() => collectionScroll}
                        ref={(api) => (photoGrid = api)}
                      >
                        {(asset, size) => {
                          const burst = () => burstByAssetId().get(asset.id);
                          return (
                            <div class="asset-card tile-card">
                              <Show when={view() === 'photos'}>
                                <Thumbnail
                                  tile
                                  cachedOnly={remoteAccess.cachedOnly()}
                                  asset={asset}
                                  tier={gridTier(
                                    Math.max(size.width, size.height),
                                    devicePixelRatio(),
                                  )}
                                  onKeyboardFocus={() => selectAsset(asset.id)}
                                  selected={selection.isSelected(asset.id)}
                                  focused={selectedId() === asset.id}
                                  tabbable={size.tabbable}
                                  onSelect={(event) => selectAsset(asset.id, event)}
                                  onOpen={() => openAsset(asset)}
                                  onMenu={(point) => openAssetMenu(asset, point)}
                                />
                              </Show>
                              <Show when={burst() && burst()!.stackCount > 1}>
                                <button
                                  type="button"
                                  class="tile-burst-badge"
                                  aria-expanded={burst()!.isStackExpanded}
                                  aria-label={
                                    burst()!.isStackExpanded
                                      ? `收起连拍组（共 ${burst()!.stackCount} 张）`
                                      : `展开连拍组（共 ${burst()!.stackCount} 张）`
                                  }
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    const sid = burst()!.stackId;
                                    if (sid) toggleStackExpanded(sid);
                                  }}
                                >
                                  <Icon name="copy" size={12} />
                                  <span>
                                    {burst()!.isStackExpanded
                                      ? '收起连拍'
                                      : `叠 ${burst()!.stackCount} 张`}
                                  </span>
                                </button>
                              </Show>
                              <Show when={asset.variants?.length}>
                                <div
                                  class="asset-variants"
                                  aria-label={`${asset.filename} 配对文件`}
                                >
                                  <For each={asset.variants}>
                                    {(variant) => (
                                      <button
                                        class="button small"
                                        aria-label={`打开 ${variant.filename} ${variant.kind === 'raw' ? 'RAW' : 'JPEG'}`}
                                        title={variant.filename}
                                        onClick={() =>
                                          openAsset(
                                            variant,
                                            variantViewerIds(assets(), asset.id, variant.id),
                                            {
                                              useLibraryQueue: true,
                                              replaceRepresentativeId: asset.id,
                                            },
                                          )
                                        }
                                      >
                                        {variant.kind === 'raw' ? 'RAW' : 'JPEG'}
                                      </button>
                                    )}
                                  </For>
                                </div>
                              </Show>
                            </div>
                          );
                        }}
                      </JustifiedGrid>
                      <Show when={catalog.first() + assets().length < total()}>
                        <div
                          class="load-more"
                          ref={(element) => {
                            const observer = new IntersectionObserver(
                              (entries) =>
                                setNearEnd(entries.some((entry) => entry.isIntersecting)),
                              { root: collectionScroll, rootMargin: '800px 0px' },
                            );
                            observer.observe(element);
                            rearmPaging = () => {
                              observer.unobserve(element);
                              observer.observe(element);
                            };
                            onCleanup(() => {
                              observer.disconnect();
                              rearmPaging = undefined;
                              setNearEnd(false);
                            });
                          }}
                        >
                          <span class="load-more-status" aria-live="polite">
                            {loading()
                              ? '正在载入更多照片…'
                              : `已载入 ${assets().length} / ${total()}`}
                          </span>
                          <button
                            class="button small"
                            aria-label={`载入更多（${assets().length} / ${total()}）`}
                            disabled={loading()}
                            onClick={() => {
                              setAutoPagingFailed(false);
                              void loadAssets(true);
                            }}
                          >
                            载入更多
                          </button>
                        </div>
                      </Show>
                    </Show>
                  </div>
                  <Show when={view() === 'photos'}>
                    <DateScrubber
                      items={displayAssets()}
                      sortBy={sort()}
                      onJumpToIndex={(index) => photoGrid?.scrollToIndex(index)}
                    />
                  </Show>
                  <Show
                    when={
                      view() === 'photos' && info() && selected() && !selectAllMatching.pending()
                    }
                  >
                    <>
                      <Show when={!detail.loading && detail()?.error}>
                        <div class="detail-error" role="alert">
                          {detail()!.error}
                          <button class="button small" onClick={() => refetchDetail()}>
                            重试
                          </button>
                        </div>
                      </Show>
                      <AssetInspector
                        asset={
                          detail()?.asset?.id === selected()!.id ? detail()!.asset! : selected()!
                        }
                        loading={detail.loading}
                        deferHistogram={remoteAccess.cachedOnly()}
                        management
                        busy={!!busy()}
                        onClose={() => setGridInfo(false)}
                        onRate={rate}
                        onColorLabel={(color) => void setInspectorColorLabel(color)}
                        onKeywordsUpdated={onInspectorKeywordsUpdated}
                        onResetCrop={resetCrop}
                        onCrop={() => openAsset(selected()!)}
                        onExport={() => selected() && setExportDialogIds([selected()!.id])}
                        onRefresh={desktop ? refreshOriginal : undefined}
                      />
                    </>
                  </Show>
                  <BatchDock
                    count={
                      selectAllMatching.pending() || view() !== 'photos' ? 0 : selectedIds().length
                    }
                    sharedRating={sharedSelectionRating()}
                    canTrash={canTrash()}
                    exportBusy={tasks.isRunning('export')}
                    trashBusy={!!busy()}
                    onMark={(mark) => void markSelection(mark)}
                    autoBusy={batchAutoBusy()}
                    onAutoEdits={() => void batchAutoEdits()}
                    onPasteEdits={() => void batchPasteEdits()}
                    onResetEdits={() => void batchResetEdits()}
                    onCollect={() => collectionActions.pick()}
                    onRemoveFromCollection={
                      activeCollection()?.kind === 'manual'
                        ? () => void collectionActions.remove()
                        : undefined
                    }
                    onExport={() => void exportSelection()}
                    onExportPreset={() => setExportDialogIds([...selectedIds()])}
                    onTrash={() => void trashSelection()}
                    onClear={clearPicked}
                  />
                </div>
                <Show when={selectAllMatching.pending()}>
                  <div class="photo-status" role="status">
                    <Spinner size="sm" />
                    正在全选 {total().toLocaleString()} 张匹配照片…
                    <Button size="sm" variant="ghost" onClick={selectAllMatching.cancel}>
                      取消全选
                    </Button>
                  </div>
                </Show>
                <Show when={photoActions.target()}>
                  {(asset) => (
                    <PhotoStatus
                      asset={asset()}
                      position={
                        displayAssets().length === assets().length
                          ? catalog.first() + indexOf(asset().id) + 1
                          : undefined
                      }
                      total={total()}
                      disabled={!!busy()}
                      onFlag={(flag) => void markSelection({ flag })}
                      onOpen={() => void openAsset(asset())}
                      onDismiss={selection.dismissActions}
                    />
                  )}
                </Show>
              </section>
            )}
          </Show>
        </Show>
        <WorkspaceSlot active={work.active()} prepare={!!work.draft()} label="工作流">
          <WorkPage
            bridge={work}
            libraries={visibleLibraries()}
            history={feedback.history}
            beforeRead={marks.settled}
            onError={setError}
            onLibrary={() => navigate('libraries')}
          />
        </WorkspaceSlot>
        <WorkspaceSlot active={section() === 'sources'} label="网络位置">
          <StorageWorkspace
            active={section() === 'sources'}
            sources={sources()}
            checkingIds={checkingSourceIds()}
            removableLibraries={removableLibraries()}
            onRelocateLibrary={(library) => void relocateLibrary(library)}
            onAdd={() => editSource()}
            onEdit={editSource}
            onUpdated={updateSource}
            onCreateLibrary={newLibrary}
            onRefresh={refreshSources}
            onRemove={(source) => setRemoving({ kind: 'source', item: source })}
          />
        </WorkspaceSlot>
        <WorkspaceSlot active={section() === 'cards'} label="导入">
          <ImportWorkspace
            active={section() === 'cards'}
            libraries={libraries()}
            externalImportRequest={pendingImportRequest()}
            droppedSource={drop.source()}
            onCreateLibrary={() => newLibrary()}
            onOpenLibrary={(library) => enterLibrary(library, false, true)}
            onBrowse={() => navigate('libraries')}
            onBatch={batchNav.open}
            onCreateWork={work.fromBatch}
            creatingWork={!!work.draft()}
            onWriteChecked={handleWriteChecked}
            onWriteWarning={setError}
            onReconnectSource={reconnectLibrarySource}
            onImported={batchNav.imported}
          />
        </WorkspaceSlot>
        <Show when={section() === 'settings'}>
          <Settings system={system()} onNavigate={navigate} />
        </Show>
        <FeedbackStack
          feedback={feedback}
          hideUndo={!!overlay()}
          startup={ready() ? undefined : '正在读取本机配置…'}
          undoBusy="正在放回原处…"
          onRetrySync={focusRefresh}
          onOpenImport={() => navigate('cards')}
        />
      </main>
      <Show when={dialog() === 'library'}>
        <LibraryDialog
          sources={sources()}
          initialSource={librarySource()}
          initialPrefix={libraryPrefix()}
          initialRoot={libraryRoot()}
          existing={editingLibrary()}
          onClose={() => setDialog(null)}
          fingerprint={indexJobs.fingerprint}
          onAdded={(library, bindingChanged) => {
            const wasEditing = !!editingLibrary();
            setLibraries((items) => [...items.filter((item) => item.id !== library.id), library]);
            setDialog(null);
            if (!wasEditing) enterLibrary(library);
            if (bindingChanged && library.id === libraryId()) void scanReboundLibrary(library);
            else if (!wasEditing || bindingChanged) void scan(library);
            else {
              if (library.id === libraryId()) void loadAssets();
              setNotice(`已保存 ${library.name} 的图片库设置。`);
            }
          }}
        />
      </Show>
      <Show when={permanentDelete()}>
        {(req) => (
          <PermanentDeleteDialog request={req()} onClose={() => setPermanentDelete(null)} />
        )}
      </Show>
      <Show when={removing()}>
        {(target) => (
          <ConfirmDialog
            title={target().kind === 'library' ? '移除图片库' : '移除存储源'}
            onClose={() => setRemoving(undefined)}
            onConfirm={removeItem}
            blocked={removalReferences().length > 0}
          >
            <p>确认移除“{target().item.name}”？</p>
            <p>
              {target().kind === 'library'
                ? '仅删除此图片库的索引、评级与裁剪配方。原始照片及目录不会删除，存储源连接保持不变。'
                : '仅删除连接配置与保存的登录凭据，不删除存储位置中的任何文件。如有图片库正在引用此来源，须先移除这些图片库。'}
            </p>
            <Show when={removalReferences().length}>
              <p>以下图片库正在使用此来源，请先在设置中更改存储位置或移除图片库：</p>
              <ul>
                <For each={removalReferences()}>{(library) => <li>{library.name}</li>}</For>
              </ul>
              <button
                class="button"
                onClick={() => {
                  setRemoving(undefined);
                  navigate('libraries');
                }}
              >
                管理关联图片库
              </button>
            </Show>
          </ConfirmDialog>
        )}
      </Show>
      <Show when={dialog() === 'storage'}>
        <StorageDialog
          sources={sources()}
          existing={editingSource()}
          onClose={() => setDialog(null)}
          onAdded={(source, verified) => {
            const wasEditing = !!editingSource();
            updateSource(
              verified ? { ...source, connected: true, availability: 'online' } : source,
            );
            remoteAccess.invalidate(source.id);
            void refreshLibraries();
            if (section() === 'libraries' && currentLibrary()?.storage_id === source.id) {
              catalog.refresh();
            }
            setDialog(null);
            if (!wasEditing && section() !== 'libraries' && section() !== 'cards') {
              setSection('sources');
            }
            setNotice(
              verified
                ? `已保存并连接 ${source.name}。`
                : `已保存 ${source.name}，可在“位置”中测试连接。`,
            );
          }}
        />
      </Show>
      <Show when={originalExportPlan()}>
        {(plan) => (
          <OriginalExportDialog
            plan={plan()}
            busy={tasks.isRunning('export')}
            onClose={() => setOriginalExportPlan(null)}
            onConfirm={(choice) => {
              const targets = targetsForOriginalChoice(plan(), choice);
              setOriginalExportPlan(null);
              void executeOriginalExport(targets);
            }}
          />
        )}
      </Show>
      <Show when={exportDialogIds()}>
        {(ids) => {
          const sample = assets().find((item) => item.id === ids()[0]);
          const resolved = sample
            ? resolveSaveDestination(sample, readEditSavePreferences(), desktop)
            : { directory: '', createParentDir: false };
          const sampleRecipe = sample ? normalizeRecipe(sample.edit, sample.crop) : undefined;
          const srScale = ids().length === 1 && sampleRecipe ? sampleRecipe.super_res.scale : 1;
          const srDims =
            ids().length === 1 && sampleRecipe
              ? computeSuperResExportDims(sample, sampleRecipe)
              : undefined;
          return (
            <ExportDialog
              count={ids().length}
              sample={sample}
              suggestedDirectory={resolved.directory || undefined}
              createParentDir={resolved.createParentDir}
              superResScale={srScale}
              superResDims={srDims}
              busy={tasks.isRunning('export')}
              onClose={() => setExportDialogIds(null)}
              onConfirm={(recipe, dir, createParentDir) =>
                void exportWithRecipe(ids(), recipe, dir, createParentDir)
              }
            />
          );
        }}
      </Show>
      <Show when={overlay()}>
        {(context) => (
          <EmbeddedViewer
            marks={marks}
            history={feedback.history}
            initialAssetId={context().id}
            initialAssetIds={context().ids}
            initialAssets={assets()}
            initialMode={context().mode}
            initialQueue={context().queue}
            removable={currentLibrary()?.removable}
            removableLocation={
              currentLibrary()?.removable
                ? currentLibrary()?.volume_label
                  ? `移动磁盘 · ${currentLibrary()!.volume_label} · ${currentLibrary()!.root}`
                  : `移动磁盘 · ${currentLibrary()!.root}`
                : undefined
            }
            onClose={closeOverlay}
            onCurrent={(id) => (viewerCurrent = id)}
            onAssetChanged={(asset) => void acceptAsset(asset)}
            onOpenAiSettings={() => {
              closeOverlay();
              history.replaceState(null, '', '#settings-ai');
              window.dispatchEvent(new HashChangeEvent('hashchange'));
              navigate('settings');
            }}
            onTrashed={() => {
              catalog.refresh();
              collectionActions.membershipChanged();
              void refreshFolders();
            }}
          />
        )}
      </Show>
      <Show when={collectionEditor()} keyed>
        {(state) => (
          <CollectionEditorDialog
            request={state}
            batches={batches()}
            cameras={facets()?.cameras.map((item) => item.value)}
            keywords={libraryKeywords().map((item) => item.path)}
          />
        )}
      </Show>
      <Show when={collectionPicker()} keyed>
        {(state) => <CollectionPickerDialog request={state} collections={collections()} />}
      </Show>
      <Show when={commandPaletteOpen()}>
        <CommandPalette
          source={{
            libraries: visibleLibraries(),
            activeLibrary: currentLibrary() ?? null,
            collections: collections(),
            folders: folders()?.folders ?? [],
            burstStacksEnabled: burstStacks(),
          }}
          onClose={() => setCommandPaletteOpen(false)}
          onSelect={executeCommand}
        />
      </Show>
    </AppShell>
  );
}

const BURST_STACKS_KEY = 'nebulume.burst-stacks';
function readBurstStacks() {
  try {
    return localStorage.getItem(BURST_STACKS_KEY) === 'true';
  } catch {
    return false;
  }
}

const FILTERS_OPEN_KEY = 'nebulume.filters-open';
function readFiltersOpen() {
  try {
    return localStorage.getItem(FILTERS_OPEN_KEY) === 'true';
  } catch {
    return false;
  }
}
function readThumbSize() {
  try {
    const value = Number(localStorage.getItem('nebulume.thumbnail-size'));
    return value >= 150 && value <= 320 ? value : 210;
  } catch {
    return 210;
  }
}
function saveThumbSize(value: number) {
  try {
    localStorage.setItem('nebulume.thumbnail-size', String(value));
  } catch {
    /* The preference remains effective for this session. */
  }
}
