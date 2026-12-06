import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  on,
  onCleanup,
  onMount,
} from 'solid-js';
import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  cancelSuperRes,
  chooseDirectory,
  chooseExternalApp,
  chooseSave,
  desktop,
  execute,
  openExternal,
  prepareSuperResBase,
  revealInFolder,
  viewerContext,
  type SuperResProgressEvent,
} from './api';
import ExportDialog from './ExportDialog';
import OriginalExportDialog from './OriginalExportDialog';
import { readLastExportState, type ExportRecipe } from './export-presets';
import { readEditSavePreferences, resolveSaveDestination } from './edit-preferences';
import { previewCrossOrigin, previewUrl } from './preview-url';
import AssetInspector from './AssetInspector';
import CompareStage from './CompareStage';
import { fitCropToAspect, resolveAspectRatio, type AspectPreset } from './crop-aspect';
import EditLeftRail from './edit/EditLeftRail';
import EditPanel from './edit/EditPanel';
import {
  nextCropOverlay,
  type CropOverlayKind,
} from './edit/crop-geometry';
import {
  activeRecipeSections,
  applySections,
  computeSuperResExportDims,
  defaultRecipe,
  describeRecipeDiff,
  isFullCrop,
  normalizeRecipe,
  pruneAutoMetaForDiff,
  readRecipeClipboard,
  recipesEqual,
  serializeRecipeForApi,
  writeRecipeClipboard,
  type AutoHistoryMeta,
  type EditHistoryEntry,
  type EditRecipe,
  type SuperResScale,
} from './edit/recipe';
import type { LiveHistogram, ThresholdMode } from './edit/webgl-engine';
import PhotoView, {
  decodedThumbnail,
  rememberDecodedPreview,
  type PhotoViewportController,
  type PhotoViewportState,
} from './PhotoView';
import VideoStage from './VideoStage';
import { prefetchViewerImage, setViewerFramePoolLimit } from './viewer-frame-cache';
import {
  VIEWER_PREFETCH_CHANGED_EVENT,
  buildPrefetchOrder,
  prefetchPlanFor,
  readViewerPrefetchMode,
  type ViewerPrefetchMode,
} from './prefetch-preferences';
import Icon from './Icon';
import {
  describePairBadge,
  errorMessage,
  fullCrop,
  imageRequestKey,
  isTextEntry,
  resolveEffectivePreferRaw,
  validCrop,
  type Asset,
  type AssetIdsResult,
  type AssetListOptions,
  type AssetListResult,
  type ColorLabel,
  type Crop,
  type Flag,
  type FocusInfo,
  type Preview,
  type XmpSyncReport,
} from './model';
import { viewerIds } from './workspace';
import { focusPresentation } from './viewer-focus';
import {
  AUTO_ADVANCE_MS,
  CULL_MARK_ANIMATION_MS,
  compareWindow,
  cullKeyAction,
  markOf,
  nextAfterMark,
  ratingStepDelta,
  readAutoAdvanceMode,
  snapshotQueue,
  stepRating,
  toggleAutoAdvanceMode,
  writeAutoAdvanceMode,
  type AutoAdvanceMode,
  type AutoAdvanceSpeed,
  type Mark,
} from './culling';
import { CullBar } from './CullPanel';
import { Button, IconButton, Segmented, Toggle, createHud } from './ui';
import { createUndoHistory, keyToColorLabel, markHudText, type UndoEntry } from './undo';
import ViewerOverlay from './ViewerOverlay';
import { readOverlayFades, readToolbarAutoHide } from './overlay-layout';
import Filmstrip from './Filmstrip';
import CullReview from './CullReview';
import {
  exportOriginals,
  exportPhotos,
  exportSummary,
  originalExportSummary,
  resolveOriginalExportPlan,
  restorePhotos,
  targetsForOriginalChoice,
  trashPhotos,
  trashSummary,
  type OriginalExportPlan,
  type OriginalExportTarget,
} from './photo-actions';
import { FolderBrowser, listFolder } from './folder-browser';
import ContextMenu, { type ContextMenuState } from './ContextMenu';
import type { Library } from './model';
import './viewer-focus.css';
import './viewer-chrome.css';
import './cull.css';

export type ViewerMode = 'view' | 'cull';
export interface CullQueue {
  library_id: string;
  options: AssetListOptions;
}

export default function Viewer(props: {
  initialAssetId?: string;
  initialAssetIds?: string[];
  initialAssets?: Asset[];
  initialMode?: ViewerMode;
  initialQueue?: CullQueue;
  initialReplaceRepresentativeId?: string;
  onClose?: () => void;
  onAssetChanged?: (asset: Asset) => void;
  /** The photo on screen, so the library can return to it when the viewer closes. */
  onCurrent?: (id: string) => void;
  /** Photos left the library (moved to the Trash or put back). */
  onTrashed?: () => void;
  /** Navigate to Settings -> AI & Super-Resolution packs (embedded viewer only). */
  onOpenAiSettings?: () => void;
}) {
  const focusHelpId = createUniqueId();
  const initialMap: Record<string, Asset> = {};
  if (props.initialAssets) {
    for (const each of props.initialAssets) initialMap[each.id] = each;
  }
  const initialKnown = props.initialAssetId ? initialMap[props.initialAssetId] : undefined;
  const [ids, setIds] = createSignal<string[]>(props.initialAssetIds || []);
  const [id, setId] = createSignal(props.initialAssetId);
  const [asset, setAsset] = createSignal<Asset | undefined>(initialKnown);
  // The photo shown before the current load began; its frame stays dimmed behind the
  // spinner when the next photo has no decoded thumbnail yet, so the stage never flashes empty.
  const [previousFrame, setPreviousFrame] = createSignal<string>();
  const [loading, setLoading] = createSignal(!initialKnown);
  const [error, setError] = createSignal('');
  const [notice, setNoticeRaw] = createSignal('');
  const [noticeAction, setNoticeAction] = createSignal<{ label: string; onClick: () => void } | null>(
    null,
  );
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  let noticePaused = false;
  function clearNotice() {
    clearTimeout(noticeTimer);
    noticeTimer = undefined;
    noticePaused = false;
    setNoticeRaw('');
    setNoticeAction(null);
  }
  function scheduleNoticeDismiss() {
    clearTimeout(noticeTimer);
    if (!notice() || noticePaused) return;
    noticeTimer = setTimeout(() => {
      noticeTimer = undefined;
      noticePaused = false;
      setNoticeRaw('');
      setNoticeAction(null);
    }, 3600);
  }
  function setNotice(msg: string, action?: { label: string; onClick: () => void }) {
    clearTimeout(noticeTimer);
    noticeTimer = undefined;
    noticePaused = false;
    setNoticeRaw(msg);
    setNoticeAction(action ?? null);
    if (msg) scheduleNoticeDismiss();
  }
  onCleanup(() => {
    clearTimeout(noticeTimer);
  });
  const [busy, setBusy] = createSignal('');
  const [info, setInfo] = createSignal(false);
  const [editOpen, setEditOpen] = createSignal(false);
  const [editRecipe, setEditRecipe] = createSignal<EditRecipe>(
    normalizeRecipe(initialKnown?.edit, initialKnown?.crop),
  );
  const [editSessionBaseline, setEditSessionBaseline] = createSignal<EditRecipe>(
    normalizeRecipe(initialKnown?.edit, initialKnown?.crop),
  );
  let editHistorySeq = 0;
  const makeInitialHistory = (recipe: EditRecipe): EditHistoryEntry[] => [
    {
      id: ++editHistorySeq,
      key: 'init',
      label: '进入编辑',
      detail: '初始状态',
      timestamp: Date.now(),
      recipe,
    },
  ];
  const [editHistory, setEditHistory] = createSignal<EditHistoryEntry[]>(
    makeInitialHistory(normalizeRecipe(initialKnown?.edit, initialKnown?.crop)),
  );
  const [editHistoryIndex, setEditHistoryIndex] = createSignal(0);
  const currentEditHistoryEntry = createMemo(() => editHistory()[editHistoryIndex()]);
  const canEditUndo = createMemo(() => editHistoryIndex() > 0);
  const canEditRedo = createMemo(() => editHistoryIndex() < editHistory().length - 1);
  const editSessionDirty = createMemo(
    () => !recipesEqual(editRecipe(), editSessionBaseline()),
  );
  let lastEditBurstAt = 0;
  let lastEditBurstKey = '';
  const [editSaving, setEditSaving] = createSignal(false);
  const [editSaveError, setEditSaveError] = createSignal('');
  const [rawFallbackIds, setRawFallbackIds] = createSignal<Set<string>>(new Set());
  const isRawFallback = (assetId?: string) => !!assetId && rawFallbackIds().has(assetId);
  const markRawFallback = (assetId: string) => {
    setRawFallbackIds((prev) => {
      if (prev.has(assetId)) return prev;
      const next = new Set(prev);
      next.add(assetId);
      return next;
    });
    setNotice('此 RAW 暂不支持传感器原始显影，已自动回退至相机内嵌预览进行编辑。');
  };
  interface ActiveSuperResJob {
    jobId: string;
    assetId: string;
    filename: string;
    scale: 2 | 4;
    srcW: number;
    srcH: number;
    visible: boolean;
    cancelling: boolean;
    phase: SuperResProgressEvent['phase'];
    completedTiles: number;
    totalTiles: number;
    percent: number;
    engine: string;
    executionProvider: string;
  }
  const [srJob, setSrJob] = createSignal<ActiveSuperResJob | null>(null);
  const [srReadyTick, setSrReadyTick] = createSignal(0);
  const [srPreviewBypassedIds, setSrPreviewBypassedIds] = createSignal<Set<string>>(new Set());
  let srMaskDelayTimer: ReturnType<typeof setTimeout> | undefined;
  let srAbortController: AbortController | undefined;
  let viewerDisposed = false;
  let srJobSeq = 0;
  let srCancelBtnRef: HTMLButtonElement | undefined;
  const [autoTriggerSeq, setAutoTriggerSeq] = createSignal(0);
  let autoSaveTimer: ReturnType<typeof setTimeout> | undefined;
  let pendingSaveSnapshot: { assetId: string; recipe: EditRecipe } | null = null;
  let activeSavePromise: Promise<boolean> | null = null;
  let pendingStartCropForId: string | null = null;
  onCleanup(() => {
    viewerDisposed = true;
    clearTimeout(autoSaveTimer);
    autoSaveTimer = undefined;
    clearTimeout(srMaskDelayTimer);
    srMaskDelayTimer = undefined;
    srAbortController?.abort();
    const runningSr = srJob();
    if (runningSr) {
      void cancelSuperRes(runningSr.jobId).catch(() => undefined);
    }
    if (pendingSaveSnapshot) {
      void flushEditSave();
    }
  });
  createEffect(
    on(
      () => srJob()?.visible ?? false,
      (visible, prev) => {
        if (visible) {
          queueMicrotask(() => srCancelBtnRef?.focus({ preventScroll: true }));
        } else if (prev) {
          queueMicrotask(() => container?.focus({ preventScroll: true }));
        }
      },
    ),
  );
  const [variantToSlot, setVariantToSlot] = createSignal<Record<string, string>>({});
  let explicitVariantChoice: { slotId: string; variantId: string } | null = null;
  const [photoViewport, setPhotoViewport] = createSignal<PhotoViewportState | null>(null);
  let viewportCtrl: PhotoViewportController | undefined;
  const [liveHistogram, setLiveHistogram] = createSignal<LiveHistogram | null>(null);
  const [cropOverlay, setCropOverlay] = createSignal<CropOverlayKind>('thirds');
  const [straightenActive, setStraightenActive] = createSignal(false);
  const [eyedropperActive, setEyedropperActive] = createSignal(false);
  const [showBefore, setShowBefore] = createSignal(false);
  const [splitBeforeAfter, setSplitBeforeAfter] = createSignal(false);
  const [thresholdMode, setThresholdMode] = createSignal<ThresholdMode>('none');
  const [selectedMaskId, setSelectedMaskId] = createSignal<string | null>(null);
  const [maskOverlayVisible, setMaskOverlayVisible] = createSignal(false);
  const [maskPanelTriggerSeq, setMaskPanelTriggerSeq] = createSignal(0);
  const activeSelectedMask = createMemo(() => {
    const masks = editRecipe().masks;
    if (!masks.length) return null;
    const id = selectedMaskId();
    if (!id) return null;
    return masks.find((m) => m.id === id) ?? null;
  });
  const [cropMode, setCropMode] = createSignal(false);
  const [crop, setCrop] = createSignal<Crop>({ ...(initialKnown?.crop || fullCrop) });
  const [controls, setControls] = createSignal(true);
  const [controlFocus, setControlFocus] = createSignal(false);
  const [toolbarAutoHide, setToolbarAutoHide] = createSignal(readToolbarAutoHide(localStorage));
  const [toolbarAwake, setToolbarAwake] = createSignal(true);
  const [isFullscreen, setIsFullscreen] = createSignal(false);
  let viewerEnteredFullscreen = false;
  const [navDir, setNavDir] = createSignal<1 | -1>(1);
  const [previewPending, setPreviewPending] = createSignal(true);
  const [previewFailed, setPreviewFailed] = createSignal(false);
  const [previewKey, setPreviewKey] = createSignal('');
  const [previewMapping, setPreviewMapping] = createSignal<Preview['coordinate_mapping']>();
  const [focusEnabled, setFocusEnabled] = createSignal(false);
  const [focusData, setFocusData] = createSignal<FocusInfo>();
  const [focusLoading, setFocusLoading] = createSignal(false);
  const [focusError, setFocusError] = createSignal('');
  const [refreshing, setRefreshing] = createSignal(false);
  const [mode, setMode] = createSignal<ViewerMode>(props.initialMode || 'view');
  const [cullView, setCullView] = createSignal<'single' | 'compare'>('single');
  const [compareCount, setCompareCount] = createSignal<2 | 4>(2);
  const [compareAnchor, setCompareAnchor] = createSignal(0);
  const [compareSync, setCompareSync] = createSignal(true);
  const [clippingEnabled, setClippingEnabled] = createSignal(false);
  const [preferRaw, setPreferRaw] = createSignal(false);
  const [cropPreset, setCropPreset] = createSignal<AspectPreset>('free');
  const [cropSwapped, setCropSwapped] = createSignal(false);
  const OVERLAY_VISIBLE_KEY = 'nebulume.viewer.overlay-visible';
  const STRIP_VISIBLE_KEY = 'nebulume.viewer.strip-visible';
  const LEGACY_STRIP_KEY = 'nebulume.cull.strip-visible';
  const LEFT_RAIL_KEY = 'nebulume.edit.left-rail';
  const readBoolPref = (key: string, fallback: boolean) => {
    try {
      const raw = localStorage.getItem(key);
      if (raw === 'true') return true;
      if (raw === 'false') return false;
    } catch {
      /* Session fallback. */
    }
    return fallback;
  };
  const writeBoolPref = (key: string, value: boolean) => {
    try {
      localStorage.setItem(key, String(value));
    } catch {
      /* Session fallback. */
    }
  };
  const [overlayVisible, setOverlayVisibleRaw] = createSignal(
    readBoolPref(OVERLAY_VISIBLE_KEY, true),
  );
  const setOverlayVisible = (next: boolean | ((prev: boolean) => boolean)) => {
    setOverlayVisibleRaw((prev) => {
      const resolved = typeof next === 'function' ? next(prev) : next;
      writeBoolPref(OVERLAY_VISIBLE_KEY, resolved);
      return resolved;
    });
  };
  const [stripVisible, setStripVisibleRaw] = createSignal(
    readBoolPref(STRIP_VISIBLE_KEY, readBoolPref(LEGACY_STRIP_KEY, true)),
  );
  const toggleStripVisible = () => {
    setStripVisibleRaw((prev) => {
      const next = !prev;
      writeBoolPref(STRIP_VISIBLE_KEY, next);
      return next;
    });
  };
  const [leftRailOpen, setLeftRailOpenRaw] = createSignal(
    readBoolPref(LEFT_RAIL_KEY, typeof window === 'undefined' ? true : window.innerWidth >= 1360),
  );
  const toggleLeftRail = () => {
    setLeftRailOpenRaw((prev) => {
      const next = !prev;
      writeBoolPref(LEFT_RAIL_KEY, next);
      return next;
    });
  };
  const [prefetchMode, setPrefetchMode] = createSignal<ViewerPrefetchMode>(
    readViewerPrefetchMode(),
  );
  const [editingOverlay, setEditingOverlay] = createSignal(false);
  const [autoAdvanceMode, setAutoAdvanceMode] = createSignal<AutoAdvanceMode>(
    readAutoAdvanceMode(),
  );
  const autoAdvance = () => autoAdvanceMode() !== 'off';
  const [pulse, setPulse] = createSignal<{ kind: 'rate' | 'flag'; value: string; key: number }>();
  const [zoomToggle, setZoomToggle] = createSignal(0);
  const [compareAssets, setCompareAssets] = createSignal<Record<string, Asset>>({});
  const [queueLoading, setQueueLoading] = createSignal(false);
  // Opened from a file: browse its folder, and offer to make the folder a library.
  const [folder, setFolder] = createSignal<FolderBrowser>();
  const [outside, setOutside] = createSignal(false);
  const [menu, setMenu] = createSignal<ContextMenuState>();
  const [exportTargets, setExportTargets] = createSignal<string[] | null>(null);
  const [exportSuggestion, setExportSuggestion] = createSignal<{
    directory?: string;
    createParentDir?: boolean;
  }>({});
  const [originalExportPlan, setOriginalExportPlan] = createSignal<OriginalExportPlan | null>(null);
  // Culling & instant navigation: known photos for the strip, counts, and zero-jump switching.
  const [items, setItems] = createSignal<Record<string, Asset>>(initialMap);
  const [seen, setSeen] = createSignal(new Set<string>());
  const [review, setReview] = createSignal(false);
  const remember = (list: Asset[]) =>
    setItems((map) => {
      const next = { ...map };
      for (const item of list) next[item.id] = item;
      return next;
    });
  const queueItems = createMemo(() => ids().flatMap((each) => items()[each] ?? []));
  const picks = createMemo(() => queueItems().filter((item) => item.flag === 'pick'));
  const rejects = createMemo(() => queueItems().filter((item) => item.flag === 'reject'));
  createEffect(
    on([id, mode], ([current, now]) => {
      if (!current || now !== 'cull' || seen().has(current)) return;
      setSeen((set) => new Set(set).add(current));
    }),
  );
  // Hydrate nearby filmstrip items across View, Cull, and Edit modes whenever the filmstrip is visible.
  const requested = new Set<string>();
  const slotId = createMemo(() => {
    const cur = id();
    if (!cur) return '';
    if (ids().includes(cur)) return cur;
    return variantToSlot()[cur] || cur;
  });
  const index = createMemo(() => ids().indexOf(slotId()));
  createEffect(
    on([ids, index, stripVisible, mode], ([list, at, stripOn, now]) => {
      if ((list.length <= 1 && now !== 'cull') || (!stripOn && now !== 'cull') || queueLoading())
        return;
      const currentId = id();
      const missing = list
        .slice(Math.max(0, at - 20), at + 21)
        .filter((each) => each !== currentId && !items()[each] && !requested.has(each));
      for (const each of missing) {
        requested.add(each);
        void execute<Asset>('asset.get', { id: each })
          .then((loaded) => remember([loaded]))
          .catch(() => requested.delete(each));
      }
    }),
  );
  const history = createUndoHistory(200);
  const hud = createHud();
  let toggleVideoPlay: (() => void) | undefined;
  let toggleVideoMute: (() => void) | undefined;
  let pulseTimer: ReturnType<typeof setTimeout> | undefined;
  let pendingAdvance: (() => void) | undefined;
  let container!: HTMLDivElement;
  let timer: ReturnType<typeof setTimeout>;
  let toolbarTimer: ReturnType<typeof setTimeout> | undefined;
  let request = 0;
  let focusRequest = 0;
  const revisions = new Map<string, number>();
  const sourceRevisions = new Map<string, number>();
  const focusCache = new Map<string, Promise<FocusInfo>>();
  // Between cold unindexed photos asset() may still be empty: fill the stage with a decoded thumb.
  const stagePlaceholder = () => {
    const next = id();
    return next ? decodedThumbnail({ id: next, preview_revision: revisions.get(next) }) : undefined;
  };
  // Once the current photo settles on screen, sequentially prefetch adjacent viewer-tier frames
  // in travel direction (`+1, +2, ..., +ahead`, then `-1, ..., -behind`) so forward/back swaps
  // land instantaneously without competing with the active image or with `+1`.
  createEffect(
    on([asset, navDir, prefetchMode, previewPending], ([current, dir, modePref, pending]) => {
      const plan = prefetchPlanFor(modePref);
      setViewerFramePoolLimit(plan.poolLimit);
      if (!current || compareIds().length || plan.ahead + plan.behind === 0) return;
      if (pending && current.kind !== 'video') return;
      const position = ids().indexOf(slotId());
      if (position < 0) return;
      const browser = folder();
      const firstAhead = ids()[position + dir] ?? ids()[position - dir];
      if (browser && firstAhead && FolderBrowser.isPlaceholder(firstAhead)) {
        void browser
          .resolve(firstAhead)
          .then((resolved) => {
            remember([resolved]);
            setIds([...browser.ids]);
          })
          .catch(() => undefined);
        return;
      }
      const neighbours = buildPrefetchOrder(ids(), position, dir, plan.ahead, plan.behind).filter(
        (each) => !FolderBrowser.isPlaceholder(each) && items()[each]?.kind !== 'video',
      );
      if (!neighbours.length) return;
      const isRemote = !!current.source_key;
      const tier = isRemote ? plan.remoteTier : plan.localTier;
      const sourceKind: 'local' | 'remote' = isRemote ? 'remote' : 'local';
      const controller = new AbortController();
      const delay = setTimeout(() => {
        void (async () => {
          for (const neighbour of neighbours) {
            if (controller.signal.aborted) break;
            const rev = revisions.get(neighbour) ?? items()[neighbour]?.preview_revision;
            try {
              const url = await Promise.resolve(
                previewUrl({ id: neighbour, preview_revision: rev }, tier),
              );
              if (controller.signal.aborted) break;
              const image = await prefetchViewerImage(url, controller.signal, sourceKind);
              rememberDecodedPreview(
                { id: neighbour, preview_revision: rev },
                image.src,
                image.naturalWidth,
                image.naturalHeight,
              );
            } catch {
              if (controller.signal.aborted) break;
            }
          }
        })();
      }, isRemote ? 120 : 28);
      onCleanup(() => {
        clearTimeout(delay);
        controller.abort();
      });
    }),
  );
  const focusKey = createMemo(() => {
    const current = asset();
    return !refreshing() && current?.id === id() && current && current.kind !== 'video'
      ? JSON.stringify({
          id: current.id,
          path: current.path,
          size: current.size,
          modified_at: current.modified_at,
          revision: current.preview_revision || 0,
        })
      : false;
  });
  const activeSuperResScale = createMemo<SuperResScale>(() => {
    const cur = asset();
    if (!editOpen() || !cur || cur.source_key) return 1;
    if (srPreviewBypassedIds().has(cur.id)) return 1;
    return editRecipe().super_res.scale;
  });
  const currentPreviewKey = createMemo(() => {
    const current = asset();
    const wantBase = cropMode() || editOpen();
    const effectiveRaw = current
      ? resolveEffectivePreferRaw(current, {
          editActive: editOpen(),
          cropMode: cropMode(),
          preferRaw: preferRaw(),
          rawUnavailable: rawUnavailable(current),
          rawFallback: isRawFallback(current.id),
        })
      : false;
    return current?.id === id() && current
      ? imageRequestKey(current, wantBase, effectiveRaw, activeSuperResScale())
      : false;
  });
  createEffect(
    on(focusKey, (key) => {
      const token = ++focusRequest;
      setFocusData(undefined);
      setFocusError('');
      setFocusLoading(!!key);
      if (!key) return;
      let pending = focusCache.get(key);
      if (!pending) {
        pending = execute<FocusInfo>('asset.focus', { id: JSON.parse(key).id });
        focusCache.set(key, pending);
      }
      void pending
        .then((result) => {
          if (token === focusRequest && key === focusKey()) setFocusData(result);
        })
        .catch((error) => {
          if (token === focusRequest && key === focusKey()) setFocusError(errorMessage(error));
        })
        .finally(() => {
          if (token === focusRequest) setFocusLoading(false);
        });
    }),
  );
  const focus = createMemo(() => {
    const data = focusData();
    return data ? focusPresentation(data, previewMapping()) : { regions: [], message: '' };
  });
  const focusUnavailableReason = createMemo(() => {
    if (!asset() || asset()?.id !== id() || loading()) return '正在读取影像…';
    if (asset()?.kind === 'video') return '视频文件无静态相机对焦点';
    if (cropMode()) return '裁剪时暂不显示对焦点';
    if (refreshing() || focusLoading()) return '正在检测对焦信息…';
    if (focusError()) return `对焦信息读取失败：${focusError()}`;
    const data = focusData();
    if (!data) return '正在检测对焦信息…';
    if (data.status !== 'available') return focus().message;
    if (previewPending() || previewKey() !== currentPreviewKey()) return '正在校验预览坐标…';
    if (previewFailed()) return '预览不可用，无法校验对焦坐标';
    return focus().regions.length ? '' : focus().message;
  });
  const focusVisible = createMemo(() => focusEnabled() && !focusUnavailableReason());
  const showControls = () =>
    controls() ||
    controlFocus() ||
    cropMode() ||
    editingOverlay() ||
    previewFailed() ||
    !!busy() ||
    !!error();
  const showToolbar = () =>
    !toolbarAutoHide() ||
    toolbarAwake() ||
    cropMode() ||
    editingOverlay() ||
    !!menu() ||
    !!error();
  function isControl(target: EventTarget | null) {
    return (
      target instanceof HTMLElement &&
      !!target.closest(
        '.viewer-chrome, .viewer-controls, .nl-video-bar, .compare-bar, .viewer-nav, .asset-inspector, .video-stage-fallback',
      )
    );
  }
  function recoverFocus(preferred?: HTMLElement | null) {
    if (!container?.isConnected) return;
    const active = document.activeElement;
    if (active && active !== document.body && active !== document.documentElement) return;
    // A button can lose focus when an async action disables or replaces it.
    // Recover only an empty document focus, never another field or control.
    const target =
      preferred?.isConnected && !preferred.matches(':disabled') ? preferred : container;
    target.focus({ preventScroll: true });
  }
  function scheduleToolbarSleep() {
    clearTimeout(toolbarTimer);
    toolbarTimer = setTimeout(() => {
      toolbarTimer = undefined;
      setToolbarAwake(false);
    }, 1500);
  }
  function activity() {
    setControls(true);
    clearTimeout(timer);
    timer = setTimeout(() => setControls(false), 2400);
  }
  function pointerMoveActivity(event: PointerEvent) {
    activity();
    if (!toolbarAutoHide()) return;
    const inTopZone =
      event.clientY <= 64 ||
      (event.target instanceof HTMLElement && !!event.target.closest('.nl-viewer-bar'));
    if (inTopZone) {
      clearTimeout(toolbarTimer);
      toolbarTimer = undefined;
      setToolbarAwake(true);
    } else if (toolbarAwake() && !toolbarTimer) {
      scheduleToolbarSleep();
    }
  }
  async function loadAsset(nextId: string) {
    const runningSr = srJob();
    if (runningSr && runningSr.assetId !== nextId) {
      srAbortController?.abort();
      clearTimeout(srMaskDelayTimer);
      srMaskDelayTimer = undefined;
      setSrJob(null);
      void cancelSuperRes(runningSr.jobId).catch(() => undefined);
    }
    const token = ++request;
    setPreviewFailed(false);
    setError('');
    setNotice('');
    const preserveStartCrop = pendingStartCropForId === nextId;
    setCropMode(preserveStartCrop);
    setStraightenActive(false);
    setEyedropperActive(false);
    setShowBefore(false);
    setThresholdMode('none');
    setSelectedMaskId(null);
    setMaskOverlayVisible(false);
    setLiveHistogram(null);
    setCropPreset('free');
    setCropSwapped(false);
    setEditSaveError('');

    const browser = folder();
    const known = !FolderBrowser.isPlaceholder(nextId) ? items()[nextId] : undefined;
    if (known) {
      const pending = optimistic.get(nextId);
      const immediate = pending
        ? { ...known, rating: pending.rating, flag: pending.flag }
        : known;
      const rev = revisions.get(nextId) ?? immediate.preview_revision;
      const srcRev = sourceRevisions.get(nextId) ?? immediate.source_revision;
      setAsset({
        ...immediate,
        ...(rev !== undefined ? { preview_revision: rev } : {}),
        ...(srcRev !== undefined ? { source_revision: srcRev } : {}),
      });
      setCrop({ ...(immediate.crop || fullCrop) });
      const immediateNorm = normalizeRecipe(immediate.edit, immediate.crop);
      setEditRecipe(immediateNorm);
      setEditSessionBaseline(immediateNorm);
      setEditHistory(makeInitialHistory(immediateNorm));
      setEditHistoryIndex(0);
      lastEditBurstAt = 0;
      lastEditBurstKey = '';
      setLoading(false);
    } else {
      setLoading(true);
      const leaving = asset();
      if (leaving && leaving.id !== nextId) {
        setPreviousFrame(
          decodedThumbnail({ id: leaving.id, preview_revision: revisions.get(leaving.id) }),
        );
      }
    }

    try {
      if (browser && FolderBrowser.isPlaceholder(nextId)) {
        const opened = await browser.resolve(nextId);
        if (token !== request || id() !== nextId) return;
        remember([opened]);
        setIds([...browser.ids]);
        setId(opened.id);
        return;
      }
      const loaded = await execute<Asset>('asset.get', { id: nextId });
      const pending = optimistic.get(nextId);
      const next = pending ? { ...loaded, rating: pending.rating, flag: pending.flag } : loaded;
      remember([next]);
      if (token === request && id() === nextId) {
        // When navigating inside Edit mode with prefer_raw enabled, seamlessly step onto the paired RAW variant
        // while preserving the queue slot index so the counter and next/prev navigation never lose track.
        const currentSlot = ids().includes(next.id) ? next.id : variantToSlot()[next.id] || next.id;
        const userExplicitForSlot =
          explicitVariantChoice &&
          explicitVariantChoice.slotId === currentSlot &&
          explicitVariantChoice.variantId === next.id;
        if (
          editOpen() &&
          !userExplicitForSlot &&
          readEditSavePreferences().pairTarget === 'prefer_raw' &&
          next.kind !== 'raw' &&
          Array.isArray(next.variants) &&
          next.variants.length === 2
        ) {
          const rawVariant = next.variants.find((v) => v.kind === 'raw' && v.id !== next.id);
          if (rawVariant) {
            if (pendingStartCropForId === next.id) {
              pendingStartCropForId = rawVariant.id;
            }
            setVariantToSlot((prev) => ({ ...prev, [rawVariant.id]: currentSlot }));
            setId(rawVariant.id);
            return;
          }
        }
        const rev = revisions.get(next.id) ?? next.preview_revision;
        const srcRev = sourceRevisions.get(next.id) ?? next.source_revision;
        setAsset((previous) => {
          const keepEnrichedMeta =
            previous?.id === next.id &&
            Object.keys(next.metadata || {}).length === 0 &&
            Object.keys(previous.metadata || {}).length > 0;
          return {
            ...next,
            width: next.width || (previous?.id === next.id ? previous.width : undefined),
            height: next.height || (previous?.id === next.id ? previous.height : undefined),
            metadata: keepEnrichedMeta ? previous!.metadata : next.metadata,
            ...(rev !== undefined ? { preview_revision: rev } : {}),
            ...(srcRev !== undefined ? { source_revision: srcRev } : {}),
          };
        });
        setCrop({ ...(next.crop || fullCrop) });
        const normalizedLoaded = normalizeRecipe(next.edit, next.crop);
        setEditRecipe(normalizedLoaded);
        setEditSessionBaseline(normalizedLoaded);
        setEditHistory(makeInitialHistory(normalizedLoaded));
        setEditHistoryIndex(0);
        lastEditBurstAt = 0;
        lastEditBurstKey = '';
        if (pendingStartCropForId === next.id) {
          pendingStartCropForId = null;
          setCropMode(true);
        }
        document.title = `${next.filename} — Lumen`;
        // Only a viewer window names itself; inside the library window the title stays.
        if (desktop && !props.onClose) await getCurrentWindow().setTitle(document.title);
      }
    } catch (e) {
      if (pendingStartCropForId === nextId) pendingStartCropForId = null;
      if (token === request && id() === nextId) {
        if (!known) setAsset(undefined);
        setError(errorMessage(e));
      }
    } finally {
      if (token === request) setLoading(false);
    }
  }
  createEffect(
    on(id, (next) => {
      if (next) props.onCurrent?.(next);
      if (next) void loadAsset(next);
    }),
  );
  async function adoptFolder(startId: string) {
    try {
      const start = await execute<Asset>('asset.get', { id: startId });
      const [listing, libraries] = await Promise.all([
        listFolder(start.path),
        execute<Library[]>('library.list').catch(() => [] as Library[]),
      ]);
      // A hidden library holds files opened outside every visible one.
      setOutside(!libraries.some((library) => library.id === start.library_id));
      if (!listing || ids().length > 1) return;
      const browser = new FolderBrowser(listing, startId);
      setFolder(browser);
      setIds([...browser.ids]);
    } catch {
      /* The single photo stays viewable. */
    }
  }
  async function addFolderToLibraries() {
    const browser = folder();
    const target = asset();
    if (!target) return;
    const root = browser?.listing.folder ?? target.path.replace(/[\\/][^\\/]+$/, '');
    const name = root.split(/[\\/]/).filter(Boolean).at(-1) || root;
    await action(`正在把 ${name} 加入图片库…`, async () => {
      const library = await execute<Library>('library.add', { name, root, pair_raw_jpeg: true });
      const result = await execute<{ indexed: number }>('library.scan', { library_id: library.id });
      setOutside(false);
      setNotice(`已加入图片库“${library.name}”，索引了 ${result.indexed} 张。`);
      if (desktop) await emit('library-changed', { library_id: library.id }).catch(() => undefined);
    });
  }
  function moreMenu(event: MouseEvent) {
    const target = asset();
    const button = event.currentTarget as HTMLElement;
    const rect = button.getBoundingClientRect();
    const local = !!target && !target.source_key;
    setMenu({
      x: rect.right - 232,
      y: rect.bottom + 4,
      label: '更多',
      returnFocus: button,
      items: [
        {
          label: '导出原片…',
          icon: 'download',
          disabled: !target || !!busy() || cropMode(),
          onSelect: () => void exportImage(),
        },
        {
          label: '导出成片（JPEG）…',
          icon: 'export',
          shortcut: '⌘⇧E',
          disabled: !target || target.kind === 'video' || !!busy() || cropMode(),
          onSelect: () => void saveEditedWork(),
        },
        ...(desktop && local
          ? [
              {
                label: '在文件夹中显示',
                icon: 'folder-open' as const,
                disabled: !target?.path,
                onSelect: () =>
                  void revealInFolder(target!.path).catch((e) => setError(errorMessage(e))),
              },
              {
                label: '用默认应用打开',
                icon: 'external-link' as const,
                disabled: !target?.path,
                onSelect: () =>
                  void openExternal({ id: target!.id, path: target!.path }).catch((e) =>
                    setError(errorMessage(e)),
                  ),
              },
              {
                label: '选择外部精修软件打开…',
                icon: 'app-window' as const,
                disabled: !target?.path,
                onSelect: () =>
                  void chooseExternalApp()
                    .then((app) => {
                      if (app) return openExternal({ id: target!.id, path: target!.path, appPath: app });
                    })
                    .catch((e) => setError(errorMessage(e))),
              },
            ]
          : []),
        ...(target
          ? [
              {
                label: '写入 .xmp 伴随文件',
                icon: 'file' as const,
                disabled: !!busy(),
                onSelect: () => void syncViewerXmp('write'),
              },
              {
                label: '从 .xmp 重新读取标记',
                icon: 'refresh' as const,
                disabled: !!busy(),
                onSelect: () => void syncViewerXmp('read'),
              },
            ]
          : []),
        ...(desktop
          ? [
              {
                label: '重新读取原图',
                icon: 'refresh' as const,
                disabled: !target || !!busy() || cropMode(),
                onSelect: () => void refreshOriginal(),
              },
            ]
          : []),
        { label: '全屏', icon: 'expand', shortcut: 'F', onSelect: () => void fullscreen() },
        {
          label: '复制文件路径',
          icon: 'copy',
          disabled: !target?.path,
          onSelect: () =>
            void navigator.clipboard
              .writeText(target!.path)
              .then(() => setNotice('已复制文件路径。'))
              .catch(() => setError('无法写入剪贴板。')),
        },
        'separator',
        {
          label: '在图片库中显示',
          icon: 'grid',
          disabled: !target || outside(),
          onSelect: () => void manager(),
        },
        ...(outside()
          ? [
              {
                label: '把此文件夹加入图片库…',
                icon: 'folder-plus' as const,
                onSelect: () => void addFolderToLibraries(),
              },
            ]
          : []),
        {
          label: '编辑叠加信息…',
          icon: 'layout-dashboard',
          onSelect: () => {
            setOverlayVisible(true);
            setEditingOverlay(true);
          },
        },
        ...(local
          ? [
              'separator' as const,
              {
                label: '移到废纸篓',
                icon: 'trash' as const,
                shortcut: '⌘⌫',
                danger: true,
                disabled: !!busy() || cropMode(),
                onSelect: () => void trash([target!.id]),
              },
            ]
          : []),
      ],
    });
  }
  let activeQueue: CullQueue | null | undefined;
  const hydratedPages = new Set<number>();
  let queueDisposed = false;
  const HYDRATE_PAGE_SIZE = 200;

  async function hydrateQueuePage(pageIndex: number) {
    const queue = activeQueue;
    if (!queue || queueDisposed || pageIndex < 0 || hydratedPages.has(pageIndex)) return;
    hydratedPages.add(pageIndex);
    try {
      const page = await execute<AssetListResult>('asset.list', {
        ...queue.options,
        library_id: queue.library_id,
        limit: HYDRATE_PAGE_SIZE,
        offset: pageIndex * HYDRATE_PAGE_SIZE,
      });
      if (!queueDisposed && page?.items?.length) remember(page.items);
    } catch {
      hydratedPages.delete(pageIndex);
    }
  }

  function hydrateAround(position: number) {
    if (!activeQueue || queueDisposed) return;
    const list = ids();
    if (!list.length || position < 0) return;
    const start = Math.max(0, position - 45);
    const end = Math.min(list.length - 1, position + 45);
    const map = items();
    const pagesToFetch = new Set<number>();
    for (let i = start; i <= end; i++) {
      if (!map[list[i]]) {
        pagesToFetch.add(Math.floor(i / HYDRATE_PAGE_SIZE));
      }
    }
    for (const pageIdx of pagesToFetch) {
      void hydrateQueuePage(pageIdx);
    }
  }

  let cullMetadataHydrated = false;
  createEffect(
    on([id, ids, mode], ([_currentId, list, currentMode]) => {
      const pos = index();
      if (pos >= 0 && activeQueue) hydrateAround(pos);
      if (currentMode === 'cull' && activeQueue && !cullMetadataHydrated && list.length > 0) {
        cullMetadataHydrated = true;
        void hydrateCullMetadata(activeQueue, list.length);
      }
    }),
  );

  async function hydrateCullMetadata(queue: CullQueue, totalIds: number) {
    // Hydrate full metadata in the background for moderate culling queues so pick/reject
    // counters and CullReview include pre-existing marks across the entire queue.
    const cap = Math.min(totalIds, 5000);
    for (let offset = 0; offset < cap; offset += 1000) {
      if (queueDisposed || activeQueue !== queue) return;
      try {
        const page = await execute<AssetListResult>('asset.list', {
          ...queue.options,
          library_id: queue.library_id,
          limit: 1000,
          offset,
        });
        if (queueDisposed || activeQueue !== queue) return;
        if (page?.items?.length) remember(page.items);
        if (!page?.items?.length || offset + page.items.length >= page.total) break;
      } catch {
        break;
      }
    }
  }

  async function adoptQueue(
    startId: string,
    seedIds: string[],
    queue?: CullQueue | null,
    replaceRepresentativeId?: string,
  ) {
    setIds(viewerIds(startId, seedIds));
    if (!queue) return;
    activeQueue = queue;
    hydratedPages.clear();
    cullMetadataHydrated = false;
    // Freeze membership once: marks made in this session never remove images.
    setQueueLoading(true);
    try {
      // Fast path: fetch every ordered, pair-collapsed ID in a single lightweight SQLite query
      // so viewing or culling never hits a 200-item grid page wall or a 10k hydration stall.
      let fastIds: string[] | undefined;
      try {
        const res = await execute<AssetIdsResult>('asset.ids', {
          ...queue.options,
          library_id: queue.library_id,
        });
        if (Array.isArray(res?.ids) && res.ids.length > 0) {
          fastIds = replaceRepresentativeId
            ? res.ids.map((each) => (each === replaceRepresentativeId ? startId : each))
            : res.ids;
        }
      } catch {
        fastIds = undefined;
      }

      if (fastIds) {
        const resolved = viewerIds(startId, fastIds);
        setIds(resolved);
        const startPos = resolved.indexOf(startId);
        hydrateAround(startPos >= 0 ? startPos : 0);
        if (mode() === 'cull' && !cullMetadataHydrated) {
          cullMetadataHydrated = true;
          void hydrateCullMetadata(queue, resolved.length);
        }
      } else {
        setIds(
          await snapshotQueue(
            (command, params) => execute<AssetListResult>(command, params),
            queue.library_id,
            queue.options,
            startId,
            remember,
            (partial) => {
              const mapped = replaceRepresentativeId
                ? partial.map((each) => (each === replaceRepresentativeId ? startId : each))
                : partial;
              setIds(viewerIds(startId, mapped));
            },
          ),
        );
      }
    } catch (e) {
      setError(`无法载入选图队列，仅显示已打开的照片：${errorMessage(e)}`);
    } finally {
      setQueueLoading(false);
    }
  }
  onMount(() => {
    const previousFocus = document.activeElement as HTMLElement | null;
    const previousTitle = document.title;
    // Single-letter shortcuts are active only while focus belongs to this viewer.
    container.focus({ preventScroll: true });
    if (props.initialAssetId) {
      void adoptQueue(
        props.initialAssetId,
        props.initialAssetIds || [],
        props.initialQueue,
        props.initialReplaceRepresentativeId,
      );
    } else if (desktop)
      void viewerContext()
        .then((context) => {
          setMode(context.mode === 'cull' ? 'cull' : 'view');
          setId(context.asset_id);
          void adoptQueue(context.asset_id, context.asset_ids, context.queue);
          if (context.from_file && context.asset_ids.length <= 1)
            void adoptFolder(context.asset_id);
        })
        .catch((e) => {
          setError(errorMessage(e));
          setLoading(false);
        });
    else {
      setLoading(false);
      setError('此查看窗口没有影像上下文，请从图片库打开照片。');
    }
    activity();
    if (toolbarAutoHide()) scheduleToolbarSleep();
    const syncStorage = () => {
      const nextAutoHide = readToolbarAutoHide(localStorage);
      setToolbarAutoHide(nextAutoHide);
      if (nextAutoHide) scheduleToolbarSleep();
      else setToolbarAwake(true);
      const nextAutoAdvance = readAutoAdvanceMode();
      setAutoAdvanceMode(nextAutoAdvance);
      if (nextAutoAdvance === 'off') cancelPulse();
      setPrefetchMode(readViewerPrefetchMode());
    };
    const syncFullscreen = () => {
      if (desktop) {
        void getCurrentWindow()
          .isFullscreen()
          .then((fs) => {
            setIsFullscreen(fs);
            if (!fs) viewerEnteredFullscreen = false;
          })
          .catch(() => undefined);
      } else {
        const fs = !!document.fullscreenElement;
        setIsFullscreen(fs);
        if (!fs) viewerEnteredFullscreen = false;
      }
    };
    const handleKeyUp = (event: KeyboardEvent) => {
      if (event.key === '\\' || event.code === 'Backslash') {
        setShowBefore(false);
      }
    };
    const handleBlur = () => setShowBefore(false);
    syncFullscreen();
    let unlistenCloseRequested: (() => void) | undefined;
    if (desktop && !props.onClose) {
      void getCurrentWindow()
        .onCloseRequested(async (event) => {
          const running = srJob();
          if (running) {
            event.preventDefault();
            srAbortController?.abort();
            await cancelSuperRes(running.jobId).catch(() => undefined);
            setSrJob(null);
            await getCurrentWindow().destroy().catch(() => undefined);
          }
        })
        .then((unlisten) => {
          if (viewerDisposed) {
            void Promise.resolve()
              .then(() => unlisten())
              .catch(() => undefined);
          } else {
            unlistenCloseRequested = unlisten;
          }
        })
        .catch(() => undefined);
    }
    window.addEventListener('storage', syncStorage);
    window.addEventListener(VIEWER_PREFETCH_CHANGED_EVENT, syncStorage);
    window.addEventListener('keydown', keyboard);
    window.addEventListener('keyup', handleKeyUp);
    window.addEventListener('blur', handleBlur);
    window.addEventListener('resize', syncFullscreen);
    document.addEventListener('fullscreenchange', syncFullscreen);
    onCleanup(() => {
      void Promise.resolve()
        .then(() => unlistenCloseRequested?.())
        .catch(() => undefined);
      queueDisposed = true;
      clearTimeout(timer);
      clearTimeout(toolbarTimer);
      clearTimeout(pulseTimer);
      clearTimeout(noticeTimer);
      window.removeEventListener('storage', syncStorage);
      window.removeEventListener(VIEWER_PREFETCH_CHANGED_EVENT, syncStorage);
      window.removeEventListener('keydown', keyboard);
      window.removeEventListener('keyup', handleKeyUp);
      window.removeEventListener('blur', handleBlur);
      window.removeEventListener('resize', syncFullscreen);
      document.removeEventListener('fullscreenchange', syncFullscreen);
      request++;
      focusRequest++;
      if (props.onClose) previousFocus?.focus();
      if (props.onClose) document.title = previousTitle;
    });
  });
  function move(direction: number) {
    if (cropMode() || busy() || srJob() || (mode() === 'view' && optimistic.size > 0)) return;
    if (!asset() && loading() && mode() !== 'cull') return;
    const next = ids()[index() + direction];
    if (!next) return;
    void flushEditAndProceed(() => {
      cancelPulse();
      explicitVariantChoice = null;
      setNavDir(direction < 0 ? -1 : 1);
      setId(next);
    });
  }
  // Culling: optimistic marks, idle-debounced dwell confirmation, then optional auto-advance.
  function cancelPulse() {
    clearTimeout(pulseTimer);
    pulseTimer = undefined;
    pendingAdvance = undefined;
    setPulse(undefined);
  }
  function finishPulse() {
    clearTimeout(pulseTimer);
    pulseTimer = undefined;
    setPulse(undefined);
    const advance = pendingAdvance;
    pendingAdvance = undefined;
    advance?.();
  }
  // Marks not yet confirmed by the catalog; a reload of that photo must not show stale values.
  const optimistic = new Map<string, Mark>();
  const markSeq = new Map<string, number>();
  let pulseSeq = 0;
  async function markTarget(targetId: string): Promise<Mark | undefined> {
    const pending = optimistic.get(targetId);
    if (pending) return pending;
    const current = asset();
    if (current?.id === targetId) return markOf(current);
    const compared = compareAssets()[targetId];
    if (compared) return markOf(compared);
    // Rapid keys can arrive before the next photo has loaded; read its marks directly.
    return markOf(await execute<Asset>('asset.get', { id: targetId }));
  }
  function applyLocal(updated: Mark) {
    const patch = (item: Asset): Asset => ({
      ...item,
      rating: updated.rating,
      flag: updated.flag,
      ...(updated.color_label !== undefined ? { color_label: updated.color_label } : {}),
    });
    const mirrorSlot = updated.id === id() && slotId() && slotId() !== updated.id ? slotId() : undefined;
    setItems((map) => {
      let nextMap = map;
      if (map[updated.id]) {
        nextMap = { ...nextMap, [updated.id]: patch(map[updated.id]) };
      }
      if (mirrorSlot && map[mirrorSlot]) {
        nextMap = { ...nextMap, [mirrorSlot]: patch(map[mirrorSlot]) };
      }
      return nextMap;
    });
    setAsset((previous) =>
      previous && previous.id === updated.id ? patch(previous) : previous,
    );
    setCompareAssets((map) =>
      map[updated.id] ? { ...map, [updated.id]: patch(map[updated.id]) } : map,
    );
  }
  async function persistMark(target: Mark, next: Mark, seq: number) {
    const colorChanged =
      next.color_label !== undefined && next.color_label !== (target.color_label ?? 'none');
    const flagChanged = next.flag !== target.flag;
    const ratingChanged = next.rating !== target.rating;
    const changedCount = Number(colorChanged) + Number(flagChanged) + Number(ratingChanged);
    const result =
      changedCount > 1
        ? await execute<Asset>('asset.mark_batch', {
            ids: [next.id],
            rating: next.rating,
            flag: next.flag,
            ...(next.color_label !== undefined ? { color_label: next.color_label } : {}),
          }).then(() => execute<Asset>('asset.get', { id: next.id }))
        : colorChanged
          ? await execute<Asset>('asset.label', { id: next.id, color_label: next.color_label })
          : flagChanged
            ? await execute<Asset>('asset.flag', { id: next.id, flag: next.flag })
            : await execute<Asset>('asset.rate', { id: next.id, rating: next.rating });
    if (markSeq.get(next.id) === seq) {
      await changed(
        result,
        colorChanged ? 'color_label' : flagChanged ? 'flag' : 'rating',
      );
    }
  }
  async function mark(
    kind: 'rate' | 'rate_step' | 'flag' | 'color_label',
    value: number | Flag | ColorLabel,
    fromKeyboard = false,
  ) {
    // Subsequent marks while the photo is still in its dwell window refine/combine on the
    // current photo and restart the idle countdown before advancing.
    cancelPulse();
    const targetId = id();
    if (!targetId) return;
    let before: Mark | undefined;
    try {
      before = await markTarget(targetId);
    } catch (e) {
      setError(`标记未保存：${errorMessage(e)}`);
      return;
    }
    if (!before || id() !== targetId) return;
    cancelPulse();
    const resolvedRating =
      kind === 'rate_step' ? stepRating(before.rating, value as 1 | -1) : (value as number);
    const nextColor =
      kind === 'color_label'
        ? ((before.color_label ?? 'none') === value ? 'none' : (value as ColorLabel))
        : before.color_label;
    const isRating = kind === 'rate' || kind === 'rate_step';
    const next: Mark = isRating
      ? { ...before, rating: resolvedRating }
      : kind === 'flag'
        ? { ...before, flag: value as Flag }
        : { ...before, color_label: nextColor };
    const unchanged =
      next.rating === before.rating &&
      next.flag === before.flag &&
      (next.color_label ?? 'none') === (before.color_label ?? 'none');
    applyLocal(next);
    const position = ids().indexOf(slotId());
    const modeNow = autoAdvanceMode();
    const shouldAdvance = cullView() !== 'compare' && modeNow !== 'off';
    const step = nextAfterMark(position, ids().length, shouldAdvance);
    const dwellMs = shouldAdvance
      ? AUTO_ADVANCE_MS[modeNow as AutoAdvanceSpeed]
      : CULL_MARK_ANIMATION_MS;
    setPulse({
      kind: isRating ? 'rate' : 'flag',
      value: String(isRating ? resolvedRating : kind === 'color_label' ? nextColor : value),
      key: ++pulseSeq,
    });
    const hudMark = isRating
      ? { rating: resolvedRating }
      : kind === 'flag'
        ? { flag: value as Flag }
        : { color_label: nextColor };
    if (fromKeyboard) hud.show(markHudText(hudMark), isRating ? 'star' : 'flag');
    let failed = false;
    if (!unchanged) {
      const previous = before;
      const seq = (markSeq.get(targetId) ?? 0) + 1;
      markSeq.set(targetId, seq);
      optimistic.set(targetId, next);
      history.push({
        label: markHudText(hudMark),
        ids: [targetId],
        revert: () => revertMark(previous),
      });
      void persistMark(previous, next, seq)
        .catch((e) => {
          failed = true;
          if (markSeq.get(targetId) === seq) applyLocal(previous);
          setError(`标记未保存：${errorMessage(e)}`);
          if (id() !== targetId && ids().includes(targetId)) setId(targetId);
        })
        .finally(() => {
          if (optimistic.get(targetId) === next) optimistic.delete(targetId);
        });
    }
    // Advance after the idle dwell expires, not on catalog I/O, so culling stays responsive.
    pendingAdvance = () => {
      if (failed || id() !== targetId) return;
      if (step.atEnd) setNotice('已到最后一张。');
      else if (step.index !== position) setId(ids()[step.index]);
    };
    pulseTimer = setTimeout(finishPulse, dwellMs);
  }
  async function revertMark(previous: Mark) {
    const seq = (markSeq.get(previous.id) ?? 0) + 1;
    markSeq.set(previous.id, seq);
    optimistic.delete(previous.id);
    const updated = await execute<Asset>('asset.mark_batch', {
      ids: [previous.id],
      rating: previous.rating,
      flag: previous.flag,
      color_label: previous.color_label ?? 'none',
    }).then(() => execute<Asset>('asset.get', { id: previous.id }));
    if (id() !== previous.id && ids().includes(previous.id)) setId(previous.id);
    applyLocal(previous);
    await changed(updated, 'flag');
  }
  /** Ctrl/⌘+Z in either mode, and the toast's undo button (`entry`). */
  async function undoLatest(entry?: UndoEntry) {
    cancelPulse();
    if (!entry && !history.size) {
      hud.show('没有可撤销的操作', 'history');
      return;
    }
    const run = async () => {
      const done = await history.undo(entry);
      if (done) hud.show(`已撤销：${done.label}`, 'history');
    };
    if (entry?.toast || (!entry && history.peek()?.toast)) await action('正在放回原处…', run);
    else
      await run().catch((e) => {
        setError(`撤销失败：${errorMessage(e)}`);
      });
  }
  function toggleMode() {
    if (srJob()) return;
    cancelPulse();
    if (editOpen()) {
      void flushEditAndProceed(() => {
        exitEditModeImmediate();
        setMode((value) => (value === 'cull' ? 'view' : 'cull'));
        activity();
      });
      return;
    }
    if (cropMode()) setCropMode(false);
    setMode((value) => (value === 'cull' ? 'view' : 'cull'));
    activity();
  }
  function toggleAutoAdvance() {
    const next = toggleAutoAdvanceMode(autoAdvanceMode());
    if (next === 'off') cancelPulse();
    setAutoAdvanceMode(next);
    writeAutoAdvanceMode(next);
  }
  createEffect(
    on(
      [mode, cullView, id, ids, compareCount],
      ([now, view, currentId, list, count]) => {
        if (now !== 'cull' || view !== 'compare' || !currentId) return;
        const currentWindow = compareWindow(list, compareAnchor(), count);
        if (!currentWindow.includes(currentId)) {
          setCompareAnchor(Math.max(0, list.indexOf(currentId)));
        }
      },
    ),
  );
  const compareIds = createMemo(() =>
    mode() === 'cull' && cullView() === 'compare'
      ? compareWindow(ids(), compareAnchor(), compareCount())
      : [],
  );
  createEffect(
    on(compareIds, (list) => {
      for (const compareId of list) {
        if (compareAssets()[compareId]) continue;
        void execute<Asset>('asset.get', { id: compareId })
          .then((loaded) => setCompareAssets((map) => ({ ...map, [compareId]: loaded })))
          .catch(() => undefined);
      }
    }),
  );
  function toggleClipping(fromKeyboard = false) {
    const next = !clippingEnabled();
    setClippingEnabled(next);
    if (fromKeyboard) hud.show(next ? '溢出警告：开启' : '溢出警告：关闭', 'info');
    activity();
  }
  function rawUnavailable(target: Asset | undefined) {
    return !!target?.metadata['Decode Status']?.includes('不可用');
  }
  function toggleRawMode(fromKeyboard = false) {
    const target = asset();
    if (!target || cropMode()) return;
    if (target.kind === 'video') {
      if (fromKeyboard) hud.show('当前为视频文件，已使用流式播放', 'player-play');
      return;
    }
    if (target.kind !== 'raw') {
      if (fromKeyboard) hud.show('当前为普通原图，无需切换 RAW 原片', 'photo');
      return;
    }
    if (target.source_key && !target.cache_pinned) {
      if (fromKeyboard) hud.show('远端原片未下载，当前使用机内快览', 'cloud');
      return;
    }
    if (rawUnavailable(target) || isRawFallback(target.id)) {
      if (fromKeyboard) hud.show('当前 RAW 暂不支持原始显影，已使用机内快览', 'alert-circle');
      return;
    }
    const next = !preferRaw();
    setPreferRaw(next);
    if (fromKeyboard) {
      hud.show(next ? '已切换至 RAW 原片' : '已切换至机内快览', next ? 'aperture' : 'camera');
    }
    activity();
  }
  function cullKeyboard(event: KeyboardEvent): boolean {
    if (
      event.key.toLowerCase() === 'm' &&
      !event.metaKey &&
      !event.ctrlKey &&
      !event.altKey &&
      !event.repeat &&
      asset()?.kind === 'video' &&
      !compareIds().length &&
      toggleVideoMute
    ) {
      event.preventDefault();
      toggleVideoMute();
      return true;
    }
    if (
      event.key === ' ' &&
      ((isControl(document.activeElement) &&
        !(asset()?.kind === 'video' && document.activeElement instanceof HTMLInputElement)) ||
        event.repeat)
    )
      return false;
    if (event.key === ' ' && asset()?.kind === 'video' && !compareIds().length && toggleVideoPlay) {
      event.preventDefault();
      toggleVideoPlay();
      return true;
    }
    const action = cullKeyAction(event);
    if (!action) return false;
    event.preventDefault();
    if (action.kind === 'rate' || action.kind === 'flag' || action.kind === 'color_label') {
      if (!event.repeat) void mark(action.kind, action.value, true);
    } else if (action.kind === 'rate_step') {
      if (!event.repeat) void mark('rate_step', action.delta, true);
    } else if (action.kind === 'move') move(action.delta);
    else if (action.kind === 'view') {
      if (action.value === 'compare') {
        cancelPulse();
        setCompareAnchor(Math.max(0, index()));
      }
      setCullView(action.value);
    } else if (action.kind === 'zoom') setZoomToggle((value) => value + 1);
    else if (action.kind === 'clipping') {
      if (!event.repeat) toggleClipping(true);
    } else if (action.kind === 'raw_mode') {
      if (!event.repeat) toggleRawMode(true);
    } else if (action.kind === 'undo') void undoLatest();
    else if (action.kind === 'overlay') setOverlayVisible((value) => !value);
    else if (action.kind === 'mode') toggleMode();
    else if (action.kind === 'focus') toggleFocus();
    else if (action.kind === 'fullscreen') void fullscreen();
    else if (action.kind === 'escape') void escape();
    return true;
  }
  async function closeImmediate() {
    try {
      if (props.onClose) {
        if (desktop && viewerEnteredFullscreen) {
          viewerEnteredFullscreen = false;
          setIsFullscreen(false);
          await getCurrentWindow().setFullscreen(false).catch(() => undefined);
        }
        props.onClose();
      } else if (desktop) await getCurrentWindow().close();
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function close() {
    const activeSr = srJob();
    if (activeSr) {
      await cancelActiveSuperRes();
      return;
    }
    if (editOpen()) {
      await flushEditSave();
      exitEditModeImmediate();
    }
    await closeImmediate();
  }
  function openAiSettingsSafely() {
    if (!props.onOpenAiSettings || srJob()) return;
    void flushEditAndProceed(() => {
      void (async () => {
        if (desktop && viewerEnteredFullscreen) {
          viewerEnteredFullscreen = false;
          setIsFullscreen(false);
          await getCurrentWindow().setFullscreen(false).catch(() => undefined);
        }
        props.onOpenAiSettings?.();
      })();
    });
  }
  async function manager() {
    if (props.onClose) await close();
    else
      try {
        await invoke('show_manager');
      } catch (e) {
        setError(errorMessage(e));
      }
  }
  async function fullscreen() {
    try {
      if (desktop) {
        const win = getCurrentWindow();
        const next = !(await win.isFullscreen());
        await win.setFullscreen(next);
        setIsFullscreen(next);
        viewerEnteredFullscreen = next;
      } else if (document.fullscreenElement) {
        await document.exitFullscreen();
        setIsFullscreen(false);
        viewerEnteredFullscreen = false;
      } else {
        await container.requestFullscreen();
        setIsFullscreen(true);
        viewerEnteredFullscreen = true;
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function escape() {
    cancelPulse();
    if (eyedropperActive()) {
      setEyedropperActive(false);
      return;
    }
    if (straightenActive()) {
      setStraightenActive(false);
      return;
    }
    if (cropMode()) {
      setCropMode(false);
      return;
    }
    if (editOpen()) {
      await finishEditPanel();
      return;
    }
    try {
      // Exit fullscreen first when the viewer itself entered fullscreen (or is a standalone window).
      if (desktop && (!props.onClose || viewerEnteredFullscreen) && (await getCurrentWindow().isFullscreen())) {
        await getCurrentWindow().setFullscreen(false);
        setIsFullscreen(false);
        viewerEnteredFullscreen = false;
        return;
      }
      if (!desktop && document.fullscreenElement) {
        await document.exitFullscreen();
        setIsFullscreen(false);
        viewerEnteredFullscreen = false;
        return;
      }
      await close();
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  function keyboard(event: KeyboardEvent) {
    const activeSr = srJob();
    if (activeSr) {
      event.preventDefault();
      event.stopPropagation();
      if (
        !event.repeat &&
        !activeSr.cancelling &&
        (event.key === 'Escape' ||
          ((event.key === 'Enter' || event.key === ' ') &&
            document.activeElement === srCancelBtnRef))
      ) {
        void cancelActiveSuperRes();
      } else if (event.key === 'Tab') {
        srCancelBtnRef?.focus({ preventScroll: true });
      }
      return;
    }
    if (exportTargets() || originalExportPlan()) return;
    recoverFocus();
    if (!container.contains(document.activeElement)) return;
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.key.toLowerCase() === 'e' &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      if (asset() && asset()!.kind !== 'video' && !cropMode() && !busy()) {
        void saveEditedWork();
      }
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.key.toLowerCase() === 'c' &&
      editOpen() &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      const cur = asset();
      if (cur && cur.kind !== 'video') {
        const active = activeRecipeSections(editRecipe()).filter((s) => s !== 'super_res');
        if (!active.length) {
          setNotice(
            editRecipe().super_res.scale > 1
              ? '当前仅启用了超分辨率放大，暂无其他可复制的调色参数'
              : '当前照片尚无已调整的调色参数',
          );
          return;
        }
        writeRecipeClipboard({ recipe: editRecipe(), sections: active, sourceFilename: cur.filename });
        setNotice(`已复制「${cur.filename}」的调色参数`);
      }
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.key.toLowerCase() === 'v' &&
      editOpen() &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      const clip = readRecipeClipboard();
      if (!clip) {
        setNotice('剪贴板中尚未复制调色参数');
      } else {
        const pasteSecs = clip.sections.filter((s) => s !== 'super_res');
        if (!pasteSecs.length) {
          setNotice('剪贴板中无其他可粘贴的调色参数');
          return;
        }
        const merged = applySections(editRecipe(), clip.recipe, pasteSecs);
        handleRecipeChange(merged, {
          commit: true,
          label: '粘贴调色参数',
          detail: clip.sourceFilename || `${pasteSecs.length} 项`,
          autoMeta: null,
        });
        setNotice('已粘贴调色参数');
      }
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 'u' &&
      editOpen() &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      setAutoTriggerSeq((v) => v + 1);
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 's' &&
      editOpen() &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      void flushEditSave(true).then((ok) => ok && setNotice('无损编辑配方已同步保存'));
      return;
    }
    if (editingOverlay()) {
      if (event.key === 'Escape' && !event.defaultPrevented) {
        event.preventDefault();
        setEditingOverlay(false);
        container.focus({ preventScroll: true });
      }
      // Tab and the overlay's own Enter/Space handling still work; nothing acts on the photo.
      return;
    }
    if (
      (event.metaKey || event.ctrlKey) &&
      (event.key === 'Backspace' || event.key === 'Delete') &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      if (asset() && !cropMode()) void trash([asset()!.id]);
      return;
    }
    if (review()) {
      if (event.key === 'Escape') {
        event.preventDefault();
        setReview(false);
      }
      return;
    }
    if (
      mode() === 'cull' &&
      !isTextEntry(event.target) &&
      !event.defaultPrevented &&
      !(event.key === 'Tab' && isControl(document.activeElement))
    ) {
      activity();
      if (cullKeyboard(event)) return;
    }
    if (props.onClose && event.key === 'Tab') {
      const nodes = [
        ...container.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), [tabindex="0"]',
        ),
      ].filter((node) => node.offsetParent !== null);
      const first = nodes[0],
        last = nodes.at(-1);
      if (
        event.shiftKey &&
        (document.activeElement === first || document.activeElement === container)
      ) {
        event.preventDefault();
        last?.focus();
      } else if (
        !event.shiftKey &&
        (document.activeElement === last || document.activeElement === container)
      ) {
        event.preventDefault();
        first?.focus();
      }
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      ((event.shiftKey && event.key.toLowerCase() === 'z') ||
        (!event.shiftKey && event.key.toLowerCase() === 'y')) &&
      editOpen() &&
      !isTextEntry(event.target)
    ) {
      event.preventDefault();
      redoEditStep();
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      event.key.toLowerCase() === 'z' &&
      !isTextEntry(event.target) &&
      !cropMode()
    ) {
      event.preventDefault();
      if (editOpen()) {
        undoEditStep();
      } else {
        void undoLatest();
      }
      return;
    }
    const isRangeInput =
      event.target instanceof HTMLInputElement && event.target.type === 'range';
    if (
      (isTextEntry(event.target) && !isRangeInput) ||
      event.ctrlKey ||
      event.metaKey ||
      event.altKey ||
      event.defaultPrevented
    )
      return;
    activity();
    const key = event.key.toLowerCase();
    if (
      isRangeInput &&
      ['arrowleft', 'arrowright', 'arrowup', 'arrowdown', 'home', 'end', 'pageup', 'pagedown'].includes(
        key,
      )
    )
      return;
    if ((event.key === '\\' || event.code === 'Backslash') && editOpen()) {
      event.preventDefault();
      setShowBefore(true);
      return;
    }
    if (key === 'enter' && cropMode()) {
      event.preventDefault();
      setCropMode(false);
      setStraightenActive(false);
      return;
    }
    if (key === 'o' && !event.shiftKey && cropMode()) {
      event.preventDefault();
      setCropOverlay((prev) => nextCropOverlay(prev));
      return;
    }
    if (key === 'o' && !event.shiftKey && editOpen() && !cropMode() && activeSelectedMask() && !event.repeat) {
      event.preventDefault();
      setMaskOverlayVisible((prev) => !prev);
      return;
    }
    if (
      key === 'm' &&
      !event.shiftKey &&
      editOpen() &&
      !cropMode() &&
      asset()?.kind !== 'video' &&
      !event.repeat
    ) {
      event.preventDefault();
      setMaskPanelTriggerSeq((n) => n + 1);
      return;
    }
    if (key === 'x' && !event.shiftKey && cropMode()) {
      event.preventDefault();
      swapCropAspectOrientation();
      return;
    }
    if (key === 'w' && !event.shiftKey && editOpen() && !event.repeat) {
      event.preventDefault();
      setEyedropperActive((prev) => !prev);
      return;
    }
    if (key === 'y' && !event.shiftKey && editOpen() && !cropMode() && !event.repeat) {
      event.preventDefault();
      setSplitBeforeAfter((prev) => !prev);
      return;
    }
    if (key === 't' && !event.shiftKey && !cropMode() && ids().length > 1 && !compareIds().length) {
      event.preventDefault();
      toggleStripVisible();
      return;
    }
    if (key === 'arrowright') {
      event.preventDefault();
      move(1);
    } else if (key === 'arrowleft') {
      event.preventDefault();
      move(-1);
    } else if (key === 'i' && !event.shiftKey) {
      if (!info() && editOpen()) {
        void flushEditAndProceed(() => {
          exitEditModeImmediate();
          setInfo(true);
        });
      } else {
        setInfo((value) => !value);
      }
    } else if (key === 'e' && !event.shiftKey && !event.repeat) {
      event.preventDefault();
      toggleEditPanel();
    } else if (key === 'r' && event.shiftKey && !cropMode() && !editOpen() && !event.repeat) {
      event.preventDefault();
      toggleRawMode(true);
    } else if (key === 'r' && !event.shiftKey && !event.repeat) {
      event.preventDefault();
      if (cropMode()) {
        setCropMode(false);
        setStraightenActive(false);
      } else {
        beginCrop();
      }
    } else if (key === 'f' && event.shiftKey && !event.repeat) {
      event.preventDefault();
      toggleFocus();
    } else if (key === 'f' && !event.shiftKey) void fullscreen();
    else if (
      (key === 'p' || key === 'x' || key === 'u') &&
      !event.shiftKey &&
      !event.repeat &&
      !cropMode()
    ) {
      event.preventDefault();
      void flagPhoto(key === 'p' ? 'pick' : key === 'x' ? 'reject' : 'none', true);
    } else if (key === 'd') setOverlayVisible((value) => !value);
    else if (key === 'z' && !event.shiftKey && !cropMode()) {
      event.preventDefault();
      setZoomToggle((value) => value + 1);
    } else if (key === 'j' && !event.shiftKey && !cropMode() && !event.repeat) {
      event.preventDefault();
      toggleClipping(true);
    } else if (
      key === 'm' &&
      !event.shiftKey &&
      !event.repeat &&
      !cropMode() &&
      asset()?.kind === 'video' &&
      toggleVideoMute
    ) {
      event.preventDefault();
      toggleVideoMute();
    } else if (
      event.key === ' ' &&
      !event.shiftKey &&
      !event.repeat &&
      !cropMode() &&
      (!isControl(document.activeElement) ||
        (asset()?.kind === 'video' && document.activeElement instanceof HTMLInputElement))
    ) {
      event.preventDefault();
      if (asset()?.kind === 'video' && toggleVideoPlay) toggleVideoPlay();
      else if (editOpen()) setZoomToggle((value) => value + 1);
      else void escape();
    } else if (key === 'escape') {
      event.preventDefault();
      void escape();
    } else if (/^[0-5]$/.test(key) && !cropMode() && !event.repeat) {
      event.preventDefault();
      void rate(Number(key), true);
    } else if (ratingStepDelta(event) !== null && !cropMode() && !event.repeat) {
      event.preventDefault();
      const current = asset();
      if (current) {
        const base = optimistic.get(current.id)?.rating ?? current.rating;
        void rate(stepRating(base, ratingStepDelta(event)!), true);
      }
    } else if (/^[6-9]$/.test(key) && !cropMode() && !event.repeat) {
      event.preventDefault();
      const color = keyToColorLabel(key);
      if (color) void colorLabelPhoto(color, true);
    } else if (key === 'c' && event.shiftKey) toggleMode();
  }
  function toggleFocus() {
    if (focusUnavailableReason()) return;
    setFocusEnabled((enabled) => !enabled);
    activity();
  }
  async function action(label: string, run: () => Promise<void>) {
    if (busy()) return;
    const trigger = container.contains(document.activeElement)
      ? (document.activeElement as HTMLElement)
      : null;
    setBusy(label);
    setError('');
    setNotice('');
    try {
      await run();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy('');
      activity();
      queueMicrotask(() => recoverFocus(trigger));
    }
  }
  async function changed(
    updated: Asset,
    change: 'rating' | 'flag' | 'color_label' | 'keywords' | 'crop' | 'edit' | 'refresh',
  ) {
    const revision =
      change === 'crop' || change === 'edit' || change === 'refresh'
        ? Date.now()
        : updated.preview_revision || revisions.get(updated.id);
    const sourceRevision =
      change === 'refresh'
        ? Date.now()
        : updated.source_revision || sourceRevisions.get(updated.id);
    const prevKnown = items()[updated.id] ?? (asset()?.id === updated.id ? asset() : undefined);
    const mergedVariants = (updated.variants ?? prevKnown?.variants)?.map((v) =>
      v.id === updated.id
        ? { ...v, has_edits: Boolean(updated.has_edits || updated.edit || updated.crop) }
        : v,
    );
    updated = {
      ...updated,
      preview_revision: revision,
      ...(sourceRevision !== undefined ? { source_revision: sourceRevision } : {}),
      ...(mergedVariants ? { variants: mergedVariants } : {}),
    };
    if (revision) revisions.set(updated.id, revision);
    if (sourceRevision !== undefined) sourceRevisions.set(updated.id, sourceRevision);
    if (updated.id === id()) setAsset(updated);
    if (items()[updated.id]) remember([updated]);
    // Keep the queue slot's cached `variants` in sync when editing a companion half (e.g. JPG while RAW is slot)
    const mappedSlot = variantToSlot()[updated.id];
    if (mappedSlot && mappedSlot !== updated.id && items()[mappedSlot] && mergedVariants) {
      remember([{ ...items()[mappedSlot]!, variants: mergedVariants }]);
    }
    // Effective Pair Representative promotion: ONLY promote a paired RAW over an unedited companion JPEG
    // (matching backend RAW-first priority in catalog/query.rs; never demote an edited RAW slot to JPG).
    if ((change === 'edit' || change === 'crop') && updated.has_edits && updated.kind === 'raw') {
      if (mappedSlot && mappedSlot !== updated.id && ids().includes(mappedSlot)) {
        remember([updated]);
        setIds((list) => list.map((each) => (each === mappedSlot ? updated.id : each)));
        setVariantToSlot((prev) => {
          const next = { ...prev };
          delete next[updated.id];
          return next;
        });
      }
    }
    props.onAssetChanged?.(updated);
    // Inside the library window the owner already received the change directly.
    if (desktop && !props.onClose)
      try {
        await emit('asset-updated', {
          id: updated.id,
          change,
          asset: updated,
          ...(change === 'rating' ||
          change === 'flag' ||
          change === 'color_label' ||
          change === 'keywords'
            ? {}
            : { revision }),
        });
      } catch {
        setError('编辑已保存，但未能通知图库更新。请在图库使用“扫描更新”。');
      }
  }
  async function librarySynced() {
    if (props.onTrashed) props.onTrashed();
    else if (desktop && asset())
      await emit('library-changed', { library_id: asset()!.library_id }).catch(() => undefined);
  }
  /** Moves photos to the system Trash and out of this viewer; the notice can put them back. */
  async function trash(targets: string[]) {
    if (!targets.length || busy()) return;
    const before = ids();
    const position = Math.max(0, before.indexOf(slotId() || ''));
    let result: Awaited<ReturnType<typeof trashPhotos>> | undefined;
    await action(`正在移到废纸篓：${targets.length} 张…`, async () => {
      result = await trashPhotos(targets);
    });
    if (!result) return;
    const summary = trashSummary(result);
    if (summary.error) setError(summary.error);
    if (!result.trashed.length) return;
    const gone = new Set(result.trashed);
    const remaining = before.filter((each) => !gone.has(each));
    const browser = folder();
    if (browser)
      for (const each of gone) {
        const at = browser.ids.indexOf(each);
        if (at >= 0) browser.ids.splice(at, 1);
      }
    setIds(remaining);
    history.forget(gone);
    if (gone.has(id() || '')) {
      const next = remaining[Math.min(position, remaining.length - 1)];
      if (next) setId(next);
      else {
        setAsset(undefined);
        setId(undefined);
      }
    }
    const moved = result.trashed;
    history.push({
      label: `已把 ${targets.length} 张照片移到废纸篓。`,
      toast: true,
      ids: moved,
      revert: async () => {
        const restored = await restorePhotos(moved);
        const back = new Set(restored.restored);
        setIds((list) => before.filter((each) => back.has(each) || list.includes(each)));
        const browser = folder();
        if (browser) browser.ids.splice(0, browser.ids.length, ...ids());
        if (!id() && restored.restored[0]) setId(before.find((each) => back.has(each)));
        if (restored.failed.length)
          setError(`${restored.failed.length} 张未能放回：${restored.failed[0].message}`);
        else setNotice(`已放回 ${restored.restored.length} 个文件。`);
        await librarySynced();
      },
    });
    await librarySynced();
  }
  async function exportPicks(targets: string[]) {
    const directory = desktop ? await chooseDirectory('选择导出文件夹') : '';
    if (desktop && !directory) return;
    await action(`正在导出 ${targets.length} 张…`, async () => {
      const result = await exportPhotos(
        targets,
        directory ?? '',
        new Map(Object.entries(items())),
        (done, total) => setBusy(`正在导出 ${done} / ${total}…`),
      );
      const summary = exportSummary(result, directory ?? '', desktop);
      if (summary.error) setError(summary.error);
      else setNotice(summary.notice!);
    });
  }
  async function rate(rating: number, fromKeyboard = false) {
    const target = asset();
    if (!target || cropMode()) return;
    const before = optimistic.get(target.id)?.rating ?? target.rating;
    if (fromKeyboard) hud.show(markHudText({ rating }), 'star');
    if (before === rating) return;
    const currentFlag: Flag = (optimistic.get(target.id)?.flag ?? target.flag ?? 'none') as Flag;
    const currentColor: ColorLabel =
      (optimistic.get(target.id)?.color_label ?? target.color_label ?? 'none') as ColorLabel;
    const next: Mark = {
      id: target.id,
      rating,
      flag: currentFlag,
      color_label: currentColor,
    };
    const seq = (markSeq.get(target.id) ?? 0) + 1;
    markSeq.set(target.id, seq);
    optimistic.set(target.id, next);
    applyLocal(next);
    history.push({
      label: markHudText({ rating }),
      ids: [target.id],
      revert: async () => {
        const revSeq = (markSeq.get(target.id) ?? 0) + 1;
        markSeq.set(target.id, revSeq);
        optimistic.delete(target.id);
        const updated = await execute<Asset>('asset.rate', { id: target.id, rating: before });
        applyLocal({
          id: target.id,
          rating: before,
          flag: (updated.flag ?? currentFlag) as Flag,
          color_label: (updated.color_label ?? currentColor) as ColorLabel,
        });
        await changed(updated, 'rating');
      },
    });
    try {
      const updated = await execute<Asset>('asset.rate', { id: target.id, rating });
      if (markSeq.get(target.id) === seq) await changed(updated, 'rating');
    } catch (e) {
      if (markSeq.get(target.id) === seq) {
        applyLocal({
          id: target.id,
          rating: before,
          flag: currentFlag,
          color_label: currentColor,
        });
      }
      setError(`评级未保存：${errorMessage(e)}`);
    } finally {
      if (optimistic.get(target.id) === next) optimistic.delete(target.id);
    }
  }
  async function flagPhoto(flag: Flag, fromKeyboard = false) {
    const target = asset();
    if (!target || cropMode()) return;
    const before: Flag = (optimistic.get(target.id)?.flag ?? target.flag ?? 'none') as Flag;
    if (fromKeyboard) hud.show(markHudText({ flag }), 'flag');
    if (before === flag) return;
    const currentRating = optimistic.get(target.id)?.rating ?? target.rating;
    const currentColor: ColorLabel =
      (optimistic.get(target.id)?.color_label ?? target.color_label ?? 'none') as ColorLabel;
    const next: Mark = { id: target.id, rating: currentRating, flag, color_label: currentColor };
    const seq = (markSeq.get(target.id) ?? 0) + 1;
    markSeq.set(target.id, seq);
    optimistic.set(target.id, next);
    applyLocal(next);
    history.push({
      label: markHudText({ flag }),
      ids: [target.id],
      revert: async () => {
        const revSeq = (markSeq.get(target.id) ?? 0) + 1;
        markSeq.set(target.id, revSeq);
        optimistic.delete(target.id);
        const updated = await execute<Asset>('asset.flag', { id: target.id, flag: before });
        applyLocal({
          id: target.id,
          rating: updated.rating,
          flag: before,
          color_label: (updated.color_label ?? currentColor) as ColorLabel,
        });
        await changed(updated, 'flag');
      },
    });
    try {
      const updated = await execute<Asset>('asset.flag', { id: target.id, flag });
      if (markSeq.get(target.id) === seq) await changed(updated, 'flag');
    } catch (e) {
      if (markSeq.get(target.id) === seq) {
        applyLocal({ id: target.id, rating: currentRating, flag: before, color_label: currentColor });
      }
      setError(`标记未保存：${errorMessage(e)}`);
    } finally {
      if (optimistic.get(target.id) === next) optimistic.delete(target.id);
    }
  }
  async function colorLabelPhoto(color: ColorLabel, fromKeyboard = false) {
    const target = asset();
    if (!target || cropMode()) return;
    const before: ColorLabel =
      (optimistic.get(target.id)?.color_label ?? target.color_label ?? 'none') as ColorLabel;
    const desired: ColorLabel = fromKeyboard && before === color ? 'none' : color;
    if (fromKeyboard) hud.show(markHudText({ color_label: desired }), 'flag');
    if (before === desired) return;
    const currentRating = optimistic.get(target.id)?.rating ?? target.rating;
    const currentFlag: Flag = (optimistic.get(target.id)?.flag ?? target.flag ?? 'none') as Flag;
    const next: Mark = {
      id: target.id,
      rating: currentRating,
      flag: currentFlag,
      color_label: desired,
    };
    const seq = (markSeq.get(target.id) ?? 0) + 1;
    markSeq.set(target.id, seq);
    optimistic.set(target.id, next);
    applyLocal(next);
    history.push({
      label: markHudText({ color_label: desired }),
      ids: [target.id],
      revert: async () => {
        const revSeq = (markSeq.get(target.id) ?? 0) + 1;
        markSeq.set(target.id, revSeq);
        optimistic.delete(target.id);
        const updated = await execute<Asset>('asset.label', {
          id: target.id,
          color_label: before,
        });
        applyLocal({
          id: target.id,
          rating: updated.rating,
          flag: (updated.flag ?? 'none') as Flag,
          color_label: before,
        });
        await changed(updated, 'color_label');
      },
    });
    try {
      const updated = await execute<Asset>('asset.label', {
        id: target.id,
        color_label: desired,
      });
      if (markSeq.get(target.id) === seq) await changed(updated, 'color_label');
    } catch (e) {
      if (markSeq.get(target.id) === seq) {
        applyLocal({
          id: target.id,
          rating: currentRating,
          flag: currentFlag,
          color_label: before,
        });
      }
      setError(`色标未保存：${errorMessage(e)}`);
    } finally {
      if (optimistic.get(target.id) === next) optimistic.delete(target.id);
    }
  }
  const cropFrameDims = () => {
    const current = asset();
    const m = previewMapping();
    return {
      width: m?.full_width || current?.width || 1,
      height: m?.full_height || current?.height || 1,
    };
  };
  const cropAspect = createMemo(() => {
    const dims = cropFrameDims();
    return resolveAspectRatio(cropPreset(), cropSwapped(), dims.width, dims.height);
  });
  function selectCropAspect(preset: AspectPreset, swapped: boolean) {
    setCropPreset(preset);
    setCropSwapped(swapped);
    if (preset === 'free') return;
    const dims = cropFrameDims();
    const ratio = resolveAspectRatio(preset, swapped, dims.width, dims.height);
    if (ratio) setCrop((prev) => fitCropToAspect(prev, ratio, dims.width, dims.height));
  }
  function exitEditModeImmediate() {
    setEditOpen(false);
    setCropMode(false);
    setStraightenActive(false);
    setEyedropperActive(false);
    setShowBefore(false);
    setThresholdMode('none');
    setSelectedMaskId(null);
    setMaskOverlayVisible(false);
  }

  function scheduleEditAutoSave(assetId: string, recipe: EditRecipe, immediate = false) {
    pendingSaveSnapshot = { assetId, recipe };
    clearTimeout(autoSaveTimer);
    if (immediate) {
      autoSaveTimer = undefined;
      void flushEditSave();
      return;
    }
    autoSaveTimer = setTimeout(() => {
      autoSaveTimer = undefined;
      void flushEditSave();
    }, 450);
  }

  async function flushEditSave(forceCurrent = false): Promise<boolean> {
    clearTimeout(autoSaveTimer);
    autoSaveTimer = undefined;
    // Strictly serialize in-flight saves so concurrent flush calls (e.g. debounce + photo switch)
    // can never overlap out of order.
    while (activeSavePromise) {
      await activeSavePromise;
    }
    const current = asset();
    const target =
      pendingSaveSnapshot ??
      (forceCurrent && current && current.kind !== 'video'
        ? { assetId: current.id, recipe: editRecipe() }
        : null);
    if (!target) {
      setEditSaveError('');
      return true;
    }
    pendingSaveSnapshot = null;

    const loadedAsset = items()[target.assetId] ?? (current?.id === target.assetId ? current : undefined);
    if (loadedAsset && recipesEqual(normalizeRecipe(loadedAsset.edit, loadedAsset.crop), target.recipe)) {
      setEditSaveError('');
      return true;
    }

    const run = (async (): Promise<boolean> => {
      setEditSaving(true);
      try {
        const payload = serializeRecipeForApi(target.recipe);
        const updated = await execute<Asset>('edit.set', {
          id: target.assetId,
          recipe: payload,
        });
        setEditSaveError('');
        await changed(updated, 'edit');
        return true;
      } catch (e) {
        if (!pendingSaveSnapshot) {
          pendingSaveSnapshot = target;
        }
        const msg = errorMessage(e) || '保存编辑失败';
        setEditSaveError(msg);
        setError(msg);
        return false;
      } finally {
        setEditSaving(false);
        activeSavePromise = null;
      }
    })();
    activeSavePromise = run;
    const ok = await run;
    if (ok && pendingSaveSnapshot) {
      return flushEditSave();
    }
    return ok;
  }

  async function flushEditAndProceed(proceed: () => void | Promise<void>) {
    if (editOpen()) {
      const ok = await flushEditSave();
      if (!ok) return;
    }
    await proceed();
  }

  async function finishEditPanel() {
    if (srJob()) return;
    const ok = await flushEditSave();
    if (!ok) return;
    exitEditModeImmediate();
  }

  function enterEditMode(opts?: { startCrop?: boolean }) {
    const current = asset();
    if (!current || current.kind === 'video' || busy()) return;
    if (mode() === 'cull') setMode('view');
    setInfo(false);
    // Respect user's paired RAW + JPG edit target preference while preserving queue slot position
    const prefs = readEditSavePreferences();
    if (
      prefs.pairTarget === 'prefer_raw' &&
      current.kind !== 'raw' &&
      Array.isArray(current.variants) &&
      current.variants.length === 2
    ) {
      const rawVariant = current.variants.find((v) => v.kind === 'raw' && v.id !== current.id);
      if (rawVariant) {
        const currentSlot = ids().includes(current.id)
          ? current.id
          : variantToSlot()[current.id] || current.id;
        setVariantToSlot((prev) => ({ ...prev, [rawVariant.id]: currentSlot }));
        explicitVariantChoice = null;
        pendingStartCropForId = opts?.startCrop ? rawVariant.id : null;
        setEditOpen(true);
        if (opts?.startCrop) setCropMode(true);
        setId(rawVariant.id);
        setNotice(`已切换至 ${rawVariant.extension.toUpperCase()} 原片进行无损编辑`);
        activity();
        return;
      }
    }
    const base = normalizeRecipe(current.edit, current.crop);
    setEditRecipe(base);
    setEditSessionBaseline(base);
    setEditHistory(makeInitialHistory(base));
    setEditHistoryIndex(0);
    lastEditBurstAt = 0;
    lastEditBurstKey = '';
    setCrop({ ...(base.geometry.crop || fullCrop) });
    setCropPreset((base.geometry.aspect_preset as AspectPreset) || 'free');
    setCropSwapped(false);
    setEditOpen(true);
    if (opts?.startCrop) setCropMode(true);
    activity();
  }

  function toggleEditPanel() {
    const current = asset();
    if (!current || current.kind === 'video' || busy() || srJob()) return;
    if (editOpen()) {
      void finishEditPanel();
      return;
    }
    enterEditMode();
  }

  function handleRecipeChange(
    next: EditRecipe,
    opts?: {
      commit?: boolean;
      label?: string;
      detail?: string;
      autoMeta?: AutoHistoryMeta | null;
    },
  ) {
    const current = asset();
    if (!current || current.kind === 'video') return;
    const prev = editRecipe();
    const normalized = normalizeRecipe(next);
    const hist = editHistory();
    const idx = editHistoryIndex();
    const prevEntry = hist[idx];
    const resolvedAutoMeta: AutoHistoryMeta | undefined =
      opts?.autoMeta === null
        ? undefined
        : opts?.autoMeta !== undefined
          ? opts.autoMeta
          : pruneAutoMetaForDiff(prevEntry?.autoMeta, prev, normalized);

    if (!recipesEqual(prev, normalized) || opts?.autoMeta !== undefined) {
      const diff = describeRecipeDiff(prev, normalized);
      const key = opts?.label ? `custom:${opts.label}` : diff.key;
      const label = opts?.label ?? diff.label;
      const detail = opts?.detail ?? diff.detail;
      const now = Date.now();
      const canCoalesce =
        !opts?.commit &&
        idx > 0 &&
        idx === hist.length - 1 &&
        lastEditBurstKey === key &&
        now - lastEditBurstAt <= 550;

      if (canCoalesce) {
        const updated = [...hist];
        updated[idx] = {
          ...updated[idx]!,
          label,
          detail,
          timestamp: now,
          recipe: normalized,
          autoMeta: resolvedAutoMeta,
        };
        setEditHistory(updated);
      } else {
        const truncated = hist.slice(0, idx + 1);
        const entry: EditHistoryEntry = {
          id: ++editHistorySeq,
          key,
          label,
          detail,
          timestamp: now,
          recipe: normalized,
          autoMeta: resolvedAutoMeta,
        };
        const nextHist = [...truncated, entry].slice(-80);
        setEditHistory(nextHist);
        setEditHistoryIndex(nextHist.length - 1);
      }
      lastEditBurstAt = opts?.commit ? 0 : now;
      lastEditBurstKey = opts?.commit ? '' : key;
    }
    setEditRecipe(normalized);
    setCrop({ ...(normalized.geometry.crop || fullCrop) });
    if (normalized.geometry.aspect_preset) {
      setCropPreset(normalized.geometry.aspect_preset as AspectPreset);
    }
    scheduleEditAutoSave(current.id, normalized, Boolean(opts?.commit));
  }

  function handleSnapshotRestored(updated: Asset, snapName: string) {
    clearTimeout(autoSaveTimer);
    autoSaveTimer = undefined;
    pendingSaveSnapshot = null;
    setEditSaveError('');
    const normalized = normalizeRecipe(updated.edit, updated.crop);
    const hist = editHistory();
    const idx = editHistoryIndex();
    const truncated = hist.slice(0, idx + 1);
    const entry: EditHistoryEntry = {
      id: ++editHistorySeq,
      key: `custom:恢复快照`,
      label: '恢复快照',
      detail: snapName,
      timestamp: Date.now(),
      recipe: normalized,
    };
    const nextHist = [...truncated, entry].slice(-80);
    setEditHistory(nextHist);
    setEditHistoryIndex(nextHist.length - 1);
    lastEditBurstAt = 0;
    lastEditBurstKey = '';
    setEditRecipe(normalized);
    setCrop({ ...(normalized.geometry.crop || fullCrop) });
    if (normalized.geometry.aspect_preset) {
      setCropPreset(normalized.geometry.aspect_preset as AspectPreset);
    }
    void changed(updated, 'edit');
  }

  function jumpToEditHistory(targetIdx: number) {
    const current = asset();
    if (!current || current.kind === 'video' || srJob()) return;
    const hist = editHistory();
    if (targetIdx < 0 || targetIdx >= hist.length) return;
    const target = hist[targetIdx]!;
    const applyJump = () => {
      clearSrPreviewBypass(current.id);
      setEditHistoryIndex(targetIdx);
      lastEditBurstAt = 0;
      lastEditBurstKey = '';
      setEditRecipe(target.recipe);
      setCrop({ ...(target.recipe.geometry.crop || fullCrop) });
      scheduleEditAutoSave(current.id, target.recipe, true);
    };
    const nextScale = target.recipe.super_res.scale;
    if ((nextScale === 2 || nextScale === 4) && !current.source_key) {
      void runSuperResPrepare(current, nextScale, 'transition', applyJump);
      return;
    }
    applyJump();
  }

  function undoEditStep() {
    if (srJob()) return;
    if (!canEditUndo()) {
      setNotice('已回到最早的编辑步骤');
      return;
    }
    jumpToEditHistory(editHistoryIndex() - 1);
  }

  function redoEditStep() {
    if (srJob() || !canEditRedo()) return;
    jumpToEditHistory(editHistoryIndex() + 1);
  }

  async function discardEditSession() {
    const current = asset();
    if (!current || current.kind === 'video' || srJob()) return;
    const baseline = editSessionBaseline();
    if (recipesEqual(editRecipe(), baseline)) return;
    const applyDiscard = () => {
      clearSrPreviewBypass(current.id);
      handleRecipeChange(baseline, { commit: true, label: '还原本次修改', autoMeta: null });
      setNotice('已还原至进入本次编辑前的状态');
    };
    const baseScale = baseline.super_res.scale;
    if ((baseScale === 2 || baseScale === 4) && !current.source_key) {
      await runSuperResPrepare(current, baseScale, 'transition', applyDiscard);
      return;
    }
    applyDiscard();
  }

  function clearSrPreviewBypass(assetId: string) {
    setSrPreviewBypassedIds((prev) => {
      if (!prev.has(assetId)) return prev;
      const next = new Set(prev);
      next.delete(assetId);
      return next;
    });
  }

  function markSrPreviewBypass(assetId: string) {
    setSrPreviewBypassedIds((prev) => {
      if (prev.has(assetId)) return prev;
      const next = new Set(prev);
      next.add(assetId);
      return next;
    });
  }

  async function cancelActiveSuperRes() {
    const active = srJob();
    if (!active || active.cancelling) return;
    setSrJob((prev) => (prev && prev.jobId === active.jobId ? { ...prev, cancelling: true } : prev));
    srAbortController?.abort();
    try {
      await cancelSuperRes(active.jobId);
    } catch {
      /* Cancellation best-effort; promise rejection clears overlay. */
    }
  }

  async function runSuperResPrepare(
    target: Asset,
    targetScale: 2 | 4,
    mode: 'commit' | 'cache_miss' | 'transition',
    onTransitionReady?: () => void,
  ) {
    if (srJob() || viewerDisposed) return;
    setError('');
    setShowBefore(false);
    setEyedropperActive(false);
    setStraightenActive(false);

    const jobId = `sr-${Date.now()}-${++srJobSeq}`;
    const controller = new AbortController();
    srAbortController = controller;
    const dims = cropFrameDims();
    const srcW = target.width || (dims.width > 1 ? dims.width : 0);
    const srcH = target.height || (dims.height > 1 ? dims.height : 0);

    setSrJob({
      jobId,
      assetId: target.id,
      filename: target.filename,
      scale: targetScale,
      srcW,
      srcH,
      visible: false,
      cancelling: false,
      phase: 'decode',
      completedTiles: 0,
      totalTiles: 0,
      percent: 0,
      engine: '',
      executionProvider: '',
    });

    clearTimeout(srMaskDelayTimer);
    srMaskDelayTimer = setTimeout(() => {
      srMaskDelayTimer = undefined;
      setSrJob((prev) => (prev && prev.jobId === jobId ? { ...prev, visible: true } : prev));
    }, 120);

    try {
      const res = await prepareSuperResBase(
        { job_id: jobId, id: target.id, scale: targetScale },
        (ev) => {
          if (viewerDisposed) return;
          setSrJob((prev) => {
            if (!prev || prev.jobId !== jobId) return prev;
            return {
              ...prev,
              visible: prev.visible || ev.phase !== 'done',
              phase: ev.phase,
              completedTiles: ev.completed_tiles,
              totalTiles: ev.total_tiles,
              percent: ev.percent,
              engine: ev.engine || prev.engine,
              executionProvider: ev.execution_provider || prev.executionProvider,
            };
          });
        },
        controller.signal,
      );
      clearTimeout(srMaskDelayTimer);
      srMaskDelayTimer = undefined;
      if (srAbortController === controller) srAbortController = undefined;
      if (viewerDisposed || srJob()?.jobId !== jobId) return;
      setSrJob(null);
      if (asset()?.id !== target.id) return;

      clearSrPreviewBypass(target.id);
      if (mode === 'commit') {
        handleRecipeChange(
          {
            ...editRecipe(),
            super_res: { scale: targetScale },
          },
          {
            commit: true,
            label: `超分辨率 ${targetScale}×`,
            detail: `${res.width}×${res.height}`,
          },
        );
      } else if (mode === 'transition') {
        onTransitionReady?.();
        setSrReadyTick((n) => n + 1);
      } else {
        setSrReadyTick((n) => n + 1);
      }

      if (res.fallback_reason?.includes('ONNX 初始化失败')) {
        setNotice(
          `ONNX 初始化失败，已使用内置高清放大完成 ${targetScale}× 超分辨率（${res.width}×${res.height}）`,
        );
      } else if (!res.cached) {
        setNotice(
          `已完成 ${targetScale}× 超分辨率（${res.width}×${res.height}），调色与导出将直接复用缓存`,
        );
      }
    } catch (e) {
      clearTimeout(srMaskDelayTimer);
      srMaskDelayTimer = undefined;
      if (srAbortController === controller) srAbortController = undefined;
      if (viewerDisposed) return;
      if (srJob()?.jobId === jobId) setSrJob(null);
      const msg = errorMessage(e);
      const isCancelled = msg.includes('E_CANCELLED') || msg.includes('已取消');
      if (mode === 'cache_miss' && asset()?.id === target.id) {
        // Keep the user's saved editRecipe.super_res intact; only fall back preview rendering to 1×.
        markSrPreviewBypass(target.id);
        if (isCancelled) {
          setNotice('缓存已清理，已取消重建并暂按原尺寸预览（已保留超分配方）');
        } else {
          setError(`超分辨率底图重建失败，已暂按原尺寸预览：${msg}`);
        }
        return;
      }
      if (isCancelled) {
        setNotice(`已取消 ${targetScale}× 超分辨率处理`);
      } else {
        setError(msg);
      }
    }
  }

  async function requestSuperResScale(targetScale: SuperResScale) {
    const current = asset();
    if (!current || current.kind === 'video' || busy() || srJob()) return;
    if (editRecipe().super_res.scale === targetScale && !srPreviewBypassedIds().has(current.id))
      return;
    if (targetScale === 1) {
      clearSrPreviewBypass(current.id);
      handleRecipeChange(
        {
          ...editRecipe(),
          super_res: { scale: 1 },
        },
        { commit: true, label: '关闭超分辨率', detail: '原尺寸' },
      );
      return;
    }
    await runSuperResPrepare(current, targetScale, 'commit');
  }

  async function handleSuperResCacheMiss(scale: 2 | 4) {
    const current = asset();
    if (!current || current.kind === 'video' || current.source_key || srJob()) return;
    await runSuperResPrepare(current, scale, 'cache_miss');
  }

  async function saveEditedWork() {
    const current = asset();
    if (!current || current.kind === 'video' || busy()) return;
    if (editOpen()) {
      const ok = await flushEditSave();
      if (!ok) return;
    }
    const prefs = readEditSavePreferences();
    const resolved = resolveSaveDestination(current, prefs, desktop);
    if (!prefs.askBeforeSave && !resolved.needsPrompt) {
      const last = readLastExportState();
      await exportWithPreset([current.id], last.recipe, resolved.directory, resolved.createParentDir);
      return;
    }
    setExportSuggestion({
      directory: resolved.directory || undefined,
      createParentDir: resolved.createParentDir,
    });
    setExportTargets([current.id]);
  }

  async function resetAllEdits() {
    const current = asset();
    if (!current || current.kind === 'video') return;
    setCropPreset('free');
    setCropSwapped(false);
    setSelectedMaskId(null);
    setMaskOverlayVisible(false);
    handleRecipeChange(defaultRecipe(), { commit: true, label: '全部复位', autoMeta: null });
    setNotice('已复位全部编辑参数');
  }

  function swapCropAspectOrientation() {
    const preset = (editRecipe().geometry.aspect_preset || cropPreset() || 'free') as AspectPreset;
    const nextSwapped = !cropSwapped();
    setCropSwapped(nextSwapped);
    if (preset === 'free' || preset === '1:1') return;
    const dims = cropFrameDims();
    const ratio = resolveAspectRatio(preset, nextSwapped, dims.width, dims.height);
    if (ratio) {
      const fitted = fitCropToAspect(crop(), ratio, dims.width, dims.height);
      setCrop(fitted);
      handleRecipeChange({
        ...editRecipe(),
        geometry: {
          ...editRecipe().geometry,
          crop: isFullCrop(fitted) ? null : fitted,
        },
      });
    }
  }

  function beginCrop() {
    if (!asset() || asset()!.kind === 'video' || busy()) return;
    if (editOpen()) {
      const rec = editRecipe();
      setCrop({ ...(rec.geometry.crop || fullCrop) });
      setCropPreset((rec.geometry.aspect_preset as AspectPreset) || 'free');
      setCropSwapped(false);
      setCropMode(true);
      activity();
      return;
    }
    enterEditMode({ startCrop: true });
  }
  async function saveCrop() {
    if (!asset() || !validCrop(crop())) return;
    await action('保存裁剪…', async () => {
      await changed(await execute<Asset>('asset.crop', { id: asset()!.id, ...crop() }), 'crop');
      setCropMode(false);
      setNotice('裁剪配方已保存。');
    });
  }
  async function resetCrop() {
    const target = asset();
    if (!target) return;
    await action('重置裁剪…', async () => {
      await changed(await execute<Asset>('asset.reset_crop', { id: target.id }), 'crop');
      setCrop({ ...fullCrop });
      setCropMode(false);
    });
  }
  async function runViewerOriginalExport(targets: OriginalExportTarget[]) {
    if (!targets.length) return;
    if (targets.length === 1) {
      const single = targets[0]!;
      await action('导出原片…', async () => {
        const destination = await chooseSave(single.filename);
        if (!destination) return;
        const result = await execute<{ path: string; bytes: number }>('asset.export_original', {
          id: single.id,
          destination,
        });
        setNotice(
          desktop ? `已导出原片：${result.path}` : `已导出原片 ${result.path}，并交给浏览器下载。`,
        );
      });
      return;
    }
    const directory = desktop ? await chooseDirectory('选择原片导出文件夹') : '';
    if (desktop && !directory) return;
    await action(`正在导出 ${targets.length} 个原片…`, async () => {
      const result = await exportOriginals(
        targets,
        directory ?? '',
        (done, total) => setBusy(`正在导出原片 ${done} / ${total}…`),
      );
      const summary = originalExportSummary(result, directory ?? '', desktop);
      if (summary.error) setError(summary.error);
      else setNotice(summary.notice!);
    });
  }
  async function requestViewerOriginalExport(targetIds: string[]) {
    if (!targetIds.length || busy()) return;
    setError('');
    try {
      const known = new Map<string, Asset>(Object.entries(items()));
      if (asset()) known.set(asset()!.id, asset()!);
      const plan = await resolveOriginalExportPlan(targetIds, known);
      if (!plan.allTargets.length) return;
      if (plan.needsFormatChoice) {
        setOriginalExportPlan(plan);
        return;
      }
      await runViewerOriginalExport(plan.allTargets);
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function exportImage() {
    const target = asset();
    if (!target) return;
    await requestViewerOriginalExport([target.id]);
  }
  async function exportWithPreset(
    targets: string[],
    recipe: ExportRecipe,
    directory: string,
    createParentDir = false,
  ) {
    await action(`正在导出成片 ${targets.length} 张…`, async () => {
      const known = new Map<string, Asset>(Object.entries(items()));
      if (asset()) known.set(asset()!.id, asset()!);
      const result = await exportPhotos(
        targets,
        directory,
        known,
        (done, count) => setBusy(`正在导出成片 ${done} / ${count}…`),
        recipe,
        createParentDir,
      );
      setExportTargets(null);
      setExportSuggestion({});
      const summary = exportSummary(result, directory, desktop);
      if (summary.error) {
        setError(summary.error);
      } else {
        const firstPath = result.paths[0];
        setNotice(
          summary.notice!,
          desktop && firstPath
            ? {
                label: '打开文件夹',
                onClick: () => void revealInFolder(firstPath).catch(() => undefined),
              }
            : undefined,
        );
      }
    });
  }
  async function syncViewerXmp(mode: 'write' | 'read') {
    const target = asset();
    if (!target) return;
    await action(mode === 'write' ? '正在写入 .xmp 伴随文件…' : '正在读取 .xmp 伴随文件…', async () => {
      const report = await execute<XmpSyncReport>(
        mode === 'write' ? 'asset.xmp.write' : 'asset.xmp.read',
        { ids: [target.id] },
      );
      if (report.errors.length) {
        setError(report.errors[0].message);
        return;
      }
      if (mode === 'read') {
        const refreshed = await execute<Asset>('asset.get', { id: target.id });
        await changed({ ...refreshed, preview_revision: Date.now() }, 'crop');
        setNotice(report.updated ? '已从 .xmp 同步标记与裁剪。' : '未检测到新的 .xmp 伴随变更。');
      } else {
        setNotice(
          report.written ? '已写入 .xmp 伴随文件。' : '当前照片无标记变更，无需生成 .xmp 伴随文件。',
        );
      }
    });
  }
  async function refreshOriginal() {
    const target = asset();
    if (!target || !desktop) return;
    await action('正在重新读取原图…', async () => {
      setRefreshing(true);
      try {
        const refreshed = await execute<Asset>('asset.refresh', { id: target.id });
        await changed({ ...refreshed, preview_revision: Date.now() }, 'refresh');
        setNotice('已重新读取原图。');
      } finally {
        setRefreshing(false);
      }
    });
  }
  return (
    <div
      ref={container}
      tabIndex={-1}
      class={`immersive-viewer ${mode() === 'cull' ? 'culling' : ''} ${mode() === 'cull' && asset()?.flag === 'reject' ? 'rejected' : ''} ${props.onClose ? 'viewer-overlay' : ''} ${showControls() ? '' : 'controls-hidden'} ${toolbarAutoHide() ? 'toolbar-autohide' : ''} ${showToolbar() ? '' : 'toolbar-hidden'} ${info() ? 'with-info' : ''} ${readOverlayFades(localStorage) ? 'overlay-fades' : ''}`}
      onPointerMove={pointerMoveActivity}
      onPointerDown={(event) => {
        activity();
        if (
          toolbarAutoHide() &&
          (event.clientY <= 64 ||
            (event.target instanceof HTMLElement && !!event.target.closest('.nl-viewer-bar')))
        ) {
          clearTimeout(toolbarTimer);
          toolbarTimer = undefined;
          setToolbarAwake(true);
        }
        if (
          (event.target as HTMLElement).closest('.photo-stage') &&
          !isControl(event.target) &&
          !(event.target instanceof HTMLVideoElement)
        )
          container.focus({ preventScroll: true });
      }}
      onFocusIn={(event) => {
        setControlFocus(isControl(event.target));
        activity();
      }}
      onFocusOut={(event) => setControlFocus(isControl(event.relatedTarget))}
      role={props.onClose ? 'dialog' : undefined}
      aria-modal={props.onClose ? true : undefined}
      aria-label="沉浸影像查看器"
    >
      <Show when={editOpen() && leftRailOpen() && asset() && asset()!.kind !== 'video'}>
        <EditLeftRail
          asset={asset()!}
          recipe={editRecipe()}
          viewport={photoViewport()}
          history={editHistory()}
          historyIndex={editHistoryIndex()}
          onJumpHistory={jumpToEditHistory}
          onFitZoom={() => viewportCtrl?.fit()}
          onSetActualScale={(scale) => viewportCtrl?.setActualScale(scale)}
          onNavigateCenter={(nx, ny) => viewportCtrl?.panToNormalizedCenter(nx, ny)}
          onApplyRecipe={handleRecipeChange}
          onSnapshotRestored={handleSnapshotRestored}
          onEnsureSaved={async () => {
            await flushEditSave();
          }}
          onNotify={(msg) => {
            setError('');
            setNotice(msg);
          }}
          onError={(msg) => {
            setNotice('');
            setError(msg);
          }}
          onCollapse={toggleLeftRail}
        />
      </Show>
      <div class="viewer-image-area">
        <header class="nl-viewer-bar immersive-toolbar viewer-chrome">
          <IconButton
            icon="arrow-left"
            size="sm"
            tipAlign="start"
            label="返回图片库"
            onClick={manager}
          />
          <Show when={editOpen() && asset() && asset()!.kind !== 'video'}>
            <IconButton
              icon="layout-sidebar"
              size="sm"
              tipAlign="start"
              label={leftRailOpen() ? '收起导航与历史栏' : '展开导航与历史栏'}
              pressed={leftRailOpen()}
              onClick={toggleLeftRail}
            />
          </Show>
          <div class="viewer-filename">
            <Show when={!info() || !asset()}>
              <strong title={asset()?.path || asset()?.filename}>
                {asset()?.filename || folder()?.nameOf(id() || '') || '影像查看器'}
              </strong>
              <Show when={!editOpen() && asset() && describePairBadge(asset()!).isPair}>
                {(() => {
                  const p = () => describePairBadge(asset()!);
                  return (
                    <span
                      class="viewer-pair-pill"
                      classList={{ 'has-pair-edits': p().anyEdited }}
                      title={p().tooltip}
                    >
                      <span
                        class="filetype-side"
                        classList={{
                          'is-edited': p().rawEdited,
                          'is-muted': p().anyEdited && !p().rawEdited,
                        }}
                      >
                        {p().rawExt}
                      </span>
                      <span class="filetype-sep">+</span>
                      <span
                        class="filetype-side"
                        classList={{
                          'is-edited': p().jpgEdited,
                          'is-muted': !p().jpgEdited,
                        }}
                      >
                        J
                      </span>
                    </span>
                  );
                })()}
              </Show>
            </Show>
            <Show when={folder()}>
              <span class="viewer-folder">{folder()!.folderName}</span>
            </Show>
            <Show when={ids().length > 1}>
              <span aria-label={`第 ${Math.max(0, index() + 1)} 张，共 ${ids().length} 张`}>
                {Math.max(0, index() + 1)} / {ids().length}
              </span>
            </Show>
          </div>
          <div class="viewer-toolbar-actions">
            <Segmented
              size="sm"
              label="查看模式"
              value={mode()}
              onChange={(next) => next !== mode() && toggleMode()}
              options={[
                { value: 'view', label: '查看' },
                { value: 'cull', label: '选片', shortcut: 'Shift+C' },
              ]}
            />
            <Show when={mode() === 'cull'}>
              <Show when={ids().length > 1}>
                <Segmented
                  size="sm"
                  label="选片视图"
                  value={cullView()}
                  onChange={(next) => {
                    if (next === 'compare') {
                      cancelPulse();
                      setCompareAnchor(Math.max(0, index()));
                    }
                    setCullView(next as 'single' | 'compare');
                  }}
                  options={[
                    { value: 'single', label: '单张', shortcut: 'G' },
                    { value: 'compare', label: '对比', shortcut: 'C' },
                  ]}
                />
              </Show>
              <Toggle pressed={autoAdvance()} onChange={() => toggleAutoAdvance()}>
                自动下一张
              </Toggle>
            </Show>
            <IconButton
              size="sm"
              icon="layout-dashboard"
              label="叠加信息（D）"
              shortcut="D"
              pressed={overlayVisible()}
              onClick={() => setOverlayVisible((value) => !value)}
            />
            <Show when={ids().length > 1 && !compareIds().length}>
              <IconButton
                size="sm"
                icon="layout-bottombar"
                label="底部胶片条（T）"
                shortcut="T"
                pressed={stripVisible()}
                onClick={toggleStripVisible}
              />
            </Show>
            <button
              type="button"
              class="nl-icon-btn nl-icon-btn--sm focus-toggle"
              classList={{ active: focusVisible() && !focusUnavailableReason() }}
              aria-label="显示对焦点（Shift+F）"
              aria-keyshortcuts="Shift+F"
              aria-pressed={focusVisible() && !focusUnavailableReason()}
              aria-disabled={focusUnavailableReason() ? 'true' : 'false'}
              aria-describedby={focusHelpId}
              title={focusUnavailableReason() || '显示对焦点（Shift+F）· 实线选定，虚线活动'}
              onClick={toggleFocus}
            >
              <Icon name="focus-2" size={16} />
            </button>
            <span id={focusHelpId} class="visually-hidden">
              {focusUnavailableReason() ||
                '显示相机记录的对焦区域。实线为选定区域，虚线为活动区域。'}
            </span>
            <IconButton
              size="sm"
              icon="adjustments-horizontal"
              label={
                asset()?.kind === 'video'
                  ? '视频暂不支持调色编辑'
                  : editOpen()
                    ? '收起编辑面板（E）'
                    : '编辑（E）'
              }
              shortcut={asset()?.kind === 'video' ? undefined : 'E'}
              pressed={editOpen()}
              disabled={!asset() || asset()?.kind === 'video' || !!busy()}
              onClick={toggleEditPanel}
            />
            <IconButton
              size="sm"
              icon={isFullscreen() ? 'arrows-minimize' : 'arrows-maximize'}
              label={isFullscreen() ? '退出全屏（F）' : '全屏（F）'}
              shortcut="F"
              pressed={isFullscreen()}
              onClick={() => void fullscreen()}
            />
            <IconButton
              size="sm"
              icon="more"
              label="更多"
              aria-haspopup="menu"
              onClick={moreMenu}
            />
            <IconButton
              size="sm"
              icon="layout-sidebar-right"
              tipAlign="end"
              label="影像信息（I）"
              shortcut="I"
              pressed={info()}
              onClick={() => {
                if (!info() && editOpen()) {
                  void flushEditAndProceed(() => {
                    exitEditModeImmediate();
                    setInfo(true);
                  });
                } else {
                  setInfo((value) => !value);
                }
              }}
            />
            <Show when={!props.onClose}>
              <IconButton
                size="sm"
                icon="close"
                tipAlign="end"
                label="关闭查看器（Esc）"
                shortcut="Esc"
                onClick={close}
              />
            </Show>
          </div>
        </header>
        <Show when={outside() && !props.onClose}>
          <div class="viewer-banner" role="note">
            <span>
              {folder() ? `“${folder()!.folderName}”不在图片库中，` : '这张照片不在图片库中，'}
              评级和旗标只保存在本机。
            </span>
            <button
              class="button small"
              disabled={!!busy()}
              onClick={() => void addFolderToLibraries()}
            >
              加入图片库
            </button>
            <button class="icon-button" aria-label="关闭提示" onClick={() => setOutside(false)}>
              <Icon name="close" size={15} />
            </button>
          </div>
        </Show>
        <Show when={error()}>
          <div class="viewer-alert error" role="alert">
            <Icon name="info" />
            <span>{error()}</span>
            <button class="icon-button" aria-label="关闭错误提示" onClick={() => setError('')}>
              <Icon name="close" size={15} />
            </button>
          </div>
        </Show>
        <Show when={notice()}>
          <div
            class="viewer-alert success"
            role="status"
            onMouseEnter={() => {
              noticePaused = true;
              clearTimeout(noticeTimer);
            }}
            onMouseLeave={() => {
              noticePaused = false;
              scheduleNoticeDismiss();
            }}
          >
            <Icon name="check" />
            <span>{notice()}</span>
            <Show when={noticeAction()}>
              {(act) => (
                <button
                  type="button"
                  class="button small viewer-alert-action"
                  onClick={() => {
                    act().onClick();
                    clearNotice();
                  }}
                >
                  {act().label}
                </button>
              )}
            </Show>
            <button class="icon-button" aria-label="关闭完成提示" onClick={clearNotice}>
              <Icon name="close" size={15} />
            </button>
          </div>
        </Show>
        <Show when={!compareIds().length && asset()}>
          {(current) => (
            <ViewerOverlay
              asset={current()}
              context={{
                index: Math.max(0, index() + 1),
                total: ids().length,
                folder: folder()?.folderName,
              }}
              visible={overlayVisible() && !cropMode()}
              editing={editingOverlay()}
              suppressHistogram={(info() || editOpen()) && !editingOverlay()}
              deferHistogram={previewPending()}
              onEditing={(value) => {
                setEditingOverlay(value);
                if (!value) container.focus({ preventScroll: true });
              }}
            />
          )}
        </Show>
        <Show when={history.offer()} keyed>
          {(entry) => (
            <div class="viewer-alert success" role="status">
              <Icon name="check" />
              <span>{entry.label}</span>
              <button
                class="button small"
                aria-keyshortcuts="Meta+Z Control+Z"
                onClick={() => void undoLatest(entry)}
              >
                撤销 <kbd class="nl-kbd">⌘Z</kbd>
              </button>
            </div>
          )}
        </Show>
        <hud.Host tone="viewer" />
        <Show when={compareIds().length}>
          <CompareStage
            ids={compareIds()}
            assets={compareAssets()}
            activeId={id()}
            count={compareCount()}
            onCountChange={setCompareCount}
            syncLocked={compareSync()}
            onToggleSync={() => setCompareSync((value) => !value)}
            preferRaw={preferRaw()}
            clippingEnabled={clippingEnabled()}
            onToggleClipping={() => toggleClipping(false)}
            zoomToggle={zoomToggle()}
            onSelect={(nextId) => {
              cancelPulse();
              setId(nextId);
              container.focus({ preventScroll: true });
            }}
            onExitCompare={() => setCullView('single')}
          />
        </Show>
        <Show when={!compareIds().length}>
          <Show
            when={asset()}
            fallback={
              <div class="viewer-loading" role="status" aria-live="polite">
                {loading() ? (
                  <>
                    <Show
                      when={stagePlaceholder()}
                      fallback={
                        <Show when={previousFrame()}>
                          {(src) => (
                            <img
                              class="photo-placeholder previous-frame"
                              src={src()}
                              crossOrigin={previewCrossOrigin(src())}
                              alt=""
                              aria-hidden="true"
                            />
                          )}
                        </Show>
                      }
                    >
                      {(src) => (
                        <img
                          class="photo-placeholder"
                          src={src()}
                          crossOrigin={previewCrossOrigin(src())}
                          alt=""
                          aria-hidden="true"
                        />
                      )}
                    </Show>
                    <span class="viewer-message over-placeholder">
                      <span class="spinner" />
                      <span>正在读取影像…</span>
                    </span>
                  </>
                ) : (
                  <>
                    <Icon name="photo" size={36} />
                    <span>暂时无法读取此影像</span>
                    <button class="button" onClick={() => id() && loadAsset(id()!)}>
                      重试
                    </button>
                  </>
                )}
              </div>
            }
          >
            {(current) => (
              <Show
                when={current().kind !== 'video'}
                fallback={
                  <VideoStage
                    asset={current()}
                    hasPrevious={!busy() && index() > 0}
                    hasNext={!busy() && index() < ids().length - 1}
                    onPrevious={() => move(-1)}
                    onNext={() => move(1)}
                    registerTogglePlay={(fn) => {
                      toggleVideoPlay = fn;
                    }}
                    registerToggleMute={(fn) => {
                      toggleVideoMute = fn;
                    }}
                    onOpenExternal={
                      desktop && !current().source_key && current().path
                        ? () =>
                            void openExternal({ id: current().id, path: current().path }).catch(
                              (e) => setError(errorMessage(e)),
                            )
                        : undefined
                    }
                    onInspected={(inspected) => {
                      if (inspected.id !== current().id) return;
                      const enriched: Asset = {
                        ...current(),
                        width: inspected.width,
                        height: inspected.height,
                        metadata: inspected.metadata,
                        availability: inspected.availability,
                        cache_pinned: inspected.cache_pinned,
                      };
                      remember([enriched]);
                      setAsset((previous) =>
                        previous && previous.id === inspected.id
                          ? {
                              ...previous,
                              width: inspected.width,
                              height: inspected.height,
                              metadata: inspected.metadata,
                              availability: inspected.availability,
                              cache_pinned: inspected.cache_pinned,
                            }
                          : previous,
                      );
                    }}
                  />
                }
              >
                <PhotoView
                  asset={current()}
                  cropMode={cropMode()}
                  crop={crop()}
                  setCrop={(nextCrop) => {
                    setCrop(nextCrop);
                    if (editOpen()) {
                      handleRecipeChange({
                        ...editRecipe(),
                        geometry: {
                          ...editRecipe().geometry,
                          crop: isFullCrop(nextCrop) ? null : nextCrop,
                        },
                      });
                    }
                  }}
                  onPrevious={() => move(-1)}
                  onNext={() => move(1)}
                  hasPrevious={!busy() && !cropMode() && index() > 0}
                  hasNext={!busy() && !cropMode() && index() < ids().length - 1}
                  focusEnabled={focusVisible()}
                  focusRegions={focus().regions}
                  zoomToggle={zoomToggle()}
                  fill={false}
                  preferRaw={preferRaw()}
                  rawUnavailable={rawUnavailable(current())}
                  rawFallback={isRawFallback(current().id)}
                  onRawFallback={markRawFallback}
                  superResScale={activeSuperResScale()}
                  superResReadyTick={srReadyTick()}
                  onSuperResCacheMiss={(scale) => void handleSuperResCacheMiss(scale)}
                  onTogglePreferRaw={
                    rawUnavailable(current()) ||
                    isRawFallback(current().id) ||
                    Boolean(current().source_key && !current().cache_pinned)
                      ? undefined
                      : () => toggleRawMode(false)
                  }
                  clippingEnabled={clippingEnabled()}
                  onToggleClipping={() => toggleClipping(false)}
                  cropAspect={cropAspect()}
                  editActive={editOpen()}
                  editRecipe={editRecipe()}
                  cropOverlay={cropOverlay()}
                  straightenActive={straightenActive()}
                  eyedropperActive={eyedropperActive()}
                  showBefore={showBefore()}
                  splitBeforeAfter={splitBeforeAfter()}
                  thresholdMode={thresholdMode()}
                  selectedMask={editOpen() ? activeSelectedMask() : null}
                  maskOverlayId={
                    editOpen() && maskOverlayVisible() ? (activeSelectedMask()?.id ?? null) : null
                  }
                  onChangeMaskLayer={(nextMask, commit) => {
                    const cur = editRecipe();
                    handleRecipeChange(
                      {
                        ...cur,
                        masks: cur.masks.map((m) => (m.id === nextMask.id ? nextMask : m)),
                      },
                      { commit },
                    );
                  }}
                  onChangeAngle={(angle, nextCrop) => {
                    setCrop(nextCrop);
                    handleRecipeChange({
                      ...editRecipe(),
                      geometry: {
                        ...editRecipe().geometry,
                        angle,
                        crop: isFullCrop(nextCrop) ? null : nextCrop,
                      },
                    });
                  }}
                  onFinishStraighten={() => setStraightenActive(false)}
                  onSampleWb={(temp, tint) => {
                    setEyedropperActive(false);
                    handleRecipeChange({
                      ...editRecipe(),
                      wb: {
                        mode: 'custom',
                        temp,
                        tint,
                      },
                    });
                    setNotice(`已采样中性灰白平衡：${temp} K / 色调 ${tint >= 0 ? `+${tint}` : tint}`);
                  }}
                  onLiveHistogram={setLiveHistogram}
                  onViewportChange={setPhotoViewport}
                  onRegisterViewportController={(ctrl) => {
                    viewportCtrl = ctrl;
                  }}
                  onPreviewStateChange={(state) => {
                    if (current().id !== id() || state.key !== currentPreviewKey()) return;
                    setPreviewKey(state.key);
                    setPreviewPending(state.loading);
                    setPreviewFailed(state.failed);
                    setPreviewMapping(state.loading || state.failed ? undefined : state.mapping);
                    if (
                      !state.loading &&
                      !state.failed &&
                      state.asset?.id === current().id &&
                      (state.asset.metadata !== current().metadata ||
                        state.asset.width !== current().width ||
                        state.asset.height !== current().height)
                    ) {
                      const inspected = state.asset;
                      const enriched: Asset = {
                        ...current(),
                        width: inspected.width,
                        height: inspected.height,
                        metadata: inspected.metadata,
                        availability: inspected.availability,
                        cache_pinned: inspected.cache_pinned,
                      };
                      remember([enriched]);
                      setAsset(
                        (previous) =>
                          previous && {
                            ...previous,
                            width: inspected.width,
                            height: inspected.height,
                            metadata: inspected.metadata,
                            availability: inspected.availability,
                            cache_pinned: inspected.cache_pinned,
                          },
                      );
                    }
                  }}
                />
              </Show>
            )}
          </Show>
        </Show>
        <Show when={mode() === 'cull' && !compareIds().length && !cropMode() && asset()}>
          {(current) => (
            <CullBar
              asset={current()}
              total={ids().length}
              seen={ids().filter((each) => seen().has(each)).length}
              picks={picks().length}
              rejects={rejects().length}
              busy={!!busy()}
              hasStrip={!compareIds().length && ids().length > 1}
              stripVisible={stripVisible()}
              onToggleStrip={toggleStripVisible}
              onFlag={(flag) => void mark('flag', flag)}
              onRate={(rating) => void mark('rate', rating)}
              onColorLabel={(color) => void colorLabelPhoto(color, false)}
              onFinish={() => setReview(true)}
              pulse={pulse()?.kind}
              position={queueLoading() ? undefined : Math.max(0, index() + 1)}
            />
          )}
        </Show>
        <Show when={stripVisible() && !compareIds().length && !cropMode() && ids().length > 1}>
          <Filmstrip
            ids={ids()}
            items={items()}
            current={slotId()}
            mode={editOpen() ? 'edit' : mode() === 'cull' ? 'cull' : 'view'}
            seen={seen()}
            dirtySlotId={editOpen() && editSaving() ? slotId() : null}
            onSelect={(next) => {
              if (next === slotId() || srJob()) return;
              void flushEditAndProceed(() => {
                cancelPulse();
                explicitVariantChoice = null;
                setId(next);
                container.focus({ preventScroll: true });
              });
            }}
          />
        </Show>
        <Show when={busy()}>
          <div class="viewer-operation-status" role="status">
            <span class="spinner small" />
            {busy()}
          </div>
        </Show>
      </div>
      <Show when={menu()}>
        {(state) => <ContextMenu menu={state()} onClose={() => setMenu(undefined)} />}
      </Show>
      <Show when={review()}>
        <CullReview
          picks={picks()}
          rejects={rejects()}
          canTrash={!rejects().some((item) => item.source_key)}
          busy={!!busy()}
          onBack={() => {
            setReview(false);
            container.focus({ preventScroll: true });
          }}
          onExport={(targets) => {
            const firstPick = picks()[0] ?? asset();
            if (firstPick) {
              const resolved = resolveSaveDestination(firstPick, readEditSavePreferences(), desktop);
              setExportSuggestion({
                directory: resolved.directory || undefined,
                createParentDir: resolved.createParentDir,
              });
            }
            setExportTargets(targets);
          }}
          onExportOriginal={(targets) => void requestViewerOriginalExport(targets)}
          onTrash={(targets) => {
            setReview(false);
            container.focus({ preventScroll: true });
            void trash(targets);
          }}
        />
      </Show>
      <Show when={editOpen() && asset() && asset()!.kind !== 'video'}>
        <EditPanel
          asset={asset()!}
          recipe={editRecipe()}
          histogram={liveHistogram()}
          cropActive={cropMode()}
          cropOverlay={cropOverlay()}
          cropSwapped={cropSwapped()}
          straightenActive={straightenActive()}
          eyedropperActive={eyedropperActive()}
          clippingWarning={clippingEnabled()}
          splitBeforeAfter={splitBeforeAfter()}
          saving={editSaving()}
          saveError={editSaveError()}
          onRetrySave={() => void flushEditSave(true)}
          canUndo={canEditUndo()}
          canRedo={canEditRedo()}
          sessionDirty={editSessionDirty()}
          historyEntry={currentEditHistoryEntry()}
          autoTriggerSeq={autoTriggerSeq()}
          variants={asset()!.variants}
          onSwitchVariant={(variantId) => {
            if (variantId === asset()!.id || srJob()) return;
            const currentSlot = slotId();
            void flushEditAndProceed(() => {
              explicitVariantChoice = { slotId: currentSlot, variantId };
              setVariantToSlot((prev) => ({ ...prev, [variantId]: currentSlot }));
              setId(variantId);
            });
          }}
          onChangeRecipe={handleRecipeChange}
          onUndo={undoEditStep}
          onRedo={redoEditStep}
          onDiscardSession={() => void discardEditSession()}
          onSaveWork={() => void saveEditedWork()}
          onRequestSuperRes={(scale) => void requestSuperResScale(scale)}
          superResBusy={!!srJob()}
          onOpenAiSettings={props.onOpenAiSettings ? openAiSettingsSafely : undefined}
          onEnsureSaved={async () => {
            await flushEditSave();
          }}
          onFinish={() => void finishEditPanel()}
          onToggleCrop={() => {
            if (cropMode()) {
              setCropMode(false);
              setStraightenActive(false);
            } else {
              setCropMode(true);
            }
          }}
          onCycleOverlay={() => setCropOverlay((prev) => nextCropOverlay(prev))}
          onSwapAspect={swapCropAspectOrientation}
          onToggleStraighten={() => setStraightenActive((v) => !v)}
          onToggleEyedropper={() => setEyedropperActive((v) => !v)}
          onToggleClipping={() => toggleClipping(false)}
          onToggleSplit={() => setSplitBeforeAfter((v) => !v)}
          onThresholdMode={setThresholdMode}
          selectedMaskId={selectedMaskId()}
          maskOverlayVisible={maskOverlayVisible()}
          maskPanelTriggerSeq={maskPanelTriggerSeq()}
          onSelectMask={(id) => {
            setSelectedMaskId(id);
            if (!id) setMaskOverlayVisible(false);
          }}
          onToggleMaskOverlay={() => setMaskOverlayVisible((v) => !v)}
          onResetAll={() => void resetAllEdits()}
          onClose={() => void finishEditPanel()}
          onNotify={(msg) => {
            setError('');
            setNotice(msg);
          }}
          onError={(msg) => {
            setNotice('');
            setError(msg);
          }}
        />
      </Show>
      <Show when={info() && asset()}>
        <AssetInspector
          asset={asset()!}
          busy={!!busy()}
          deferHistogram={previewPending()}
          cropMode={cropMode()}
          crop={crop()}
          setCrop={setCrop}
          cropAspectPreset={cropPreset()}
          cropAspectSwapped={cropSwapped()}
          onSelectCropAspect={selectCropAspect}
          onSaveCrop={saveCrop}
          onResetCrop={resetCrop}
          onRate={rate}
          onColorLabel={(color) => void colorLabelPhoto(color, false)}
          onKeywordsUpdated={(keywords) => {
            const current = asset();
            if (current) void changed({ ...current, keywords }, 'keywords');
          }}
          onCrop={beginCrop}
          onExport={() => void saveEditedWork()}
          onRefresh={desktop ? refreshOriginal : undefined}
          onClose={() => {
            setInfo(false);
            setCropMode(false);
          }}
        />
      </Show>
      <Show when={originalExportPlan()}>
        {(plan) => (
          <OriginalExportDialog
            plan={plan()}
            busy={!!busy()}
            onClose={() => {
              setOriginalExportPlan(null);
              container.focus({ preventScroll: true });
            }}
            onConfirm={(choice) => {
              const chosen = targetsForOriginalChoice(plan(), choice);
              setOriginalExportPlan(null);
              void runViewerOriginalExport(chosen);
            }}
          />
        )}
      </Show>
      <Show when={exportTargets()}>
        {(targets) => {
          const singleRecipe = () =>
            editOpen() ? editRecipe() : normalizeRecipe(asset()?.edit, asset()?.crop);
          const singleSuperResScale = (): SuperResScale =>
            targets().length === 1 ? singleRecipe().super_res.scale : 1;
          const singleSuperResDims = () =>
            targets().length === 1 ? computeSuperResExportDims(asset(), singleRecipe()) : undefined;
          return (
            <ExportDialog
              count={targets().length}
              sample={asset()}
              suggestedDirectory={exportSuggestion().directory}
              createParentDir={exportSuggestion().createParentDir}
              showQuickSaveOption={targets().length === 1}
              superResScale={singleSuperResScale()}
              superResDims={singleSuperResDims()}
              busy={!!busy()}
              onClose={() => {
                setExportTargets(null);
                setExportSuggestion({});
                container.focus({ preventScroll: true });
              }}
              onConfirm={(recipe, dir, createParentDir) =>
                void exportWithPreset(targets(), recipe, dir, createParentDir)
              }
            />
          );
        }}
      </Show>
      <Show when={srJob()?.visible ? srJob() : null}>
        {(job) => {
          const engineLabel = () => {
            const e = job().engine;
            if (!e) return '正在准备超分辨率引擎';
            if (e.startsWith('onnx:')) {
              return job().executionProvider ? `ONNX AI · ${job().executionProvider}` : 'ONNX AI';
            }
            return '内置高清放大（Lanczos3）';
          };
          const phaseLabel = () => {
            if (job().cancelling) return '正在取消…';
            switch (job().phase) {
              case 'decode':
                return '正在解码原图…';
              case 'upscale':
                return job().totalTiles > 0
                  ? `正在分块重建 (${job().completedTiles} / ${job().totalTiles})`
                  : '正在分块重建…';
              case 'cache':
                return '正在写入缓存…';
              case 'done':
                return '即将完成…';
              default:
                return '正在处理…';
            }
          };
          const isIndeterminate = () =>
            job().phase === 'decode' || job().phase === 'cache' || job().totalTiles === 0;
          const clampedPct = () => Math.max(0, Math.min(100, Math.round(job().percent)));
          return (
            <div
              class="edit-sr-mask"
              role="dialog"
              aria-modal="true"
              aria-labelledby="edit-sr-mask-title"
              aria-describedby="edit-sr-mask-desc"
              data-testid="edit-sr-mask"
              onPointerDown={(e) => {
                e.stopPropagation();
                if (e.target === e.currentTarget) e.preventDefault();
              }}
              onClick={(e) => e.stopPropagation()}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
              }}
              onWheel={(e) => {
                e.preventDefault();
                e.stopPropagation();
              }}
            >
              <div class="edit-sr-card">
                <div class="edit-sr-card-head">
                  <span class="spinner small" aria-hidden="true" />
                  <h3 id="edit-sr-mask-title" class="edit-sr-card-title">
                    正在生成 {job().scale}× 超分辨率底图…
                  </h3>
                </div>
                <div id="edit-sr-mask-desc" class="edit-sr-card-meta">
                  <span>{engineLabel()}</span>
                  <Show when={job().srcW > 0 && job().srcH > 0}>
                    <span class="edit-sr-card-spec">
                      {job().srcW} × {job().srcH} → {job().srcW * job().scale} ×{' '}
                      {job().srcH * job().scale} px
                    </span>
                  </Show>
                </div>
                <div class="edit-sr-card-progress-row">
                  <span>{phaseLabel()}</span>
                  <Show when={!isIndeterminate()}>
                    <span class="edit-sr-card-pct">{clampedPct()}%</span>
                  </Show>
                </div>
                <div
                  class="edit-sr-track"
                  classList={{ 'is-indeterminate': isIndeterminate() }}
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={isIndeterminate() ? undefined : clampedPct()}
                >
                  <span
                    class="edit-sr-fill"
                    style={{ '--sr-progress': String(clampedPct() / 100) }}
                  />
                </div>
                <div class="edit-sr-card-foot">
                  <Button
                    ref={(el) => {
                      srCancelBtnRef = el;
                    }}
                    variant="secondary"
                    size="sm"
                    disabled={job().cancelling}
                    onClick={() => void cancelActiveSuperRes()}
                  >
                    {job().cancelling ? '正在取消…' : '取消'}
                    <kbd class="nl-kbd">Esc</kbd>
                  </Button>
                </div>
              </div>
            </div>
          );
        }}
      </Show>
    </div>
  );
}
