import {
  batch,
  createEffect,
  For,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
  Show,
} from 'solid-js';
import { execute, schedulePreview, subscribeAiPacksChanged } from './api';
import { isQueueAbort, untilAborted } from './concurrency';
import { loadImage, previewCrossOrigin, previewUrl, type PreviewTier } from './preview-url';
import ClippingIcon from './ClippingIcon';
import ClippingOverlay from './ClippingOverlay';
import { needsFullTier } from './compare-sync';
import { cropFromPointsWithAspect } from './crop-aspect';
import {
  describePairBadge,
  errorMessage,
  imageRequestKey,
  resolveEffectivePreferRaw,
  type Asset,
  type Crop,
  type Preview,
  type FocusRegion,
} from './model';
import Icon from './Icon';
import CropCanvas from './edit/CropCanvas';
import MaskCanvas from './edit/MaskCanvas';
import type { CropOverlayKind } from './edit/crop-geometry';
import {
  defaultRecipe,
  hasNonCropEdits,
  wbFromSampledRgb,
  type EditRecipe,
  type MaskLayer,
} from './edit/recipe';
import {
  EditWebglEngine,
  type LiveHistogram,
  type ThresholdMode,
} from './edit/webgl-engine';
import {
  acquireViewerImage,
  clearViewerFrameCache,
  dropViewerFrame,
  getViewerFrame,
  rememberViewerFrame,
  viewerFrameKey,
} from './viewer-frame-cache';

interface DecodedPreviewEntry {
  url: string;
  width?: number;
  height?: number;
}

/**
 * URLs and intrinsic aspect ratios of previews this window has already decoded (grid thumbnails,
 * prefetched viewer tiers), by asset and revision.
 */
const decodedThumbnails = new Map<string, DecodedPreviewEntry>();
const thumbnailKey = (asset: Pick<Asset, 'id' | 'preview_revision'>) =>
  `${asset.id}:${asset.preview_revision || 0}`;
export function rememberDecodedPreview(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
  url: string,
  width?: number,
  height?: number,
) {
  const key = thumbnailKey(asset);
  const previous = decodedThumbnails.get(key);
  decodedThumbnails.delete(key);
  decodedThumbnails.set(key, {
    url,
    width: width && width > 0 ? width : previous?.width,
    height: height && height > 0 ? height : previous?.height,
  });
  if (decodedThumbnails.size > 1000)
    decodedThumbnails.delete(decodedThumbnails.keys().next().value!);
}
export function decodedThumbnail(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
): string | undefined {
  return decodedThumbnails.get(thumbnailKey(asset))?.url;
}
export function decodedThumbnailDims(
  asset: Pick<Asset, 'id' | 'preview_revision'>,
): { width: number; height: number } | undefined {
  const entry = decodedThumbnails.get(thumbnailKey(asset));
  return entry?.width && entry?.height ? { width: entry.width, height: entry.height } : undefined;
}
const visibilityTargets = new Map<Element, (visible: boolean) => void>();
let visibilityObserver: IntersectionObserver | undefined;
/**
 * One observer for every grid cell: all entries of a scroll arrive in a single callback, so
 * every cell that left the viewport cancels its queued or in-flight load before a freed lane
 * slot can be handed to another stale cell.
 */
function observeVisibility(element: Element, onChange: (visible: boolean) => void) {
  visibilityObserver ??= new IntersectionObserver(
    (entries) => {
      for (const entry of entries) visibilityTargets.get(entry.target)?.(entry.isIntersecting);
    },
    { rootMargin: '200px' },
  );
  const observer = visibilityObserver;
  visibilityTargets.set(element, onChange);
  observer.observe(element);
  return () => {
    visibilityTargets.delete(element);
    observer.unobserve(element);
  };
}

function flagLabel(flag?: Asset['flag']) {
  return flag === 'pick' ? '，留用' : flag === 'reject' ? '，淘汰' : '';
}
function colorLabelText(color?: Asset['color_label']) {
  if (!color || color === 'none') return '';
  const map: Record<string, string> = {
    red: '，红色标',
    yellow: '，黄色标',
    green: '，绿色标',
    blue: '，蓝色标',
  };
  return map[color] || '';
}

export function Thumbnail(props: {
  asset: Asset;
  tier: PreviewTier;
  selected?: boolean;
  /** The photo that keyboard actions and the detail panel follow. */
  focused?: boolean;
  /** Grid roving focus: only one thumbnail is in the Tab order. Omitted means tabbable. */
  tabbable?: boolean;
  compact?: boolean;
  /** Fills a justified-grid tile; name and stars show on hover instead of below. */
  tile?: boolean;
  onSelect: (event: MouseEvent) => void;
  onOpen: () => void;
  /** Right-click, Shift+F10 or the Menu key; receives the anchor point. */
  onMenu?: (point: { x: number; y: number }) => void;
}) {
  let element!: HTMLButtonElement;
  const [visible, setVisible] = createSignal(false);
  /**
   * Each layer's <img> is its own loader: it joins the DOM hidden (still fetching and decoding)
   * when the scheduler grants a slot and is revealed in place, so every image is requested once.
   */
  type Layer = { key: string; image: HTMLImageElement; request?: Promise<HTMLImageElement> };
  const [layers, setLayers] = createSignal<Layer[]>([]);
  const [shown, setShown] = createSignal(false);
  const [previewLoading, setPreviewLoading] = createSignal(false);
  // Requests that were detached by an abort but have not settled yet, so re-entering the
  // viewport adopts them instead of issuing the same URL again.
  const inflight = new Map<string, Layer>();
  let loadedKey = '';
  let displayedKey = '';
  let disposed = false;
  let pending: { key: string; controller: AbortController } | undefined;
  const dropLayer = (layer: Layer) => setLayers((list) => list.filter((item) => item !== layer));
  function startLayer(
    key: string,
    url: string,
    asset: Pick<Asset, 'id' | 'preview_revision'>,
  ): Promise<HTMLImageElement> {
    const image = document.createElement('img');
    image.alt = '';
    image.style.visibility = 'hidden';
    const layer: Layer = { key, image };
    setLayers((list) => [...list, layer]);
    const request = loadImage(url, image);
    request.then(
      (decoded) => rememberDecodedPreview(asset, url, decoded.naturalWidth, decoded.naturalHeight),
      () => undefined,
    );
    layer.request = request;
    inflight.set(key, layer);
    const settled = () => {
      if (inflight.get(key) === layer) inflight.delete(key);
      if (loadedKey !== key && pending?.key !== key) dropLayer(layer);
    };
    request.then(settled, settled);
    return request;
  }
  function syncPreview() {
    if (disposed) return;
    const assetKey = imageRequestKey(props.asset);
    // A tier change keeps the current image on screen until the sharper one has decoded.
    const key = `${assetKey}:${props.tier}`;
    if (displayedKey !== assetKey) {
      displayedKey = assetKey;
      loadedKey = '';
      inflight.clear();
      setLayers([]);
      setShown(false);
    }
    if (!visible()) {
      pending?.controller.abort();
      return;
    }
    if (loadedKey === key || pending?.key === key) return;
    pending?.controller.abort();
    const current = { key, controller: new AbortController() };
    pending = current;
    setPreviewLoading(true);
    let cancelled = false;
    const asset = props.asset;
    const tier = props.tier;
    const adopted = inflight.get(key);
    const request = adopted?.request
      ? untilAborted(adopted.request, current.controller.signal)
      : schedulePreview(async () => startLayer(key, await previewUrl(asset, tier), asset), {
          source: props.asset.source_key ? 'remote' : 'local',
          priority: 'thumbnail',
          signal: current.controller.signal,
          rejectInFlightOnAbort: true,
        });
    if (adopted && !layers().includes(adopted)) setLayers((list) => [...list, adopted]);
    void request
      .then((image) => {
        if (disposed || `${imageRequestKey(props.asset)}:${props.tier}` !== key) return;
        const layer = layers().find((item) => item.image === image);
        if (!layer) return;
        loadedKey = key;
        image.style.visibility = '';
        // First reveal of this photo fades in; a sharper tier replacing it does not.
        if (!shown()) image.classList.add('nl-reveal');
        setLayers([layer]);
        setShown(true);
      })
      .catch((error) => {
        cancelled = isQueueAbort(error);
      })
      .finally(() => {
        if (disposed || pending !== current) return;
        pending = undefined;
        setPreviewLoading(false);
        // Drop a failed or detached-and-settled layer that will not be shown.
        if (loadedKey !== key)
          for (const layer of layers())
            if (layer.key === key && inflight.get(key) !== layer) dropLayer(layer);
        // An item can re-enter the viewport before cancellation has settled.
        if (cancelled && visible()) syncPreview();
      });
  }
  createEffect(syncPreview);
  onCleanup(() => {
    disposed = true;
    pending?.controller.abort();
  });
  onMount(() => {
    onCleanup(observeVisibility(element, setVisible));
  });
  return (
    <button
      ref={element}
      class={`thumbnail ${props.selected ? 'selected' : ''} ${props.focused ? 'focused' : ''} ${props.compact ? 'compact' : ''} ${props.tile ? 'tile' : ''} flag-${props.asset.flag || 'none'}`}
      data-asset-id={props.asset.id}
      tabIndex={props.tabbable === false ? -1 : 0}
      onClick={(event) => props.onSelect(event)}
      onDblClick={props.onOpen}
      onContextMenu={(event) => {
        if (!props.onMenu) return;
        event.preventDefault();
        props.onMenu({ x: event.clientX, y: event.clientY });
      }}
      onKeyDown={(event) => {
        if (
          props.onMenu &&
          (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))
        ) {
          event.preventDefault();
          event.stopPropagation();
          const rect = element.getBoundingClientRect();
          props.onMenu({ x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 });
          return;
        }
        if (
          event.key === 'Enter' ||
          (event.key === ' ' &&
            !event.repeat &&
            !event.shiftKey &&
            !event.ctrlKey &&
            !event.metaKey &&
            !event.altKey)
        ) {
          event.preventDefault();
          event.stopPropagation();
          props.onOpen();
        }
      }}
      aria-label={`${props.asset.filename}，${props.asset.rating} 星${flagLabel(props.asset.flag)}${colorLabelText(props.asset.color_label)}`}
      aria-pressed={!!props.selected}
      title={
        describePairBadge(props.asset).isPair
          ? `${props.asset.filename} · ${describePairBadge(props.asset).tooltip}`
          : props.asset.filename
      }
    >
      <div class="thumbnail-image">
        <Show when={!shown()}>
          <div class="thumbnail-fallback">
            <Icon name={props.asset.kind === 'video' ? 'player-play' : 'photo'} size={26} />
            <span>
              {previewLoading()
                ? '载入中'
                : props.asset.kind === 'video'
                  ? '视频'
                  : props.asset.kind === 'raw'
                    ? 'RAW'
                    : '无预览'}
            </span>
          </div>
        </Show>
        <For each={layers()}>{(layer) => layer.image}</For>
        <Show when={!props.tile}>
          {(() => {
            const pair = () => describePairBadge(props.asset);
            return (
              <Show
                when={pair().isPair}
                fallback={
                  <span
                    class="filetype"
                    classList={{ 'filetype--raw': props.asset.kind === 'raw' }}
                  >
                    {props.asset.extension.toUpperCase()}
                  </span>
                }
              >
                <span
                  class="filetype filetype--pair"
                  classList={{ 'has-pair-edits': pair().anyEdited }}
                  title={pair().tooltip}
                >
                  <span
                    class="filetype-side"
                    classList={{
                      'is-edited': pair().rawEdited,
                      'is-muted': pair().anyEdited && !pair().rawEdited,
                    }}
                  >
                    {props.compact ? 'R' : pair().rawExt}
                  </span>
                  <span class="filetype-sep">+</span>
                  <span
                    class="filetype-side"
                    classList={{
                      'is-edited': pair().jpgEdited,
                      'is-muted': !pair().jpgEdited,
                    }}
                  >
                    J
                  </span>
                </span>
              </Show>
            );
          })()}
        </Show>
        <Show when={props.asset.kind === 'video'}>
          <span class="video-badge" aria-label="视频片段">
            <Icon name="player-play" size={11} />
            <span>{props.asset.metadata?.Duration || props.asset.extension.toUpperCase()}</span>
          </span>
        </Show>
        <Show when={props.asset.color_label && props.asset.color_label !== 'none'}>
          <span class="tile-color-dot" data-color={props.asset.color_label} aria-hidden="true" />
        </Show>
        <Show when={props.tile}>
          <Show when={props.asset.flag === 'pick' || props.asset.flag === 'reject'}>
            <span class={`tile-flag ${props.asset.flag}`} aria-hidden="true">
              <Icon name={props.asset.flag === 'pick' ? 'flag-check' : 'flag-x'} size={13} />
            </span>
          </Show>
          <span class="tile-meta" aria-hidden="true">
            <span>{props.asset.filename}</span>
            <Show when={describePairBadge(props.asset).isPair}>
              {(() => {
                const pair = () => describePairBadge(props.asset);
                return (
                  <span class="tile-pair-tag">
                    <span
                      class="filetype-side"
                      classList={{
                        'is-edited': pair().rawEdited,
                        'is-muted': pair().anyEdited && !pair().rawEdited,
                      }}
                    >
                      {pair().rawExt}
                    </span>
                    <span class="filetype-sep">+</span>
                    <span
                      class="filetype-side"
                      classList={{
                        'is-edited': pair().jpgEdited,
                        'is-muted': !pair().jpgEdited,
                      }}
                    >
                      J
                    </span>
                  </span>
                );
              })()}
            </Show>
            <span class="tile-stars">{'★'.repeat(props.asset.rating)}</span>
          </span>
        </Show>
        <Show when={props.asset.has_edits || props.asset.crop || describePairBadge(props.asset).anyEdited}>
          <span
            class="crop-badge is-recipe"
            title={hasNonCropEdits(props.asset.edit) ? '已编辑调色/裁剪' : '含无损编辑/裁剪配方'}
            data-testid="edited-badge"
          >
            <Icon
              name={hasNonCropEdits(props.asset.edit) || describePairBadge(props.asset).anyEdited ? 'adjustments-horizontal' : 'crop'}
              size={props.compact ? 11 : 13}
            />
          </span>
        </Show>
      </div>
      <Show when={!props.compact && !props.tile}>
        <div class="thumbnail-caption">
          <span>{props.asset.filename}</span>
          <small>
            <Show when={props.asset.flag === 'pick'}>
              <span class="thumbnail-flag pick" aria-hidden="true">
                <Icon name="flag-check" size={11} />
                留用
              </span>
            </Show>
            <Show when={props.asset.flag === 'reject'}>
              <span class="thumbnail-flag reject" aria-hidden="true">
                <Icon name="flag-x" size={11} />
                淘汰
              </span>
            </Show>
            {props.asset.rating ? '★'.repeat(props.asset.rating) : '·'}
          </small>
        </div>
      </Show>
    </button>
  );
}

export interface PhotoViewportState {
  zoom: number;
  fitScale: number;
  /** Displayed image pixel scale relative to native source (fitScale * zoom). */
  actualScale: number;
  /** Normalized visible rectangle [0..1] over the image for the Navigator minimap. */
  rect: { x: number; y: number; width: number; height: number };
  /** True when the image overflows the stage and can be panned. */
  pannable: boolean;
}

export interface PhotoViewportController {
  fit: () => void;
  setActualScale: (scale: number) => void;
  panToNormalizedCenter: (nx: number, ny: number) => void;
}

export default function PhotoView(props: {
  asset: Asset;
  cropMode: boolean;
  crop: Crop;
  setCrop: (crop: Crop) => void;
  onPrevious: () => void;
  onNext: () => void;
  hasPrevious: boolean;
  hasNext: boolean;
  focusEnabled?: boolean;
  focusRegions?: FocusRegion[];
  /** Each change toggles between fit-to-window and native 1:1. */
  zoomToggle?: number;
  /** Fill the window edge to edge (standalone viewer); chrome floats over the photo. */
  fill?: boolean;
  preferRaw?: boolean;
  rawUnavailable?: boolean;
  rawFallback?: boolean;
  onRawFallback?: (assetId: string) => void;
  superResScale?: 1 | 2 | 4;
  superResReadyTick?: number;
  onSuperResCacheMiss?: (scale: 2 | 4) => void;
  onTogglePreferRaw?: () => void;
  clippingEnabled?: boolean;
  onToggleClipping?: () => void;
  cropAspect?: number | null;
  editActive?: boolean;
  editRecipe?: EditRecipe | null;
  cropOverlay?: CropOverlayKind;
  straightenActive?: boolean;
  eyedropperActive?: boolean;
  showBefore?: boolean;
  splitBeforeAfter?: boolean;
  thresholdMode?: ThresholdMode;
  selectedMask?: MaskLayer | null;
  maskOverlayId?: string | null;
  onChangeMaskLayer?: (next: MaskLayer, commit: boolean) => void;
  onChangeAngle?: (angle: number, nextCrop: Crop) => void;
  onFinishStraighten?: () => void;
  onSampleWb?: (temp: number, tint: number) => void;
  onLiveHistogram?: (hist: LiveHistogram | null) => void;
  onViewportChange?: (state: PhotoViewportState) => void;
  onRegisterViewportController?: (ctrl: PhotoViewportController) => void;
  onPreviewStateChange?: (state: {
    key: string;
    loading: boolean;
    failed: boolean;
    mapping?: Preview['coordinate_mapping'];
    asset?: Asset;
    source?: string;
  }) => void;
}) {
  interface DisplayedFrame {
    requestKey: string;
    asset: Asset;
    cropMode: boolean;
    data: Preview;
    image: HTMLImageElement;
  }

  let stage!: HTMLDivElement;
  let wrap!: HTMLDivElement;
  const [editCanvasEl, setEditCanvasEl] = createSignal<HTMLCanvasElement | null>(null);
  let engine: EditWebglEngine | null = null;
  let engineCanvas: HTMLCanvasElement | null = null;
  const [engineRev, setEngineRev] = createSignal(0);
  let histTimer: ReturnType<typeof setTimeout> | undefined;
  const [splitPos, setSplitPos] = createSignal(0.5);
  const [splitAxis, setSplitAxis] = createSignal<'vertical' | 'horizontal'>('vertical');
  const [splitSwap, setSplitSwap] = createSignal(false);
  const [size, setSize] = createSignal({ width: 1, height: 1 });
  const [zoom, setZoom] = createSignal(1);
  const [pan, setPan] = createSignal({ x: 0, y: 0 });
  const [dragging, setDragging] = createSignal(false);
  const [fetching, setFetching] = createSignal(false);
  const [fetchError, setFetchError] = createSignal('');
  const [displayed, setDisplayed] = createSignal<DisplayedFrame | null>(null);
  const [pendingLoading, setPendingLoading] = createSignal(true);
  const [pastHold, setPastHold] = createSignal(true);
  const [pastSpinnerDelay, setPastSpinnerDelay] = createSignal(false);
  const [previewError, setPreviewError] = createSignal('');
  const [reloadTick, setReloadTick] = createSignal(0);
  const [fullLayer, setFullLayer] = createSignal<{ key: string; image: HTMLImageElement } | null>(
    null,
  );
  const [fullLoading, setFullLoading] = createSignal(false);
  let disposed = false;
  let previewController: AbortController | undefined;
  let fullController: AbortController | undefined;
  let holdTimer: ReturnType<typeof setTimeout> | undefined;
  let spinnerTimer: ReturnType<typeof setTimeout> | undefined;
  const clearTimers = () => {
    clearTimeout(holdTimer);
    clearTimeout(spinnerTimer);
    holdTimer = undefined;
    spinnerTimer = undefined;
  };
  onCleanup(() => {
    disposed = true;
    clearTimers();
    clearTimeout(histTimer);
    engine?.dispose();
    engine = null;
    previewController?.abort();
    fullController?.abort();
  });
  let drag: { x: number; y: number; px: number; py: number; crop: boolean } | undefined;
  const wantUncroppedBase = () => props.cropMode || !!props.editActive;
  const activeSuperResScale = (): 1 | 2 | 4 =>
    props.editActive && (props.superResScale === 2 || props.superResScale === 4)
      ? props.superResScale
      : 1;
  const effectivePreferRaw = () =>
    resolveEffectivePreferRaw(props.asset, {
      editActive: props.editActive,
      cropMode: props.cropMode,
      preferRaw: props.preferRaw,
      rawFallback: props.rawFallback,
      rawUnavailable: props.rawUnavailable,
    });
  const requestKey = createMemo(() =>
    imageRequestKey(props.asset, wantUncroppedBase(), effectivePreferRaw(), activeSuperResScale()),
  );
  // Keep the most recent 1× uncropped frame for this asset so holding `\` or dragging `Y` split
  // while super-resolution is active compares true 1× original vs 2×/4× super-res + edits.
  const [beforeOrigLayer, setBeforeOrigLayer] = createSignal<{
    assetId: string;
    image: HTMLImageElement;
  } | null>(null);
  let lastUploadedKey = '';
  // While p2560 decodes on a cold photo, an already decoded thumbnail can sit inside the exact
  // same locked-aspect-ratio `.photo-wrap` box instead of stretching edge-to-edge.
  const placeholder = () => (wantUncroppedBase() ? undefined : decodedThumbnail(props.asset));

  const frameCacheKey = createMemo(() => viewerFrameKey(requestKey(), props.asset));

  let prevSrReadyTick = props.superResReadyTick || 0;
  let beforeOrigController: AbortController | undefined;
  onCleanup(() => {
    beforeOrigController?.abort();
  });
  onMount(() => {
    const unsubAi = subscribeAiPacksChanged(() => {
      clearViewerFrameCache();
      setFullLayer(null);
      setReloadTick((n) => n + 1);
    });
    onCleanup(unsubAi);
  });

  createEffect(
    on(
      [requestKey, frameCacheKey, reloadTick, () => props.superResReadyTick || 0],
      ([key, fKey, _tick, srTick]) => {
        const assetSnap = props.asset;
        if (srTick !== prevSrReadyTick) {
          prevSrReadyTick = srTick;
          dropViewerFrame(fKey);
        }

        clearTimers();
        previewController?.abort();
        fullController?.abort();
        setFullLoading(false);

        const warm = getViewerFrame(fKey, assetSnap.filename);
        if (warm) {
          if (wantUncroppedBase() && activeSuperResScale() === 1) {
            setBeforeOrigLayer({ assetId: assetSnap.id, image: warm.image });
          }
          batch(() => {
            setDisplayed({
              requestKey: key,
              asset: assetSnap,
              cropMode: wantUncroppedBase(),
              data: warm.data,
              image: warm.image,
            });
            setPendingLoading(false);
            setPastHold(false);
            setPastSpinnerDelay(false);
          setPreviewError('');
        });
        props.onPreviewStateChange?.({
          key,
          loading: false,
          failed: false,
          mapping: warm.data.coordinate_mapping,
          asset: warm.data.asset,
          source: warm.data.source,
        });
        return;
      }

      const hasPreviousFrame = displayed() !== null;
      batch(() => {
        setPreviewError('');
        setPendingLoading(true);
        setPastHold(!hasPreviousFrame);
        setPastSpinnerDelay(!hasPreviousFrame && !placeholder());
      });
      props.onPreviewStateChange?.({ key, loading: true, failed: false });

      if (hasPreviousFrame) {
        holdTimer = setTimeout(() => setPastHold(true), 60);
      }
      spinnerTimer = setTimeout(() => setPastSpinnerDelay(true), 240);

      const { id, uncropped, revision, preferRaw, sr } = JSON.parse(key) as {
        id: string;
        uncropped: boolean;
        revision: number;
        preferRaw?: boolean;
        sr?: 2 | 4;
      };
      const srScale: 1 | 2 | 4 = sr === 2 || sr === 4 ? sr : 1;
      const controller = (previewController = new AbortController());
      const lane = {
        source: assetSnap.source_key ? ('remote' as const) : ('local' as const),
        priority: 'viewer' as const,
        signal: controller.signal,
      };

      void (async () => {
        try {
          // IPC carries metadata and errors (E_DOWNLOAD_REQUIRED / E_CACHE_MISS); pixels come from the protocol.
          const data = await execute<Preview>(
            'asset.preview',
            {
              id,
              tier: 'p2560',
              uncropped,
              ...(preferRaw ? { prefer_raw: true } : {}),
              ...(uncropped && srScale > 1 ? { super_res_scale: srScale } : {}),
            },
            lane,
          );
          const url = await previewUrl(
            {
              id,
              preview_revision: revision,
              source_revision: assetSnap.source_revision || 0,
            },
            data.tier || 'p2560',
            uncropped,
            !!preferRaw,
            srScale,
          );
          const image = await acquireViewerImage(url, assetSnap.filename, lane);
          if (disposed || controller.signal.aborted || requestKey() !== key) return;
          clearTimers();
          if (!uncropped && !preferRaw && srScale === 1) {
            rememberDecodedPreview(
              { id, preview_revision: revision },
              url,
              image.naturalWidth,
              image.naturalHeight,
            );
          }
          if (uncropped && srScale === 1) {
            setBeforeOrigLayer({ assetId: id, image });
          }
          rememberViewerFrame(viewerFrameKey(key, props.asset), data, image);
          batch(() => {
            setDisplayed({
              requestKey: key,
              asset: props.asset,
              cropMode: uncropped,
              data,
              image,
            });
            setPendingLoading(false);
            setPastHold(false);
            setPastSpinnerDelay(false);
            setPreviewError('');
          });
          props.onPreviewStateChange?.({
            key,
            loading: false,
            failed: false,
            mapping: data.coordinate_mapping,
            asset: data.asset,
            source: data.source,
          });
        } catch (error) {
          if (disposed || controller.signal.aborted || isQueueAbort(error) || requestKey() !== key)
            return;
          clearTimers();
          const message = errorMessage(error);
          // Safe graceful downgrade when an unsupported RAW codec (e.g. Nikon HE* / CR3) fails
          // true-RAW demosaic: switch this asset silently to embedded preview.
          if (
            preferRaw &&
            props.onRawFallback &&
            (message.includes('E_UNSUPPORTED_CODEC') ||
              message.includes('暂不支持传感器原始显影') ||
              message.includes('RAW decoding failed'))
          ) {
            props.onRawFallback(id);
            return;
          }
          if (
            props.editActive &&
            (srScale === 2 || srScale === 4) &&
            props.onSuperResCacheMiss &&
            message.includes('E_CACHE_MISS')
          ) {
            setPendingLoading(false);
            props.onPreviewStateChange?.({
              key,
              loading: false,
              failed: false,
            });
            props.onSuperResCacheMiss(srScale);
            return;
          }
          batch(() => {
            setPreviewError(message);
            setPendingLoading(false);
            setPastHold(true);
            setPastSpinnerDelay(false);
          });
          props.onPreviewStateChange?.({
            key,
            loading: false,
            failed: true,
          });
        }
      })();
    }),
  );

  createEffect(() => {
    const frame = displayed();
    if (frame?.asset.id === props.asset.id) frame.image.alt = props.asset.filename;
    const hi = fullLayer()?.image;
    if (hi) hi.alt = props.asset.filename;
  });

  async function fetchOriginal() {
    const id = props.asset.id;
    setFetching(true);
    setFetchError('');
    try {
      await execute('asset.fetch_original', { id });
      if (!disposed && id === props.asset.id) setReloadTick((n) => n + 1);
    } catch (error) {
      if (!disposed && id === props.asset.id) setFetchError(errorMessage(error));
    } finally {
      setFetching(false);
    }
  }

  function dimsFromPreview(p: Preview, asset: Asset, cropMode: boolean) {
    const m = p.coordinate_mapping;
    if (m) {
      const cw = cropMode ? 1 : m.crop.width;
      const ch = cropMode ? 1 : m.crop.height;
      return {
        width: Math.max(p.width, Math.round(m.full_width * cw)),
        height: Math.max(p.height, Math.round(m.full_height * ch)),
      };
    }
    if (!cropMode && asset.crop) return { width: p.width, height: p.height };
    return {
      width: Math.max(p.width, asset.width || p.width),
      height: Math.max(p.height, asset.height || p.height),
    };
  }

  function estimatedDimsFromAsset(asset: Asset, cropMode: boolean) {
    if (asset.width && asset.height) {
      const cw = !cropMode && asset.crop ? asset.crop.width : 1;
      const ch = !cropMode && asset.crop ? asset.crop.height : 1;
      return {
        width: Math.max(1, Math.round(asset.width * cw)),
        height: Math.max(1, Math.round(asset.height * ch)),
      };
    }
    const thumbDims = decodedThumbnailDims(asset);
    if (thumbDims) {
      const scale = Math.max(1, 2560 / Math.max(thumbDims.width, thumbDims.height));
      return {
        width: Math.max(1, Math.round(thumbDims.width * scale)),
        height: Math.max(1, Math.round(thumbDims.height * scale)),
      };
    }
    return { width: 2560, height: 1707 };
  }

  const showingCurrentFrame = createMemo(
    () => displayed()?.requestKey === requestKey() && !previewError(),
  );
  const useTargetPlaceholder = createMemo(
    () => !showingCurrentFrame() && !previewError() && pastHold() && !!placeholder(),
  );
  const holdingDisplayedFrame = createMemo(
    () => !showingCurrentFrame() && !previewError() && !useTargetPlaceholder() && !!displayed(),
  );

  // Uncropped, unrotated base image dimensions (used for full-tier upgrade & GPU clamp checks).
  const baseSourceDims = createMemo(() => {
    const frame = displayed();
    if (showingCurrentFrame() && frame) {
      return dimsFromPreview(frame.data, props.asset, wantUncroppedBase());
    }
    if (holdingDisplayedFrame() && frame) {
      return dimsFromPreview(frame.data, frame.asset, frame.cropMode);
    }
    return estimatedDimsFromAsset(props.asset, wantUncroppedBase());
  });

  const sourceDims = createMemo(() => {
    const base = baseSourceDims();
    if (props.editActive && props.editRecipe) {
      const rot = props.editRecipe.geometry.rotate_90;
      const swapped = rot === 90 || rot === 270;
      const orientW = swapped ? base.height : base.width;
      const orientH = swapped ? base.width : base.height;
      if (!props.cropMode && props.editRecipe.geometry.crop) {
        return {
          width: Math.max(1, Math.round(orientW * props.editRecipe.geometry.crop.width)),
          height: Math.max(1, Math.round(orientH * props.editRecipe.geometry.crop.height)),
        };
      }
      return { width: orientW, height: orientH };
    }
    return base;
  });

  const fitScale = createMemo(() => {
    const src = sourceDims();
    const padX = props.fill ? 0 : 48;
    const padY = props.fill ? 0 : 32;
    return Math.max(
      0.01,
      Math.min(
        Math.max(1, size().width - padX) / src.width,
        Math.max(1, size().height - padY) / src.height,
        1,
      ),
    );
  });
  const imageSize = createMemo(() => ({
    width: sourceDims().width * fitScale() * zoom(),
    height: sourceDims().height * fitScale() * zoom(),
  }));
  // Seamless background upgrade to `full` native pixel tier when zoomed past p2560,
  // including inside Darkroom Edit mode (clamped safely to GPU MAX_TEXTURE_SIZE).
  createEffect(() => {
    const key = requestKey();
    const baseDims = baseSourceDims();
    const src = sourceDims();
    const frame = displayed();
    const alreadyFull =
      !!frame &&
      frame.requestKey === key &&
      frame.data.width >= baseDims.width &&
      frame.data.height >= baseDims.height;
    const wantFull =
      !props.cropMode &&
      (!wantUncroppedBase() || !!props.editActive) &&
      showingCurrentFrame() &&
      !pendingLoading() &&
      !alreadyFull &&
      needsFullTier(
        imageSize().width,
        imageSize().height,
        window.devicePixelRatio || 1,
        src.width,
        src.height,
      );
    if (!wantFull) {
      fullController?.abort();
      setFullLoading(false);
      if (fullLayer() && fullLayer()!.key !== key) setFullLayer(null);
      return;
    }
    if (fullLayer()?.key === key) return;
    fullController?.abort();
    const controller = (fullController = new AbortController());
    const uncropped = !!props.editActive;
    const preferRaw = effectivePreferRaw();
    const srScale = activeSuperResScale();
    const maxEdgeCap =
      uncropped && srScale > 1 ? (engine ? engine.getMaxTextureSize() : 8192) : undefined;
    const revision = props.asset.preview_revision || 0;
    const lane = {
      source: props.asset.source_key ? ('remote' as const) : ('local' as const),
      priority: 'viewer' as const,
      signal: controller.signal,
    };
    setFullLoading(true);
    void (async () => {
      try {
        await execute<Preview>(
          'asset.preview',
          {
            id: props.asset.id,
            tier: 'full',
            uncropped,
            ...(preferRaw ? { prefer_raw: true } : {}),
            ...(uncropped && srScale > 1 ? { super_res_scale: srScale } : {}),
            ...(maxEdgeCap ? { max_edge: maxEdgeCap } : {}),
          },
          lane,
        );
        const url = await previewUrl(
          {
            id: props.asset.id,
            preview_revision: revision,
            source_revision: props.asset.source_revision || 0,
          },
          'full',
          uncropped,
          preferRaw,
          srScale,
          maxEdgeCap,
        );
        const image = document.createElement('img');
        image.className = 'main-photo';
        image.alt = props.asset.filename;
        image.draggable = false;
        await schedulePreview(() => loadImage(url, image), {
          ...lane,
          rejectInFlightOnAbort: true,
        });
        if (!disposed && !controller.signal.aborted && requestKey() === key) {
          setFullLayer({ key, image });
        }
      } catch (err) {
        if (
          !disposed &&
          !controller.signal.aborted &&
          props.editActive &&
          (srScale === 2 || srScale === 4) &&
          props.onSuperResCacheMiss &&
          errorMessage(err).includes('E_CACHE_MISS')
        ) {
          props.onSuperResCacheMiss(srScale);
        }
        /* Keep sharp p2560 preview on screen if full tier is cancelled or unsupported. */
      } finally {
        if (fullController === controller) setFullLoading(false);
      }
    })();
  });
  const activeImage = createMemo(() => {
    const key = requestKey();
    if (showingCurrentFrame()) {
      if (!props.cropMode && (!wantUncroppedBase() || !!props.editActive) && fullLayer()?.key === key)
        return fullLayer()!.image;
      return displayed()?.image ?? null;
    }
    if (holdingDisplayedFrame()) return displayed()?.image ?? null;
    return null;
  });

  const useWebglCanvas = createMemo(
    () => Boolean(props.editActive && showingCurrentFrame() && activeImage()),
  );

  // Upload decoded image to WebGL2 engine whenever canvas mounts or active photo changes.
  // Same-key p2560 -> full upgrades use zero-flicker atomic `upgradeSourceImage` without
  // re-drawing sampleCanvas or resetting live histogram.
  createEffect(() => {
    const active = useWebglCanvas();
    const img = activeImage();
    const key = requestKey();
    const isFullUpgrade = !props.cropMode && fullLayer()?.key === key && fullLayer()?.image === img;
    const canvas = editCanvasEl();
    if (!active || !img || !canvas) {
      if (!props.editActive && engine) {
        engine.dispose();
        engine = null;
        engineCanvas = null;
        lastUploadedKey = '';
      }
      return;
    }
    const recreated = !engine || engineCanvas !== canvas;
    if (recreated) {
      engine?.dispose();
      engine = new EditWebglEngine(canvas);
      engineCanvas = canvas;
      lastUploadedKey = '';
    }
    const canHotUpgrade = !recreated && isFullUpgrade && lastUploadedKey === key;
    try {
      if (canHotUpgrade) {
        engine!.upgradeSourceImage(img);
      } else {
        engine!.setImage(img);
        lastUploadedKey = key;
        setEngineRev((n) => n + 1);
      }
    } catch {
      // Defensive fallback if an image arrived without CORS (e.g. legacy cache entry).
      const src = img.currentSrc || img.src;
      if (!src) return;
      const corsImg = new Image();
      corsImg.crossOrigin = 'anonymous';
      corsImg.src = src;
      void corsImg.decode().then(
        () => {
          if (!disposed && engine && activeImage() === img) {
            if (canHotUpgrade) {
              engine.upgradeSourceImage(corsImg);
            } else {
              engine.setImage(corsImg);
              lastUploadedKey = key;
              setEngineRev((n) => n + 1);
            }
          }
        },
        () => undefined,
      );
    }
  });

  // When entering Darkroom on a photo that already has super_res > 1 (or after cache eviction),
  // silently load a 1× uncropped p2560 reference frame so `\` / `Y` compare always compares real 1× vs 2×/4×.
  createEffect(() => {
    const sr = activeSuperResScale();
    const assetSnap = props.asset;
    const preferRaw = effectivePreferRaw();
    if (!props.editActive || sr <= 1 || beforeOrigLayer()?.assetId === assetSnap.id) {
      beforeOrigController?.abort();
      return;
    }
    beforeOrigController?.abort();
    const controller = (beforeOrigController = new AbortController());
    const id = assetSnap.id;
    const revision = assetSnap.preview_revision || 0;
    const lane = {
      source: assetSnap.source_key ? ('remote' as const) : ('local' as const),
      priority: 'viewer' as const,
      signal: controller.signal,
    };
    void (async () => {
      try {
        await execute<Preview>(
          'asset.preview',
          {
            id,
            tier: 'p2560',
            uncropped: true,
            ...(preferRaw ? { prefer_raw: true } : {}),
          },
          lane,
        );
        const url = await previewUrl(
          {
            id,
            preview_revision: revision,
            source_revision: assetSnap.source_revision || 0,
          },
          'p2560',
          true,
          preferRaw,
          1,
        );
        const image = await acquireViewerImage(url, assetSnap.filename, lane);
        if (!disposed && !controller.signal.aborted && props.asset.id === id) {
          setBeforeOrigLayer({ assetId: id, image });
        }
      } catch {
        /* Optional 1× reference fetch is best-effort. */
      }
    })();
  });

  // Sync optional 1× original comparison texture for `\` and `Y` split compare when super-res is active.
  createEffect(() => {
    engineRev();
    if (!useWebglCanvas() || !engine) return;
    const sr = activeSuperResScale();
    const orig = beforeOrigLayer();
    if (sr > 1 && orig && orig.assetId === props.asset.id) {
      engine.setBeforeImage(orig.image);
    } else {
      engine.setBeforeImage(null);
    }
  });

  // Re-render WebGL2 canvas at 60fps whenever engine/image, recipe, view flags, or display size change.
  createEffect(() => {
    engineRev();
    const active = useWebglCanvas();
    const img = activeImage();
    const canvas = editCanvasEl();
    const recipe = props.editRecipe ?? defaultRecipe();
    const dim = imageSize();
    const cropPrev = props.cropMode;
    const showOrig = Boolean(props.showBefore);
    const split = props.splitBeforeAfter && !props.cropMode ? splitPos() : null;
    const axis = splitAxis();
    const swap = splitSwap();
    const clip = Boolean(props.clippingEnabled);
    const thresh = props.thresholdMode ?? 'none';
    const maskOverlayId = props.cropMode ? null : (props.maskOverlayId ?? null);
    if (!active || !img || !canvas || !engine) return;
    engine.render(
      {
        recipe,
        cropPreviewMode: cropPrev,
        showOriginal: showOrig,
        splitPosition: split,
        splitAxis: axis,
        splitSwap: swap,
        clippingWarning: clip,
        thresholdMode: thresh,
        maskOverlayId,
      },
      dim.width,
      dim.height,
    );
  });

  // Compute the live histogram from the offscreen display-agnostic FBO.
  // Intentionally decoupled from viewport zoom, pan, window size, split compare, showBefore (`\`),
  // clipping overlay (`J`), threshold masks (`Alt`), and crop preview mode.
  createEffect(() => {
    engineRev();
    const active = useWebglCanvas();
    const recipe = props.editRecipe ?? defaultRecipe();
    const onHist = props.onLiveHistogram;
    clearTimeout(histTimer);
    if (!active || !engine || !onHist) return;
    histTimer = setTimeout(() => {
      if (!disposed && engine) {
        onHist(engine.computeLiveHistogram(recipe));
      }
    }, 60);
  });
  function clampPan(nextPan: { x: number; y: number }, forZoom = zoom()) {
    const stageW = size().width;
    const stageH = size().height;
    const imgW = sourceDims().width * fitScale() * forZoom;
    const imgH = sourceDims().height * fitScale() * forZoom;
    const marginX = imgW > stageW ? Math.min(36, stageW * 0.06) : 0;
    const marginY = imgH > stageH ? Math.min(36, stageH * 0.06) : 0;
    const maxX = Math.max(0, (imgW - stageW) / 2 + marginX);
    const maxY = Math.max(0, (imgH - stageH) / 2 + marginY);
    return {
      x: Math.max(-maxX, Math.min(maxX, nextPan.x)),
      y: Math.max(-maxY, Math.min(maxY, nextPan.y)),
    };
  }
  function fit() {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }
  /** Zooms so the image point under the cursor stays under it. */
  function zoomAt(next: number, clientX?: number, clientY?: number) {
    const minZ = 0.2;
    const maxZ = 8 / fitScale();
    const target = Math.min(maxZ, Math.max(minZ, next));
    const curZoom = zoom();
    if (Math.abs(target - curZoom) < 1e-6) return;
    const factor = target / curZoom;
    const rect = stage.getBoundingClientRect();
    const cx = clientX === undefined ? 0 : clientX - (rect.left + rect.width / 2);
    const cy = clientY === undefined ? 0 : clientY - (rect.top + rect.height / 2);
    const current = pan();
    setZoom(target);
    const nextPan = {
      x: cx - (cx - current.x) * factor,
      y: cy - (cy - current.y) * factor,
    };
    setPan(clampPan(nextPan, target));
  }
  /** Idempotent snap to 100 % native pixels (used by the 1:1 segmented button). */
  function setActual(clientX?: number, clientY?: number) {
    if (props.cropMode) return;
    zoomAt(1 / fitScale(), clientX, clientY);
  }
  /** Fit ⇄ 100 %, centred on the cursor when there is one (Z shortcut & double-click). */
  function toggleActual(clientX?: number, clientY?: number) {
    if (props.cropMode) return;
    if (Math.abs(zoom() - 1) < 0.001) zoomAt(1 / fitScale(), clientX, clientY);
    else fit();
  }
  const isFitZoom = createMemo(() => Math.abs(zoom() - 1) < 0.02);
  const isActualZoom = createMemo(
    () => !isFitZoom() && Math.abs(fitScale() * zoom() - 1) < 0.02,
  );
  const isSmallImage = createMemo(() => fitScale() >= 0.995);
  const displayZoomPercent = createMemo(() => Math.round(fitScale() * zoom() * 100));
  const isFullLayerReady = createMemo(() => fullLayer()?.key === requestKey());
  const isRemoteUnpinnedRaw = createMemo(
    () => props.asset.kind === 'raw' && Boolean(props.asset.source_key && !props.asset.cache_pinned),
  );
  const isRawUnavailableOrFallback = createMemo(
    () => props.asset.kind === 'raw' && Boolean(props.rawUnavailable || props.rawFallback),
  );
  const hasRightStatusSlot = createMemo(
    () =>
      !props.cropMode &&
      ((props.editActive && showingCurrentFrame()) || (!props.editActive && props.asset.kind === 'raw')),
  );
  createEffect(() => {
    const stageW = Math.max(1, size().width);
    const stageH = Math.max(1, size().height);
    const imgW = Math.max(1, imageSize().width);
    const imgH = Math.max(1, imageSize().height);
    const curPan = pan();
    const clamped = clampPan(curPan, zoom());
    if (Math.abs(clamped.x - curPan.x) > 0.5 || Math.abs(clamped.y - curPan.y) > 0.5) {
      setPan(clamped);
    }
    if (props.onViewportChange) {
      const visW = Math.min(1, stageW / imgW);
      const visH = Math.min(1, stageH / imgH);
      const centerX = 0.5 - clamped.x / imgW;
      const centerY = 0.5 - clamped.y / imgH;
      const rx = Math.max(0, Math.min(1 - visW, centerX - visW / 2));
      const ry = Math.max(0, Math.min(1 - visH, centerY - visH / 2));
      props.onViewportChange({
        zoom: zoom(),
        fitScale: fitScale(),
        actualScale: fitScale() * zoom(),
        rect: { x: rx, y: ry, width: visW, height: visH },
        pannable: imgW > stageW + 1 || imgH > stageH + 1,
      });
    }
  });
  onMount(() => {
    props.onRegisterViewportController?.({
      fit,
      setActualScale: (scale: number) => {
        if (props.cropMode) return;
        zoomAt(scale / fitScale());
      },
      panToNormalizedCenter: (nx: number, ny: number) => {
        const imgW = imageSize().width;
        const imgH = imageSize().height;
        const targetPan = {
          x: (0.5 - nx) * imgW,
          y: (0.5 - ny) * imgH,
        };
        setPan(clampPan(targetPan, zoom()));
      },
    });
  });
  const activeVisualAssetId = createMemo(() =>
    holdingDisplayedFrame() ? displayed()?.asset.id : props.asset.id,
  );
  createEffect(() => {
    activeVisualAssetId();
    fit();
  });
  createEffect(() => {
    if (props.cropMode) fit();
  });
  createEffect(
    on(
      () => props.zoomToggle,
      () => toggleActual(),
      { defer: true },
    ),
  );
  onMount(() => {
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0].contentRect;
      setSize({ width: rect.width, height: rect.height });
    });
    observer.observe(stage);
    onCleanup(() => observer.disconnect());
  });
  const point = (event: PointerEvent) => {
    const rect = wrap.getBoundingClientRect();
    return {
      x: (event.clientX - rect.left) / rect.width,
      y: (event.clientY - rect.top) / rect.height,
    };
  };
  function pointerDown(event: PointerEvent) {
    if (event.button !== 0 || !showingCurrentFrame()) return;
    if ((event.target as HTMLElement).closest('button')) return;
    if (props.eyedropperActive && engine && wrap) {
      const p = point(event);
      if (p.x >= 0 && p.x <= 1 && p.y >= 0 && p.y <= 1) {
        const rgb = engine.sampleSourceRgb(
          p.x,
          p.y,
          props.editRecipe ?? undefined,
          Boolean(props.cropMode),
        );
        if (rgb) {
          const { temp, tint } = wbFromSampledRgb(rgb[0], rgb[1], rgb[2]);
          props.onSampleWb?.(temp, tint);
        }
      }
      event.preventDefault();
      return;
    }
    if (props.cropMode) {
      // CropCanvas handles all 8-handle drags, pan, outside-rotate, and straighten lines directly.
      return;
    } else drag = { x: event.clientX, y: event.clientY, px: pan().x, py: pan().y, crop: false };
    stage.setPointerCapture(event.pointerId);
    setDragging(true);
    event.preventDefault();
  }
  function pointerMove(event: PointerEvent) {
    if (!drag) return;
    if (drag.crop)
      props.setCrop(
        cropFromPointsWithAspect(
          drag,
          point(event),
          props.cropAspect ?? null,
          sourceDims().width,
          sourceDims().height,
        ),
      );
    else
      setPan(
        clampPan({
          x: drag.px + event.clientX - drag.x,
          y: drag.py + event.clientY - drag.y,
        }),
      );
  }
  function pointerUp() {
    drag = undefined;
    setDragging(false);
  }
  function beginSplitDrag(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = wrap.getBoundingClientRect();
    const axis = splitAxis();
    const update = (e: PointerEvent) => {
      const next =
        axis === 'horizontal'
          ? Math.max(0.02, Math.min(0.98, (e.clientY - rect.top) / Math.max(1, rect.height)))
          : Math.max(0.02, Math.min(0.98, (e.clientX - rect.left) / Math.max(1, rect.width)));
      setSplitPos(next);
    };
    const onMove = (e: PointerEvent) => update(e);
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }
  const hasStageFrame = () =>
    !previewError() && (showingCurrentFrame() || holdingDisplayedFrame() || useTargetPlaceholder());

  return (
    <div class="viewer">
      <div
        class={`photo-stage ${props.cropMode ? 'cropping' : ''} ${props.eyedropperActive ? 'eyedropper' : ''} ${dragging() ? 'dragging' : ''}`}
        ref={stage}
        onPointerDown={pointerDown}
        onPointerMove={pointerMove}
        onPointerUp={pointerUp}
        onPointerCancel={pointerUp}
        onWheel={(event) => {
          if (props.cropMode) return;
          event.preventDefault();
          // Trackpad pinches arrive as small ctrl-wheel deltas; mouse wheels as large steps.
          const step = event.ctrlKey
            ? Math.exp(-event.deltaY / 100)
            : event.deltaY < 0
              ? 1.12
              : 1 / 1.12;
          zoomAt(zoom() * step, event.clientX, event.clientY);
        }}
        onDblClick={(event) => {
          if ((event.target as HTMLElement).closest('button')) return;
          toggleActual(event.clientX, event.clientY);
        }}
      >
        <Show when={previewError() && !pendingLoading()}>
          <div class="viewer-message error" role="status">
            <Icon name="photo" size={36} />
            <strong>暂时无法预览</strong>
            <p>{previewError()}</p>
            <Show when={previewError().includes('E_DOWNLOAD_REQUIRED')}>
              <button class="button primary" disabled={fetching()} onClick={fetchOriginal}>
                {fetching() ? '正在下载…' : '下载原图并预览'}
              </button>
              <Show when={fetchError()}>
                <p role="alert">{fetchError()}</p>
              </Show>
            </Show>
          </div>
        </Show>
        <Show when={hasStageFrame()}>
          <div
            ref={wrap}
            class="photo-wrap"
            classList={{ 'holding-previous': holdingDisplayedFrame() && pastSpinnerDelay() }}
            style={{
              width: `${imageSize().width}px`,
              height: `${imageSize().height}px`,
              transform: `translate(${pan().x}px, ${pan().y}px)`,
            }}
          >
            <Show
              when={!useTargetPlaceholder()}
              fallback={
                <img
                  class="photo-placeholder"
                  src={placeholder()!}
                  crossOrigin={previewCrossOrigin(placeholder()!)}
                  alt=""
                  aria-hidden="true"
                />
              }
            >
              <Show when={useWebglCanvas()} fallback={activeImage()}>
                <canvas
                  ref={(el) => {
                    setEditCanvasEl(el);
                  }}
                  class="main-photo edit-webgl-canvas"
                  data-testid="edit-webgl-canvas"
                  aria-label={props.asset.filename}
                />
              </Show>
            </Show>
            <ClippingOverlay
              image={showingCurrentFrame() ? activeImage() : null}
              enabled={
                !!props.clippingEnabled &&
                !props.cropMode &&
                !useWebglCanvas() &&
                showingCurrentFrame()
              }
            />
            <Show when={props.splitBeforeAfter && useWebglCanvas() && !props.cropMode && !props.showBefore}>
              <div
                class={`edit-split-handle ${splitAxis() === 'horizontal' ? 'is-horizontal' : 'is-vertical'}`}
                style={
                  splitAxis() === 'horizontal'
                    ? { top: `${splitPos() * 100}%` }
                    : { left: `${splitPos() * 100}%` }
                }
                data-testid="edit-split-handle"
                title="拖动分割线对比（双击切换横/竖分割）"
                onPointerDown={beginSplitDrag}
                onDblClick={(e) => {
                  e.stopPropagation();
                  setSplitAxis((a) => (a === 'vertical' ? 'horizontal' : 'vertical'));
                }}
              >
                <span class="edit-split-knob" aria-hidden="true">
                  <Icon name={splitAxis() === 'horizontal' ? 'arrows-sort' : 'grip-vertical'} size={13} />
                </span>
                <span class="edit-split-badge first">
                  {splitSwap()
                    ? activeSuperResScale() > 1
                      ? `编辑后 · ${activeSuperResScale()}×`
                      : '编辑后'
                    : '原图'}
                </span>
                <span class="edit-split-badge second">
                  {splitSwap()
                    ? '原图'
                    : activeSuperResScale() > 1
                      ? `编辑后 · ${activeSuperResScale()}×`
                      : '编辑后'}
                </span>
              </div>
            </Show>
            <Show when={props.showBefore && useWebglCanvas()}>
              <div class="crop-angle-pill" data-testid="before-badge">
                {activeSuperResScale() > 1 && beforeOrigLayer()?.assetId === props.asset.id
                  ? '原图预览（未超分 · 松开 \\ 返回）'
                  : '原图预览（松开 \\ 返回）'}
              </div>
            </Show>
            <Show when={props.cropMode && showingCurrentFrame()}>
              <CropCanvas
                crop={props.crop}
                angle={props.editRecipe?.geometry.angle ?? 0}
                imageAspect={sourceDims().width / Math.max(1, sourceDims().height)}
                targetAspect={props.cropAspect ?? null}
                overlay={props.cropOverlay ?? 'thirds'}
                straightenActive={Boolean(props.straightenActive)}
                onChangeCrop={props.setCrop}
                onChangeAngle={(angle, nextCrop) => props.onChangeAngle?.(angle, nextCrop)}
                onFinishStraighten={props.onFinishStraighten}
              />
            </Show>
            <Show
              when={
                props.editActive &&
                !props.cropMode &&
                showingCurrentFrame() &&
                !props.showBefore &&
                props.selectedMask
              }
            >
              {(mask) => (
                <MaskCanvas
                  mask={mask()}
                  crop={props.editRecipe?.geometry.crop}
                  imageAspect={sourceDims().width / Math.max(1, sourceDims().height)}
                  onChangeMask={(next, commit) => props.onChangeMaskLayer?.(next, commit)}
                />
              )}
            </Show>
            <Show
              when={
                props.focusEnabled &&
                !props.cropMode &&
                showingCurrentFrame() &&
                !pendingLoading() &&
                props.focusRegions?.length
              }
            >
              <div
                class="focus-overlay"
                role="img"
                aria-label={`相机记录的 ${props.focusRegions!.length} 处对焦区域`}
              >
                <For each={props.focusRegions}>
                  {(region) => (
                    <div
                      class={`focus-region ${region.kind}`}
                      style={{
                        left: `${region.x * 100}%`,
                        top: `${region.y * 100}%`,
                        width: `${region.width * 100}%`,
                        height: `${region.height * 100}%`,
                      }}
                    />
                  )}
                </For>
              </div>
            </Show>
          </div>
          <Show when={pendingLoading() && pastSpinnerDelay()}>
            <Show
              when={props.editActive && effectivePreferRaw()}
              fallback={
                <div class="viewer-message over-placeholder" role="status" aria-live="polite">
                  <span class="spinner" />
                  正在解析影像…
                </div>
              }
            >
              <div class="viewer-raw-decode-pill" role="status" aria-live="polite">
                <span class="spinner small" />
                <span>正在解码 RAW 原片…</span>
              </div>
            </Show>
          </Show>
        </Show>
        <Show when={!previewError() && !hasStageFrame()}>
          <div class="viewer-message" role="status" aria-live="polite">
            <span class="spinner" />
            正在解析影像…
          </div>
        </Show>
        <Show when={props.splitBeforeAfter && useWebglCanvas() && !props.cropMode && !props.showBefore}>
          <div
            class="edit-split-bar"
            role="toolbar"
            aria-label="前后对比设置"
            data-testid="edit-split-bar"
            onPointerDown={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              class="edit-split-bar-btn"
              classList={{ active: splitAxis() === 'vertical' }}
              aria-pressed={splitAxis() === 'vertical'}
              onClick={() => setSplitAxis('vertical')}
            >
              竖分
            </button>
            <button
              type="button"
              class="edit-split-bar-btn"
              classList={{ active: splitAxis() === 'horizontal' }}
              aria-pressed={splitAxis() === 'horizontal'}
              onClick={() => setSplitAxis('horizontal')}
            >
              横分
            </button>
            <span class="edit-split-bar-sep" aria-hidden="true" />
            <button
              type="button"
              class="edit-split-bar-btn"
              classList={{ active: splitSwap() }}
              aria-pressed={splitSwap()}
              title="交换两侧原图与编辑后画面"
              onClick={() => setSplitSwap((v) => !v)}
            >
              <Icon name="arrows-sort" size={12} />
              <span>交换</span>
            </button>
          </div>
        </Show>
        <Show when={!props.cropMode}>
          <button
            class="viewer-nav previous icon-button"
            disabled={!props.hasPrevious}
            onClick={props.onPrevious}
            aria-label="上一张（←）"
          >
            <Icon name="left" size={22} />
          </button>
          <button
            class="viewer-nav next icon-button"
            disabled={!props.hasNext}
            onClick={props.onNext}
            aria-label="下一张（→）"
          >
            <Icon name="right" size={22} />
          </button>
        </Show>
      </div>
      <div class="viewer-controls">
        <div class="zoom-controls">
          <div class="zoom-seg" role="group" aria-label="缩放预设">
            <button
              type="button"
              class="zoom-seg-fit"
              aria-pressed={isFitZoom()}
              aria-label="适合窗口"
              data-testid="zoom-fit-btn"
              data-tooltip={
                isFitZoom()
                  ? isSmallImage()
                    ? '适合窗口 · 当前（100%）\n原图已按 1:1 完整显示'
                    : '适合窗口 · 当前\n滚轮缩放，放大后拖动平移'
                  : '适合窗口\n完整显示画面（滚轮缩放，拖动平移）'
              }
              data-tip-side="top"
              onClick={fit}
            >
              适合
            </button>
            <button
              type="button"
              class="zoom-seg-actual"
              classList={{ 'is-loading': fullLoading() && !hasRightStatusSlot() }}
              aria-pressed={isActualZoom()}
              aria-busy={fullLoading() || undefined}
              aria-keyshortcuts="Z"
              aria-label={fullLoading() ? '原生像素 1:1，正在升级全尺寸' : '原生像素 1:1'}
              data-testid="zoom-actual-btn"
              data-tooltip={
                fullLoading()
                  ? '原生像素 1:1 · 升级全尺寸中…\n当前暂以 2560px 高清预览显示'
                  : isActualZoom()
                    ? isFullLayerReady()
                      ? `原生像素 1:1 · 已就绪\n全尺寸原生像素（${sourceDims().width} × ${sourceDims().height}）`
                      : `原生像素 1:1 · 当前\n${sourceDims().width} × ${sourceDims().height}`
                    : isSmallImage() && isFitZoom()
                      ? '原生像素 1:1\n当前画面已按 100% 原生像素显示'
                      : '原生像素 1:1 查焦\n自动升级全尺寸高清预览'
              }
              data-kbd="Z"
              data-tip-side="top"
              onClick={() => setActual()}
              disabled={props.cropMode}
            >
              1:1
            </button>
          </div>
          <span class="divider" aria-hidden="true" />
          <div class="zoom-stepper">
            <button
              type="button"
              class="zoom-step-btn"
              onClick={() => zoomAt(zoom() / 1.25)}
              disabled={props.cropMode}
              aria-label="缩小"
              data-tooltip="缩小"
              data-tip-side="top"
            >
              <Icon name="minus" size={14} />
            </button>
            <span
              class="zoom-percent"
              aria-label={`当前缩放比例 ${displayZoomPercent()}%`}
            >
              {displayZoomPercent()}%
            </span>
            <button
              type="button"
              class="zoom-step-btn"
              onClick={() => zoomAt(zoom() * 1.25)}
              disabled={props.cropMode}
              aria-label="放大"
              data-tooltip="放大"
              data-tip-side="top"
            >
              <Icon name="plus" size={14} />
            </button>
          </div>
          <Show
            when={
              !props.cropMode &&
              (props.onToggleClipping || (!props.editActive && props.asset.kind === 'raw'))
            }
          >
            <span class="divider" aria-hidden="true" />
            <Show when={props.onToggleClipping}>
              <button
                type="button"
                class="zoom-icon-toggle zoom-clip-toggle"
                aria-pressed={!!props.clippingEnabled}
                aria-keyshortcuts="J"
                aria-label={
                  props.clippingEnabled ? '关闭高光与暗部溢出警告' : '开启高光与暗部溢出警告'
                }
                data-testid="zoom-clip-toggle"
                data-tooltip={
                  props.clippingEnabled
                    ? '溢出警告 · 已开启\n红色为高光过曝，蓝色为暗部死黑'
                    : '溢出警告 · 已关闭\n开启后红显过曝高光，蓝显死黑暗部'
                }
                data-kbd="J"
                data-tip-side="top"
                data-tip-align={!hasRightStatusSlot() ? 'end' : undefined}
                onClick={props.onToggleClipping}
              >
                <ClippingIcon />
              </button>
            </Show>
            <Show when={!props.editActive && props.asset.kind === 'raw'}>
              <Show
                when={
                  !isRemoteUnpinnedRaw() &&
                  !isRawUnavailableOrFallback() &&
                  props.onTogglePreferRaw
                }
                fallback={
                  <>
                    <Show when={props.onToggleClipping}>
                      <span class="divider" aria-hidden="true" />
                    </Show>
                    <span
                      class="zoom-base-indicator"
                      classList={{ 'is-fallback': isRawUnavailableOrFallback() && !isRemoteUnpinnedRaw() }}
                      tabIndex={0}
                      role="status"
                      data-testid="zoom-raw-status"
                      aria-label={
                        isRemoteUnpinnedRaw()
                          ? '远端机内快览，未下载本地原片'
                          : '机内快览，当前解码器暂不支持此 RAW 格式'
                      }
                      data-tooltip={
                        isRemoteUnpinnedRaw()
                          ? '远端机内快览 · 只读\n未下载本地原片，下载缓存后可切换 RAW 原片'
                          : '机内快览 · RAW 解码暂不可用\n当前解码器暂不支持此格式原始显影'
                      }
                      data-tip-side="top"
                      data-tip-align="end"
                    >
                      <Show
                        when={!fullLoading()}
                        fallback={<span class="spinner small" aria-hidden="true" />}
                      >
                        <Icon
                          name={isRemoteUnpinnedRaw() ? 'cloud' : 'alert-circle'}
                          size={14}
                        />
                      </Show>
                    </span>
                  </>
                }
              >
                <button
                  type="button"
                  class="zoom-icon-toggle zoom-raw-toggle"
                  aria-pressed={!!props.preferRaw}
                  aria-keyshortcuts="Shift+R"
                  aria-label={
                    props.preferRaw
                      ? '当前为 RAW 原片，点击切回机内快览'
                      : '当前为机内快览，点击切换至 RAW 原片'
                  }
                  data-testid="zoom-raw-toggle"
                  data-tooltip={
                    props.preferRaw
                      ? 'RAW 原片 · 点击切回机内快览\n传感器原始显影，还原完整宽容度'
                      : '机内快览 · 点击切换 RAW 原片\n使用相机内嵌预览，切图零等待'
                  }
                  data-kbd="Shift+R"
                  data-tip-side="top"
                  data-tip-align="end"
                  onClick={props.onTogglePreferRaw}
                >
                  <Show
                    when={!fullLoading()}
                    fallback={<span class="spinner small" aria-hidden="true" />}
                  >
                    <Icon name={props.preferRaw ? 'aperture' : 'camera'} size={14} />
                  </Show>
                </button>
              </Show>
            </Show>
          </Show>
          <Show when={props.editActive && !props.cropMode && showingCurrentFrame()}>
            {(() => {
              const badge = createMemo(() => {
                engineRev();
                const sr = activeSuperResScale();
                const isRaw = props.asset.kind === 'raw';
                const isRemoteUnpinned = Boolean(props.asset.source_key && !props.asset.cache_pinned);
                const frame = displayed();
                const baseDims = baseSourceDims();
                const src = sourceDims();
                const decodedSrc = frame?.data.source;
                const isFallbackEmbedded =
                  isRaw && (props.rawFallback || decodedSrc === 'embedded_jpeg' || !effectivePreferRaw());
                const isFullLoaded =
                  fullLayer()?.key === requestKey() ||
                  (!!frame &&
                    frame.data.width >= baseDims.width &&
                    frame.data.height >= baseDims.height);
                const glMax = engine ? engine.getMaxTextureSize() : 8192;
                const gpuClamped = sr > 1 && Math.max(baseDims.width, baseDims.height) > glMax;
                if (sr > 1) {
                  const tooltip = fullLoading()
                    ? `正在加载 ${sr}× 超分底图（${baseDims.width} × ${baseDims.height}）…\n可继续调色，加载完成后自动切换`
                    : gpuClamped
                      ? `${sr}× 无损超分 · 导出 ${baseDims.width} × ${baseDims.height}\n预览受显卡纹理上限（${glMax}px）限制，导出保留完整尺寸`
                      : `${sr}× 无损超分 · ${src.width} × ${src.height}\n已复用本地缓存，导出按超分尺寸输出`;
                  return {
                    icon: 'sparkles' as const,
                    tooltip,
                    tone: 'super-res' as const,
                    loading: fullLoading(),
                  };
                }
                if (isRaw) {
                  if (isFallbackEmbedded) {
                    if (isRemoteUnpinned) {
                      return {
                        icon: 'cloud' as const,
                        tooltip: `远端机内快览 · ${baseDims.width} × ${baseDims.height}\n未下载本地原片，调色即时响应；导出时按需读取原片`,
                        tone: 'neutral' as const,
                        loading: fullLoading(),
                      };
                    }
                    return {
                      icon: 'alert-circle' as const,
                      tooltip: `机内快览 · RAW 解码暂不可用（${baseDims.width} × ${baseDims.height}）\n当前解码器暂不支持此格式显影，仅基于内嵌预览调色`,
                      tone: 'fallback' as const,
                      loading: fullLoading(),
                    };
                  }
                  if (fullLoading()) {
                    return {
                      icon: 'aperture' as const,
                      tooltip: `RAW 原片 · 升级全尺寸中（${src.width} × ${src.height}）…\n可继续调色，加载完成后自动切换`,
                      tone: 'neutral' as const,
                      loading: true,
                    };
                  }
                  return {
                    icon: 'aperture' as const,
                    tooltip: isFullLoaded
                      ? `RAW 原片 · ${src.width} × ${src.height}（全尺寸）\n暗房预览与导出画质一致`
                      : `RAW 原片 · 2560px 预览（原图 ${src.width} × ${src.height}）\n放大至 1:1 自动加载全尺寸，导出始终使用原片`,
                    tone: isFullLoaded ? ('full' as const) : ('proxy' as const),
                    loading: false,
                  };
                }
                if (fullLoading()) {
                  return {
                    icon: 'photo' as const,
                    tooltip: `原图底图 · 升级全尺寸中（${src.width} × ${src.height}）…\n可继续调色，加载完成后自动切换`,
                    tone: 'neutral' as const,
                    loading: true,
                  };
                }
                return {
                  icon: 'photo' as const,
                  tooltip: isFullLoaded
                    ? `原图全尺寸 · ${src.width} × ${src.height}\n暗房预览与导出画质一致`
                    : `原图底图 · 2560px 预览（原图 ${src.width} × ${src.height}）\n放大至 1:1 自动加载全尺寸`,
                  tone: isFullLoaded ? ('full' as const) : ('proxy' as const),
                  loading: false,
                };
              });
              return (
                <>
                  <span class="divider" aria-hidden="true" />
                  <span
                    class="zoom-base-indicator"
                    classList={{
                      'is-super-res': badge().tone === 'super-res',
                      'is-fallback': badge().tone === 'fallback',
                      'is-full': badge().tone === 'full',
                      'is-proxy': badge().tone === 'proxy',
                    }}
                    tabIndex={0}
                    role="status"
                    aria-label={badge().tooltip}
                    data-tooltip={badge().tooltip}
                    data-tip-side="top"
                    data-tip-align="end"
                    data-testid="edit-base-badge"
                  >
                    <Show
                      when={!badge().loading}
                      fallback={<span class="spinner small" aria-hidden="true" />}
                    >
                      <Icon name={badge().icon} size={14} />
                    </Show>
                  </span>
                </>
              );
            })()}
          </Show>
        </div>
      </div>
    </div>
  );
}
