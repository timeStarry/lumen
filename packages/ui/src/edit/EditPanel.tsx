import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
  type JSX,
} from 'solid-js';
import { execute, subscribeAiPacksChanged, type AiPacksSnapshot } from '../api';
import Icon from '../Icon';
import { describePairBadge, errorMessage, type Asset, type Crop, type PairVariant } from '../model';
import {
  Badge,
  Button,
  Checkbox,
  IconButton,
  ParameterSlider,
  Segmented,
  Select,
  Toggle,
} from '../ui';
import {
  CROP_ASPECT_PRESETS,
  CROP_OVERLAY_LABELS,
  constrainRotatedCrop,
  fitCropToAspect,
  resolveCropAspectRatio,
  type CropOverlayKind,
} from './crop-geometry';
import {
  HSL_COLORS,
  MAX_MASKS,
  MAX_SHAPES_PER_MASK,
  SEMANTIC_MASK_TARGETS,
  WB_PRESETS,
  applySections,
  blendRecipes,
  createMaskLayer,
  defaultHsl,
  defaultHslChannel,
  defaultMaskAdjustments,
  defaultMaskShape,
  defaultRecipe,
  isCurveIdentity,
  isHslChannelIdentity,
  isHslIdentity,
  isIdentityRecipe,
  normalizeRecipe,
  type AspectPresetKey,
  type AutoChipKey,
  type AutoEditResult,
  type AutoHistoryMeta,
  type AutoStyle,
  type CurveEdit,
  type EditHistoryEntry,
  type EditRecipe,
  type EditSection,
  type HslColorKey,
  type MaskLayer,
  type MaskShape,
  type MaskShapeOp,
  type OpticalAnalysisSummary,
  type SemanticMaskTarget,
  type SuperResScale,
  type WbMode,
} from './recipe';
import ToneCurveEditor from './ToneCurveEditor';
import EditEffectsAndCalibration from './EditEffectsAndCalibration';
import EditPresenceAndGrading from './EditPresenceAndGrading';
import type { LiveHistogram, ThresholdMode } from './webgl-engine';
import './EditPanel.css';

const WB_SELECT_OPTIONS = WB_PRESETS.map((p) => ({ value: p.mode, label: p.label }));
const AUTO_STYLE_OPTIONS: Array<{ value: AutoStyle; label: string }> = [
  { value: 'natural', label: '自然' },
  { value: 'vivid', label: '鲜明' },
  { value: 'portrait', label: '人像' },
];

function histPath(bins: number[], ceiling: number): string {
  if (!bins.length) return '';
  const points: string[] = ['M 0 64'];
  for (let i = 0; i < 256; i += 2) {
    const val = Math.max(bins[i] || 0, bins[i + 1] || 0);
    const x = (i / 255) * 256;
    const y = 64 - Math.min(62, (val / ceiling) * 62);
    points.push(`L ${x.toFixed(1)} ${y.toFixed(1)}`);
  }
  points.push('L 256 64 Z');
  return points.join(' ');
}

export function EditAccordion(props: {
  title: string;
  open: boolean;
  dirty?: boolean;
  summary?: string;
  onToggle: () => void;
  onReset?: () => void;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  return (
    <section class="edit-section" aria-label={props.title}>
      <div class="edit-section-head">
        <button
          type="button"
          class="edit-section-trigger"
          aria-expanded={props.open}
          onClick={props.onToggle}
        >
          <Icon name={props.open ? 'chevron-down' : 'chevron-right'} size={14} />
          <span class="edit-section-title">{props.title}</span>
          <Show when={props.dirty}>
            <span class="edit-dirty-dot" aria-hidden="true" />
          </Show>
          <Show when={!props.open && props.summary}>
            <span class="edit-section-summary">{props.summary}</span>
          </Show>
        </button>
        <div class="edit-section-actions">
          {props.actions}
          <Show when={props.dirty && props.onReset}>
            <button type="button" class="edit-link-btn" onClick={() => props.onReset?.()}>
              重置
            </button>
          </Show>
        </div>
      </div>
      <Show when={props.open}>
        <div class="edit-section-body">{props.children}</div>
      </Show>
    </section>
  );
}

export default function EditPanel(props: {
  asset: Asset;
  recipe: EditRecipe;
  histogram: LiveHistogram | null;
  cropActive: boolean;
  cropOverlay: CropOverlayKind;
  cropSwapped: boolean;
  straightenActive: boolean;
  eyedropperActive: boolean;
  clippingWarning: boolean;
  splitBeforeAfter: boolean;
  saving?: boolean;
  saveError?: string;
  onRetrySave?: () => void;
  canUndo?: boolean;
  canRedo?: boolean;
  sessionDirty?: boolean;
  historyEntry?: EditHistoryEntry;
  autoTriggerSeq?: number;
  variants?: PairVariant[];
  onSwitchVariant?: (variantId: string) => void;
  onChangeRecipe: (
    next: EditRecipe,
    opts?: {
      commit?: boolean;
      label?: string;
      detail?: string;
      autoMeta?: AutoHistoryMeta | null;
    },
  ) => void;
  onUndo?: () => void;
  onRedo?: () => void;
  onDiscardSession?: () => void;
  onSaveWork?: () => void;
  onRequestSuperRes?: (scale: SuperResScale) => void;
  superResBusy?: boolean;
  onOpenAiSettings?: () => void;
  onEnsureSaved?: () => Promise<void>;
  onFinish?: () => void;
  selectedMaskId?: string | null;
  maskOverlayVisible?: boolean;
  maskPanelTriggerSeq?: number;
  onSelectMask?: (maskId: string | null) => void;
  onToggleMaskOverlay?: () => void;
  onToggleCrop: () => void;
  onCycleOverlay: () => void;
  onSwapAspect: () => void;
  onToggleStraighten: () => void;
  onToggleEyedropper: () => void;
  onToggleClipping: () => void;
  onToggleSplit: () => void;
  onThresholdMode: (mode: ThresholdMode) => void;
  onResetAll: () => void;
  onClose: () => void;
  onNotify?: (msg: string) => void;
  onError?: (msg: string) => void;
}) {
  const [cropOpen, setCropOpen] = createSignal(false);
  const [wbOpen, setWbOpen] = createSignal(true);
  const [toneOpen, setToneOpen] = createSignal(true);
  const [curveOpen, setCurveOpen] = createSignal(false);
  const [colorOpen, setColorOpen] = createSignal(true);
  const [hslOpen, setHslOpen] = createSignal(false);
  const [activeHslColor, setActiveHslColor] = createSignal<HslColorKey>('red');
  const [masksOpen, setMasksOpen] = createSignal(false);
  const [detailOpen, setDetailOpen] = createSignal(false);
  const [superResOpen, setSuperResOpen] = createSignal(false);
  const [opticsOpen, setOpticsOpen] = createSignal(false);
  const [variantMenuOpen, setVariantMenuOpen] = createSignal(false);

  // Milestone 2 / Phase 4: Intelligent auto-editing state projected from EditHistoryEntry.autoMeta
  // so auto-saves NEVER reset chip state, and Undo/Redo/History jumps restore exact active state.
  const [autoBusy, setAutoBusy] = createSignal(false);
  const [autoStylePref, setAutoStylePref] = createSignal<AutoStyle>('natural');
  const [autoStrengthPref, setAutoStrengthPref] = createSignal(80);
  const [opticalInfo, setOpticalInfo] = createSignal<OpticalAnalysisSummary | null>(null);
  const [aiPacks, setAiPacks] = createSignal<AiPacksSnapshot | null>(null);

  onMount(() => {
    void execute<AiPacksSnapshot>('ai.packs.list', { verify: false, implemented_only: true })
      .then((snap) => setAiPacks(snap))
      .catch(() => undefined);
    const unsub = subscribeAiPacksChanged((snap) => setAiPacks(snap));
    onCleanup(unsub);
  });

  const nafnetPack = createMemo(
    () => aiPacks()?.packs.find((p) => p.id === 'nafnet-denoise') ?? null,
  );
  const aiDenoiseReady = createMemo(
    () => Boolean(aiPacks()?.runtime.runtime_available) && nafnetPack()?.status === 'installed',
  );
  const MAX_SR_EDGE = 16384;
  const MAX_SR_PIXELS = 150_000_000;
  const srScale = () => props.recipe.super_res.scale;
  const srDirty = createMemo(() => srScale() > 1);
  const srSourceDims = createMemo(() => {
    const w = props.asset.width || 0;
    const h = props.asset.height || 0;
    return w > 0 && h > 0 ? { w, h } : null;
  });
  const srUnavailableReason = createMemo(() => {
    if (props.asset.kind === 'video') return '视频文件暂不支持超分辨率放大';
    if (props.asset.availability === 'missing') return '原片离线，暂不支持超分辨率放大';
    if (props.asset.source_key) return '远端图库照片暂不支持原地超分辨率，请先下载至本地图库';
    return '';
  });
  const srScaleCheck = (scale: 2 | 4) => {
    const blocked = srUnavailableReason();
    if (blocked) return { allowed: false, reason: blocked };
    const dims = srSourceDims();
    if (!dims) return { allowed: false, reason: '正在读取原始尺寸…' };
    const ow = dims.w * scale;
    const oh = dims.h * scale;
    const mp = (ow * oh) / 1_000_000;
    if (ow > MAX_SR_EDGE || oh > MAX_SR_EDGE || ow * oh > MAX_SR_PIXELS) {
      return {
        allowed: false,
        reason: `${scale}× 输出将达 ${ow} × ${oh}（${mp.toFixed(1)} MP），超出安全上限（16384 px / 150 MP），已禁用`,
      };
    }
    return { allowed: true, reason: '' };
  };
  const sr2Status = createMemo(() => srScaleCheck(2));
  const sr4Status = createMemo(() => srScaleCheck(4));
  const srLimitNote = createMemo(() => {
    const blocked = srUnavailableReason();
    if (blocked) return blocked;
    if (!srSourceDims()) return '';
    if (!sr2Status().allowed && !sr4Status().allowed) {
      return '原图分辨率较高，2× / 4× 均超出安全上限（16384 px / 150 MP），暂不支持超分';
    }
    if (!sr4Status().allowed) return sr4Status().reason;
    return '';
  });
  const srSummary = createMemo(() => {
    const s = srScale();
    if (s <= 1) return undefined;
    const dims = srSourceDims();
    return dims ? `${s}× · ${dims.w * s}×${dims.h * s}` : `${s}×`;
  });
  const srEngineStatus = createMemo(() => {
    const snap = aiPacks();
    const targetScale: 2 | 4 = srScale() === 4 ? 4 : 2;
    const packId = targetScale === 4 ? 'sr-4x' : 'sr-2x';
    if (!snap) {
      return { tone: 'neutral' as const, text: '正在检测本地 AI 超分引擎…', linkLabel: '' };
    }
    const pack = snap.packs.find((p) => p.id === packId) ?? null;
    if (snap.runtime.runtime_available && pack?.status === 'installed') {
      return {
        tone: 'ready' as const,
        text: `本地 AI · ONNX ${snap.runtime.provider || 'CPU'}（Real-ESRGAN x${targetScale} · 缓存自动复用）`,
        linkLabel: '',
      };
    }
    if (pack?.status === 'corrupted') {
      return {
        tone: 'warn' as const,
        text: `Real-ESRGAN ${targetScale}× 模型校验异常，将使用内置高清放大`,
        linkLabel: '重新导入 →',
      };
    }
    if (pack?.status === 'installed' && !snap.runtime.runtime_available) {
      return {
        tone: 'neutral' as const,
        text: '未检测到 ONNX 运行库，将使用内置高清放大（Lanczos3）',
        linkLabel: '配置运行库 →',
      };
    }
    if (snap.runtime.runtime_available && pack?.status !== 'installed') {
      return {
        tone: 'neutral' as const,
        text: `未安装 ${targetScale}× AI 模型，将使用内置高清放大（Lanczos3）`,
        linkLabel: '导入模型 →',
      };
    }
    return {
      tone: 'neutral' as const,
      text: '未安装 AI 模型与 ONNX 运行库，将使用内置高清放大（Lanczos3）',
      linkLabel: '前往配置 →',
    };
  });
  const aiDenoiseStatusCopy = createMemo(() => {
    const snap = aiPacks();
    if (!snap) {
      return { text: '正在检测本地 AI 降噪引擎…', linkLabel: '' };
    }
    if (aiDenoiseReady()) {
      return {
        text: `本地 AI · ONNX ${snap.runtime.provider || 'CPU'}（编辑中为实时近似预览；完成后的高分预览、导出与超分生效，底图自动缓存）`,
        linkLabel: '',
      };
    }
    const pack = nafnetPack();
    if (pack?.status === 'corrupted') {
      return {
        text: 'NAFNet 模型校验异常，已回退内置快速小波降噪',
        linkLabel: '重新导入 →',
      };
    }
    if (pack?.status === 'installed' && !snap.runtime.runtime_available) {
      return {
        text: '未检测到 ONNX 运行库，当前已回退内置快速小波降噪',
        linkLabel: '配置运行库 →',
      };
    }
    if (snap.runtime.runtime_available && pack?.status !== 'installed') {
      return {
        text: '未安装 NAFNet 深度降噪模型，当前已回退内置快速小波降噪',
        linkLabel: '导入模型 →',
      };
    }
    return {
      text: '未安装 NAFNet 模型与 ONNX 运行库，当前已回退内置快速小波降噪',
      linkLabel: '前往配置 →',
    };
  });

  const currentAutoMeta = createMemo<AutoHistoryMeta | null>(() => {
    const meta = props.historyEntry?.autoMeta ?? null;
    if (!meta) return null;
    if (meta.blend && meta.blend.assetId !== props.asset.id) return null;
    return meta;
  });
  const activeAutoKeys = createMemo<Set<AutoChipKey>>(
    () => new Set<AutoChipKey>(currentAutoMeta()?.activeKeys ?? []),
  );
  const autoBlendState = createMemo(() => {
    const blend = currentAutoMeta()?.blend ?? null;
    return blend && blend.assetId === props.asset.id ? blend : null;
  });
  const autoStyle = createMemo<AutoStyle>(() => currentAutoMeta()?.style ?? autoStylePref());
  const autoStrength = createMemo<number>(() => currentAutoMeta()?.strength ?? autoStrengthPref());

  // Allow keyboard shortcut Ctrl+U from Viewer to trigger One-Click Auto Optimize.
  // Memoize primitive seq + defer so remounting EditPanel never re-fires an earlier Ctrl+U
  // and runAutoActions never accidentally subscribes to signals inside the effect.
  const autoTriggerSeq = createMemo(() => props.autoTriggerSeq ?? 0);
  createEffect(
    on(
      autoTriggerSeq,
      (seq) => {
        if (seq > 0) {
          void runAutoActions(['all'], { chipKey: 'all' });
        }
      },
      { defer: true },
    ),
  );

  // Auto-expand Crop & Straighten section whenever crop mode becomes active (via R or toggle).
  const cropActiveMemo = createMemo(() => props.cropActive);
  createEffect(
    on(cropActiveMemo, (active) => {
      if (active) setCropOpen(true);
    }),
  );

  const imageAspect = createMemo(() => {
    const w = props.asset.width || 3;
    const h = props.asset.height || 2;
    const rot = props.recipe.geometry.rotate_90;
    return rot === 90 || rot === 270 ? h / w : w / h;
  });

  const histCeiling = createMemo(() => {
    const h = props.histogram;
    if (!h) return 1;
    let max = 1;
    for (let i = 4; i < 252; i++) {
      max = Math.max(max, h.red[i], h.green[i], h.blue[i], h.luma[i]);
    }
    return max;
  });

  const pairInfo = createMemo(() => describePairBadge(props.asset));
  const variantOptions = createMemo(() =>
    (props.variants ?? []).map((v) => ({
      value: v.id,
      label: v.has_edits ? `${v.extension.toUpperCase()} · 已修` : v.extension.toUpperCase(),
    })),
  );

  // Per-section dirty flags (used for subtle indicator dots & contextual Reset buttons).
  const geomDirty = createMemo(() => {
    const g = props.recipe.geometry;
    return Boolean(g.crop || Math.abs(g.angle) > 0.01 || g.rotate_90 !== 0 || g.flip_h || g.flip_v);
  });
  const geomSummary = createMemo(() => {
    const g = props.recipe.geometry;
    const parts: string[] = [];
    if (g.crop && g.aspect_preset && g.aspect_preset !== 'free') {
      const found = CROP_ASPECT_PRESETS.find((p) => p.key === g.aspect_preset);
      if (found) parts.push(found.label);
    } else if (g.crop) {
      parts.push('已裁剪');
    }
    if (Math.abs(g.angle) > 0.05) parts.push(`${g.angle >= 0 ? '+' : ''}${g.angle.toFixed(1)}°`);
    if (g.rotate_90 !== 0) parts.push(`${g.rotate_90}°`);
    return parts.join(' · ');
  });
  const wbDirty = createMemo(() => {
    const w = props.recipe.wb;
    return w.mode !== 'as_shot' || Math.abs(w.temp - 5500) > 1 || Math.abs(w.tint) > 0.5;
  });
  const toneDirty = createMemo(() => {
    const t = props.recipe.tone;
    return (
      Math.abs(t.exposure) > 0.005 ||
      Math.abs(t.contrast) > 0.5 ||
      Math.abs(t.highlights) > 0.5 ||
      Math.abs(t.shadows) > 0.5 ||
      Math.abs(t.whites) > 0.5 ||
      Math.abs(t.blacks) > 0.5
    );
  });
  const colorDirty = createMemo(() => {
    const c = props.recipe.color;
    return (
      Math.abs(c.vibrance) > 0.5 ||
      Math.abs(c.saturation) > 0.5 ||
      Math.abs(c.density ?? 0) > 0.5
    );
  });
  const hslDirty = createMemo(() => !isHslIdentity(props.recipe.hsl));
  const hslSummary = createMemo(() => {
    const count = HSL_COLORS.filter(({ key }) => !isHslChannelIdentity(props.recipe.hsl[key])).length;
    return count > 0 ? `${count} 色已调` : undefined;
  });
  const activeHslMeta = createMemo(
    () => HSL_COLORS.find((c) => c.key === activeHslColor()) ?? HSL_COLORS[0]!,
  );
  const masksDirty = createMemo(() => props.recipe.masks.length > 0);
  const masksSummary = createMemo(() =>
    props.recipe.masks.length > 0 ? `${props.recipe.masks.length} 层` : undefined,
  );
  const selectedMask = createMemo<MaskLayer | null>(() => {
    const list = props.recipe.masks;
    if (!list.length) return null;
    if (props.selectedMaskId) {
      const found = list.find((m) => m.id === props.selectedMaskId);
      if (found) return found;
    }
    return list[0] ?? null;
  });
  const maskPanelTriggerSeq = createMemo(() => props.maskPanelTriggerSeq ?? 0);
  createEffect(
    on(
      maskPanelTriggerSeq,
      (seq) => {
        if (seq > 0) {
          setMasksOpen(true);
          if (!props.selectedMaskId && props.recipe.masks.length > 0) {
            props.onSelectMask?.(props.recipe.masks[0]!.id);
          }
        }
      },
      { defer: true },
    ),
  );
  const curveDirty = createMemo(() => !isCurveIdentity(props.recipe.curve));
  const detailDirty = createMemo(() => {
    const d = props.recipe.detail;
    return d.chroma > 0.5 || d.luma > 0.5 || d.sharpness > 0.5;
  });
  const opticsDirty = createMemo(() => {
    const o = props.recipe.optics;
    return o.enabled && (o.tca_enabled || Math.abs(o.distortion) > 0.5 || Math.abs(o.vignetting) > 0.5);
  });

  // Memoize primitive asset.id so auto-save setAsset(updated) on the SAME photo NEVER triggers this effect.
  const assetIdMemo = createMemo(() => props.asset.id);
  createEffect(
    on(assetIdMemo, () => {
      setOpticalInfo(null);
      setVariantMenuOpen(false);
    }),
  );

  function sectionsForAutoKey(key: AutoChipKey): EditSection[] {
    switch (key) {
      case 'level':
        return ['geometry'];
      case 'wb':
        return ['wb'];
      case 'tone_color':
        return ['tone', 'color'];
      case 'denoise':
        return ['detail'];
      case 'optics':
        return ['optics'];
      case 'all':
        return ['geometry', 'wb', 'tone', 'color', 'detail', 'optics'];
    }
  }

  function autoKeyLabel(key: AutoChipKey): string {
    switch (key) {
      case 'all':
        return '一键优化';
      case 'level':
        return '调平';
      case 'wb':
        return '白平衡';
      case 'tone_color':
        return '调色';
      case 'denoise':
        return '降噪';
      case 'optics':
        return '镜头';
    }
  }

  function sectionsForAppliedActions(applied: string[]): EditSection[] {
    const out = new Set<EditSection>();
    for (const action of applied) {
      if (action === 'level') out.add('geometry');
      else if (action === 'wb') out.add('wb');
      else if (action === 'tone') out.add('tone');
      else if (action === 'color') out.add('color');
      else if (action === 'denoise') out.add('detail');
      else if (action === 'optics') out.add('optics');
    }
    return [...out];
  }

  function revertAutoKey(key: AutoChipKey) {
    const prevMeta = currentAutoMeta();
    const pre = prevMeta?.preSnapshots[key] ?? prevMeta?.preSnapshots.all;
    let nextMeta: AutoHistoryMeta | null = null;
    if (key !== 'all' && prevMeta) {
      const nextKeys = prevMeta.activeKeys.filter((k) => k !== key && k !== 'all');
      const nextPaused = prevMeta.pausedKeys?.filter((k) => k !== key && k !== 'all');
      const removed = new Set(sectionsForAutoKey(key));
      const nextBlend = prevMeta.blend
        ? (() => {
            const remaining = prevMeta.blend.appliedSections.filter((sec) => !removed.has(sec));
            return remaining.length > 0 ? { ...prevMeta.blend, appliedSections: remaining } : null;
          })()
        : null;
      const nextPre: Partial<Record<AutoChipKey, EditRecipe>> = { ...prevMeta.preSnapshots };
      delete nextPre[key];
      delete nextPre.all;
      if (nextKeys.length > 0 || nextBlend) {
        nextMeta = {
          ...prevMeta,
          activeKeys: nextKeys,
          ...(nextPaused && nextPaused.length > 0 ? { pausedKeys: nextPaused } : { pausedKeys: undefined }),
          blend: nextBlend,
          preSnapshots: nextPre,
        };
      }
    }
    const reverted = pre
      ? key === 'all'
        ? applySections(
            props.recipe,
            pre,
            prevMeta?.blend?.appliedSections.length
              ? prevMeta.blend.appliedSections
              : sectionsForAutoKey('all'),
          )
        : applySections(props.recipe, pre, sectionsForAutoKey(key))
      : props.recipe;
    props.onChangeRecipe(reverted, {
      commit: true,
      label: key === 'all' ? '撤销一键优化' : `撤销自动${autoKeyLabel(key)}`,
      autoMeta: nextMeta,
    });
    props.onNotify?.(key === 'all' ? '已撤销一键优化' : `已撤销自动${autoKeyLabel(key)}`);
  }

  async function runAutoActions(
    actions: string[],
    opts?: {
      style?: AutoStyle;
      forceOptics?: boolean;
      chipKey?: AutoChipKey;
      allowToggleOff?: boolean;
      preserveExistingBase?: boolean;
    },
  ) {
    if (autoBusy()) return;
    const chipKey: AutoChipKey =
      opts?.chipKey ??
      (actions.includes('all')
        ? 'all'
        : actions.length === 1 && actions[0] === 'level'
          ? 'level'
          : actions.length === 1 && actions[0] === 'wb'
            ? 'wb'
            : actions.includes('tone') || actions.includes('color')
              ? 'tone_color'
              : actions.includes('denoise')
                ? 'denoise'
                : 'optics');

    if (opts?.allowToggleOff !== false && activeAutoKeys().has(chipKey)) {
      revertAutoKey(chipKey);
      return;
    }

    const style = opts?.style ?? autoStyle();
    const assetId = props.asset.id;
    const prevMeta = currentAutoMeta();
    const existing = autoBlendState();
    const requestedSections = sectionsForAutoKey(chipKey);
    const baseRecipe =
      opts?.preserveExistingBase && existing && existing.assetId === assetId
        ? applySections(props.recipe, existing.base, requestedSections)
        : props.recipe;
    setAutoBusy(true);
    try {
      const res = await execute<AutoEditResult>('edit.auto', {
        id: assetId,
        actions,
        style,
        strength: 100,
        apply: false,
        force_optics_on_jpeg: Boolean(opts?.forceOptics),
      });
      if (props.asset.id !== assetId) return;
      if (res.optical) setOpticalInfo(res.optical);
      if (res.applied_actions.length === 0) {
        const firstReason = Object.values(res.skipped || {})[0];
        props.onNotify?.(firstReason || '当前画面已平衡，无需自动调整');
        return;
      }
      const effectiveStrength = autoStrength() === 0 ? 80 : autoStrength();
      setAutoStylePref(style);
      setAutoStrengthPref(effectiveStrength);

      // Scope backend result strictly to applied sections so manual edits in other sections
      // (such as Tone Curve, manual Crop, or Exposure) are NEVER clobbered by single-chip runs.
      const rawTarget100 = normalizeRecipe(res.recipe);
      const appliedSecs = sectionsForAppliedActions(res.applied_actions);
      const target100 =
        appliedSecs.length > 0 ? applySections(baseRecipe, rawTarget100, appliedSecs) : baseRecipe;

      const nextBlend =
        opts?.preserveExistingBase && existing && existing.assetId === assetId
          ? {
              ...existing,
              appliedSections: Array.from(new Set([...existing.appliedSections, ...appliedSecs])),
              target100: applySections(existing.target100, target100, appliedSecs),
            }
          : {
              assetId,
              actions,
              chipKey,
              appliedSections: appliedSecs,
              base: baseRecipe,
              target100,
            };

      const nextKeysSet = new Set<AutoChipKey>(prevMeta?.activeKeys ?? []);
      const nextPre: Partial<Record<AutoChipKey, EditRecipe>> = { ...(prevMeta?.preSnapshots ?? {}) };
      if (chipKey === 'all') {
        nextKeysSet.add('all');
        nextPre.all = baseRecipe;
        const subKeys: AutoChipKey[] = [];
        if (res.applied_actions.includes('level')) subKeys.push('level');
        if (res.applied_actions.includes('wb')) subKeys.push('wb');
        if (res.applied_actions.includes('tone') || res.applied_actions.includes('color'))
          subKeys.push('tone_color');
        if (res.applied_actions.includes('denoise')) subKeys.push('denoise');
        if (res.applied_actions.includes('optics')) subKeys.push('optics');
        for (const sub of subKeys) {
          nextKeysSet.add(sub);
          nextPre[sub] = baseRecipe;
        }
      } else {
        nextKeysSet.add(chipKey);
        if (!nextPre[chipKey]) {
          nextPre[chipKey] = baseRecipe;
        }
      }

      const nextAutoMeta: AutoHistoryMeta = {
        activeKeys: Array.from(nextKeysSet),
        strength: effectiveStrength,
        style,
        blend: nextBlend,
        preSnapshots: nextPre,
      };

      const styleLabel = AUTO_STYLE_OPTIONS.find((s) => s.value === style)?.label ?? style;
      const fullBlended = blendRecipes(baseRecipe, target100, effectiveStrength / 100, imageAspect());
      const blended =
        appliedSecs.length > 0 ? applySections(props.recipe, fullBlended, appliedSecs) : props.recipe;
      props.onChangeRecipe(blended, {
        commit: true,
        label: chipKey === 'all' ? `一键优化（${styleLabel}）` : `自动${autoKeyLabel(chipKey)}`,
        detail: `${Math.round(effectiveStrength)}%`,
        autoMeta: nextAutoMeta,
      });
      if (res.applied_actions.includes('denoise')) setDetailOpen(true);
      if (res.applied_actions.includes('optics')) setOpticsOpen(true);
      const summaryMap: Record<string, string> = {
        level: '调平',
        wb: '白平衡',
        tone: '光影',
        color: '色彩',
        denoise: '降噪',
        optics: '镜头',
      };
      const doneLabels = res.applied_actions.map((a) => summaryMap[a] || a).join('、');
      const skipNote =
        actions.length === 1 && res.skipped?.[actions[0]] ? `（${res.skipped[actions[0]]}）` : '';
      props.onNotify?.(`已完成自动${doneLabels}${skipNote}`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(
        detail ? `自动分析失败：${detail}` : '自动分析未完成，请稍后重试',
      );
    } finally {
      setAutoBusy(false);
    }
  }

  function handleAutoStrengthInput(nextStrength: number) {
    setAutoStrengthPref(nextStrength);
    const prevMeta = currentAutoMeta();
    const state = autoBlendState();
    if (prevMeta && state && state.assetId === props.asset.id && state.appliedSections.length > 0) {
      const paused = nextStrength === 0;
      const blendSectionSet = new Set<EditSection>(state.appliedSections);
      const belongsToBlend = (key: AutoChipKey): boolean =>
        key === 'all' || sectionsForAutoKey(key).some((sec) => blendSectionSet.has(sec));

      const affectedActive = prevMeta.activeKeys.filter(belongsToBlend);
      const unaffectedActive = prevMeta.activeKeys.filter((k) => !belongsToBlend(k));
      const rememberedAffected =
        affectedActive.length > 0 ? affectedActive : (prevMeta.pausedKeys ?? []);

      const nextMeta: AutoHistoryMeta = {
        ...prevMeta,
        strength: nextStrength,
        activeKeys: paused
          ? unaffectedActive
          : Array.from(new Set([...unaffectedActive, ...rememberedAffected])),
        pausedKeys: paused ? rememberedAffected : undefined,
      };
      const fullBlended = blendRecipes(
        state.base,
        state.target100,
        nextStrength / 100,
        imageAspect(),
      );
      const scoped = applySections(props.recipe, fullBlended, state.appliedSections);
      props.onChangeRecipe(scoped, {
        label: `自动强度（${autoStrengthLabel()}）`,
        detail: paused ? '0%（已暂停）' : `${Math.round(nextStrength)}%`,
        autoMeta: nextMeta,
      });
    }
  }

  function autoStrengthLabel(): string {
    const state = autoBlendState();
    if (!state) return '自动';
    if (activeAutoKeys().has('all') || currentAutoMeta()?.pausedKeys?.includes('all')) {
      return '一键优化';
    }
    const keys = Array.from(activeAutoKeys()).filter((k) => k !== 'all');
    if (keys.length === 1) return autoKeyLabel(keys[0]!);
    if (keys.length > 1) return '多项自动';
    return autoKeyLabel(state.chipKey);
  }

  function handleAutoStyleChange(nextStyle: AutoStyle) {
    setAutoStylePref(nextStyle);
    const state = autoBlendState();
    const affectsStyle =
      state &&
      state.assetId === props.asset.id &&
      (state.appliedSections.includes('tone') || state.appliedSections.includes('color'));
    if (affectsStyle) {
      // If strength was paused at 0%, start a clean tone+color blend (do not carry stale 0% sections).
      const wasPaused = autoStrength() === 0;
      void runAutoActions(['tone', 'color'], {
        style: nextStyle,
        chipKey: 'tone_color',
        allowToggleOff: false,
        preserveExistingBase: !wasPaused,
      });
    }
  }

  async function autoSingleParam(param: string, label: string) {
    if (autoBusy()) return;
    const assetId = props.asset.id;
    const effectiveStrength = autoStrength() > 0 ? autoStrength() : 80;
    setAutoBusy(true);
    try {
      const res = await execute<AutoEditResult>('edit.auto', {
        id: assetId,
        target_param: param,
        style: autoStyle(),
        strength: effectiveStrength,
        apply: false,
      });
      if (props.asset.id !== assetId) return;
      if (res.optical) setOpticalInfo(res.optical);
      // Merge only the targeted parameter into the current live recipe so unsaved debounced edits are never clobbered.
      const cur = props.recipe;
      const solved = normalizeRecipe(res.recipe);
      let next: EditRecipe = cur;
      if (
        param === 'exposure' ||
        param === 'contrast' ||
        param === 'highlights' ||
        param === 'shadows' ||
        param === 'whites' ||
        param === 'blacks'
      ) {
        next = { ...cur, tone: { ...cur.tone, [param]: solved.tone[param] } };
      } else if (param === 'vibrance' || param === 'saturation') {
        next = { ...cur, color: { ...cur.color, [param]: solved.color[param] } };
      } else {
        next = solved;
      }
      props.onChangeRecipe(next, { commit: true });
      props.onNotify?.(`已自动优化「${label}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(
        detail ? `无法自动计算「${label}」：${detail}` : `无法自动计算「${label}」`,
      );
    } finally {
      setAutoBusy(false);
    }
  }

  function updateRecipe(mutator: (draft: EditRecipe) => void, commit = false) {
    const next: EditRecipe = {
      version: 1,
      geometry: {
        ...props.recipe.geometry,
        crop: props.recipe.geometry.crop ? { ...props.recipe.geometry.crop } : null,
      },
      optics: { ...props.recipe.optics },
      wb: { ...props.recipe.wb },
      tone: { ...props.recipe.tone },
      presence: { ...props.recipe.presence },
      curve: {
        rgb: props.recipe.curve.rgb.map((p) => [p[0], p[1]]),
        red: props.recipe.curve.red.map((p) => [p[0], p[1]]),
        green: props.recipe.curve.green.map((p) => [p[0], p[1]]),
        blue: props.recipe.curve.blue.map((p) => [p[0], p[1]]),
        luma: (props.recipe.curve.luma ?? []).map((p) => [p[0], p[1]]),
      },
      calibration: {
        shadow_tint: props.recipe.calibration.shadow_tint,
        red: { ...props.recipe.calibration.red },
        green: { ...props.recipe.calibration.green },
        blue: { ...props.recipe.calibration.blue },
      },
      color_grading: {
        shadows: { ...props.recipe.color_grading.shadows },
        midtones: { ...props.recipe.color_grading.midtones },
        highlights: { ...props.recipe.color_grading.highlights },
        balance: props.recipe.color_grading.balance,
        blending: props.recipe.color_grading.blending,
      },
      color: { ...props.recipe.color },
      vignette: { ...props.recipe.vignette },
      grain: { ...props.recipe.grain },
      hsl: {
        red: { ...props.recipe.hsl.red },
        orange: { ...props.recipe.hsl.orange },
        yellow: { ...props.recipe.hsl.yellow },
        green: { ...props.recipe.hsl.green },
        aqua: { ...props.recipe.hsl.aqua },
        blue: { ...props.recipe.hsl.blue },
        purple: { ...props.recipe.hsl.purple },
        magenta: { ...props.recipe.hsl.magenta },
      },
      masks: props.recipe.masks.map((m) => ({
        ...m,
        shapes: m.shapes.map((s) => ({ ...s })),
        adjustments: { ...m.adjustments },
      })),
      detail: { ...props.recipe.detail },
      super_res: { ...props.recipe.super_res },
    };
    mutator(next);
    // Viewer.handleRecipeChange automatically prunes active auto chips for manually touched sections
    // while keeping Tone Curve and unrelated auto chips active.
    props.onChangeRecipe(next, { commit });
  }

  function addMask(kind: MaskShape['kind']) {
    if (props.recipe.masks.length >= MAX_MASKS) return;
    const layer = createMaskLayer(kind, props.recipe.masks.length);
    setMasksOpen(true);
    updateRecipe((d) => {
      d.masks.push(layer);
    }, true);
    props.onSelectMask?.(layer.id);
  }

  function mutateSelectedMask(updater: (mask: MaskLayer) => void, commit = false) {
    const target = selectedMask();
    if (!target) return;
    updateRecipe((d) => {
      const m = d.masks.find((item) => item.id === target.id);
      if (m) updater(m);
    }, commit);
  }

  function removeMask(maskId: string) {
    const remaining = props.recipe.masks.filter((m) => m.id !== maskId);
    updateRecipe((d) => {
      d.masks = d.masks.filter((m) => m.id !== maskId);
    }, true);
    if (props.selectedMaskId === maskId) {
      props.onSelectMask?.(remaining[0]?.id ?? null);
    }
  }

  function addShapeToSelectedMask(kind: MaskShape['kind'], op: MaskShapeOp) {
    mutateSelectedMask((m) => {
      if (m.shapes.length >= MAX_SHAPES_PER_MASK) return;
      m.shapes.push(defaultMaskShape(kind, op));
    }, true);
  }

  function cycleShapeOp(shapeIndex: number) {
    const order: MaskShapeOp[] = ['add', 'subtract', 'intersect'];
    mutateSelectedMask((m) => {
      const sh = m.shapes[shapeIndex];
      if (!sh) return;
      const nextOp = order[(order.indexOf(sh.op) + 1) % order.length]!;
      sh.op = nextOp;
    }, true);
  }

  const maskShapeKindLabel = (kind: MaskShape['kind']) =>
    kind === 'linear'
      ? '线性渐变'
      : kind === 'radial'
        ? '径向渐变'
        : kind === 'luma_range'
          ? '亮度范围'
          : kind === 'semantic'
            ? 'AI 语义'
            : '颜色范围';

  const maskOpLabel = (op: MaskShapeOp) =>
    op === 'subtract' ? '减去' : op === 'intersect' ? '交集' : '叠加';

  function selectAspectPreset(preset: AspectPresetKey) {
    if (!props.cropActive) props.onToggleCrop();
    updateRecipe((draft) => {
      draft.geometry.aspect_preset = preset;
      const ratio = resolveCropAspectRatio(preset, imageAspect(), props.cropSwapped);
      if (ratio !== null) {
        const cur: Crop = draft.geometry.crop ?? { x: 0, y: 0, width: 1, height: 1 };
        draft.geometry.crop = fitCropToAspect(cur, ratio, imageAspect(), draft.geometry.angle);
      }
    });
  }

  function setAngle(angle: number) {
    updateRecipe((draft) => {
      draft.geometry.angle = angle;
      const cur: Crop = draft.geometry.crop ?? { x: 0, y: 0, width: 1, height: 1 };
      const constrained = constrainRotatedCrop(cur, angle, imageAspect());
      draft.geometry.crop =
        constrained.x <= 1e-5 &&
        constrained.y <= 1e-5 &&
        constrained.width >= 1 - 1e-5 &&
        constrained.height >= 1 - 1e-5
          ? null
          : constrained;
    });
  }

  function rotate90(delta: 90 | 270) {
    updateRecipe((draft) => {
      draft.geometry.rotate_90 = (((draft.geometry.rotate_90 + delta) % 360) as 0 | 90 | 180 | 270);
    });
  }

  function selectWbPreset(mode: WbMode) {
    const preset = WB_PRESETS.find((p) => p.mode === mode);
    updateRecipe((draft) => {
      draft.wb.mode = mode;
      if (preset && mode !== 'custom') {
        draft.wb.temp = preset.temp;
        draft.wb.tint = preset.tint;
      }
    });
  }

  const dirty = createMemo(() => !isIdentityRecipe(props.recipe));

  return (
    <aside class="edit-panel" aria-label="编辑工作台" data-testid="edit-panel">
      <header class="edit-panel-header">
        <div class="edit-panel-title-wrap">
          <Icon name="adjustments-horizontal" size={16} />
          <h2 class="edit-panel-title">编辑</h2>
          <Show
            when={variantOptions().length === 2}
            fallback={<Badge>{props.asset.extension.toUpperCase()}</Badge>}
          >
            <button
              type="button"
              class="edit-format-pill"
              aria-expanded={variantMenuOpen()}
              aria-label={`当前编辑 ${props.asset.extension.toUpperCase()}，点击切换配对源文件`}
              title={pairInfo().tooltip}
              onClick={() => setVariantMenuOpen((v) => !v)}
            >
              <span class="edit-format-primary">{props.asset.extension.toUpperCase()}</span>
              <span class="edit-format-partner">
                +{pairInfo().currentIsRaw ? 'J' : pairInfo().rawExt}
              </span>
              <Icon name="chevron-down" size={11} />
            </button>
          </Show>
          <Show
            when={props.saving}
            fallback={
              <Show
                when={props.saveError}
                fallback={
                  <Show when={dirty() || props.sessionDirty}>
                    <span class="edit-save-state">已自动保存</span>
                  </Show>
                }
              >
                <button
                  type="button"
                  class="edit-save-state is-error"
                  title={`${props.saveError}（点击重试保存）`}
                  onClick={() => props.onRetrySave?.()}
                >
                  保存失败 · 重试
                </button>
              </Show>
            }
          >
            <span class="edit-save-state is-saving">保存中…</span>
          </Show>
        </div>
        <div class="edit-header-actions">
          <IconButton
            size="sm"
            icon="arrow-back-up"
            label="撤销上一步编辑"
            shortcut="Ctrl+Z"
            disabled={!props.canUndo}
            onClick={() => props.onUndo?.()}
          />
          <IconButton
            size="sm"
            icon="arrow-forward-up"
            label="重做编辑"
            shortcut="Ctrl+Shift+Z"
            disabled={!props.canRedo}
            onClick={() => props.onRedo?.()}
          />
          <IconButton
            size="sm"
            icon="close"
            tipAlign="end"
            label="收起编辑面板"
            shortcut="E"
            onClick={props.onClose}
          />
        </div>
      </header>

      <Show when={variantOptions().length === 2 && variantMenuOpen()}>
        <div class="edit-variant-drawer" role="region" aria-label="切换配对编辑源文件">
          <div class="edit-variant-drawer-top">
            <span>配对源文件（各自独立保存配方）</span>
            <Segmented
              size="sm"
              role="radiogroup"
              label="切换编辑源文件"
              value={props.asset.id}
              options={variantOptions()}
              onChange={(nextId) => {
                setVariantMenuOpen(false);
                props.onSwitchVariant?.(nextId);
              }}
            />
          </div>
          <p class="edit-variant-drawer-note">
            RAW 保留更高宽容度，JPG 为机身直出成片；可在「设置 → 编辑与导出」配置默认编辑目标。
          </p>
        </div>
      </Show>

      <Show when={props.asset.external_xmp_advanced}>
        <div class="edit-xmp-notice">
          <Icon name="info" size={14} />
          <span>检测到外部 XMP 高级曲线/蒙版，Lumen 将完整保留不覆盖</span>
        </div>
      </Show>

      {/* Live Histogram */}
      <div class="edit-hist-wrap">
        <div class="edit-hist-card">
          <button
            type="button"
            class="edit-clip-tri left"
            classList={{
              active: props.clippingWarning,
              warn: Boolean(props.histogram?.shadowClipped),
            }}
            aria-pressed={props.clippingWarning}
            title={
              props.clippingWarning
                ? '暗部溢出警告已开启（点击或按 J 关闭）'
                : props.histogram?.shadowClipped
                  ? '检测到暗部溢出 · 点击或按 J 开启溢出蒙版'
                  : '切换暗部溢出提示（J）'
            }
            aria-label="暗部溢出提示"
            onClick={props.onToggleClipping}
          >
            <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden="true">
              <polygon points="0,0 8,0 0,8" />
            </svg>
          </button>
          <button
            type="button"
            class="edit-clip-tri right"
            classList={{
              active: props.clippingWarning,
              warn: Boolean(props.histogram?.highlightClipped),
            }}
            aria-pressed={props.clippingWarning}
            title={
              props.clippingWarning
                ? '高光溢出警告已开启（点击或按 J 关闭）'
                : props.histogram?.highlightClipped
                  ? '检测到高光溢出 · 点击或按 J 开启溢出蒙版'
                  : '切换高光溢出提示（J）'
            }
            aria-label="高光溢出提示"
            onClick={props.onToggleClipping}
          >
            <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden="true">
              <polygon points="0,0 8,0 8,8" />
            </svg>
          </button>
          <svg
            class="edit-hist-svg"
            viewBox="0 0 256 64"
            preserveAspectRatio="none"
            aria-label="实时直方图"
          >
            <Show when={props.histogram}>
              {(h) => (
                <>
                  <path class="hist-r" d={histPath(h().red, histCeiling())} />
                  <path class="hist-g" d={histPath(h().green, histCeiling())} />
                  <path class="hist-b" d={histPath(h().blue, histCeiling())} />
                </>
              )}
            </Show>
          </svg>
        </div>
      </div>

      <div class="edit-panel-scroll">
        {/* Intelligent Auto Bar (Inside scroll viewport so 720p notebooks retain 450px+ slider room) */}
        <div class="edit-auto-bar" role="region" aria-label="一键智能优化" data-testid="edit-auto-bar">
          <div class="edit-auto-head">
            <span class="edit-auto-label">
              <Icon name="sparkles" size={13} />
              <span>智能自动</span>
            </span>
            <Segmented
              size="sm"
              role="radiogroup"
              label="自动风格"
              value={autoStyle()}
              options={AUTO_STYLE_OPTIONS}
              onChange={(style) => handleAutoStyleChange(style)}
            />
          </div>
          <div class="edit-auto-top">
            <Button
              size="sm"
              variant="secondary"
              icon={activeAutoKeys().has('all') ? 'check' : 'wand'}
              class={activeAutoKeys().has('all') ? 'edit-auto-primary is-active' : 'edit-auto-primary'}
              aria-pressed={activeAutoKeys().has('all')}
              busy={autoBusy()}
              title={
                activeAutoKeys().has('all')
                  ? '已应用一键优化，再次点击可撤销（Ctrl+U）'
                  : '智能分析画面并一键自动优化光影、白平衡与降噪（Ctrl+U）'
              }
              onClick={() => void runAutoActions(['all'], { chipKey: 'all' })}
            >
              {activeAutoKeys().has('all') ? '已一键优化' : '一键优化'}
            </Button>
          </div>
          <div class="edit-auto-chips" role="group" aria-label="单项智能工具">
            <button
              type="button"
              class="edit-auto-chip"
              classList={{ active: activeAutoKeys().has('level') }}
              aria-pressed={activeAutoKeys().has('level')}
              disabled={autoBusy()}
              title={activeAutoKeys().has('level') ? '点击撤销自动调平' : 'LSD 自动检测水平与垂直线调平'}
              onClick={() => void runAutoActions(['level'], { chipKey: 'level' })}
            >
              <Icon name="ruler" size={13} />
              <span>调平</span>
            </button>
            <button
              type="button"
              class="edit-auto-chip"
              classList={{ active: activeAutoKeys().has('wb') }}
              aria-pressed={activeAutoKeys().has('wb')}
              disabled={autoBusy()}
              title={activeAutoKeys().has('wb') ? '点击撤销自动白平衡' : 'FFCC 智能估计光源白平衡'}
              onClick={() => void runAutoActions(['wb'], { chipKey: 'wb' })}
            >
              <Icon name="temperature" size={13} />
              <span>白平衡</span>
            </button>
            <button
              type="button"
              class="edit-auto-chip"
              classList={{ active: activeAutoKeys().has('tone_color') }}
              aria-pressed={activeAutoKeys().has('tone_color')}
              disabled={autoBusy()}
              title={activeAutoKeys().has('tone_color') ? '点击撤销自动调色' : 'OKLab 自动光影与色彩均衡'}
              onClick={() => void runAutoActions(['tone', 'color'], { chipKey: 'tone_color' })}
            >
              <Icon name="sun" size={13} />
              <span>调色</span>
            </button>
            <button
              type="button"
              class="edit-auto-chip"
              classList={{ active: activeAutoKeys().has('denoise') }}
              aria-pressed={activeAutoKeys().has('denoise')}
              disabled={autoBusy()}
              title={activeAutoKeys().has('denoise') ? '点击撤销自动降噪' : '等效 ISO + 小波噪声实测自动降噪'}
              onClick={() => void runAutoActions(['denoise'], { chipKey: 'denoise' })}
            >
              <Icon name="grain" size={13} />
              <span>降噪</span>
            </button>
            <button
              type="button"
              class="edit-auto-chip"
              classList={{ active: activeAutoKeys().has('optics') }}
              aria-pressed={activeAutoKeys().has('optics')}
              disabled={autoBusy()}
              title={activeAutoKeys().has('optics') ? '点击撤销自动镜头校正' : '匹配内置镜头库校正畸变、暗角与色差'}
              onClick={() => void runAutoActions(['optics'], { forceOptics: true, chipKey: 'optics' })}
            >
              <Icon name="aperture" size={13} />
              <span>镜头</span>
            </button>
          </div>
          <Show when={autoBlendState() && autoBlendState()!.assetId === props.asset.id}>
            <div
              class="edit-auto-strength"
              classList={{ 'is-paused': autoStrength() === 0 }}
            >
              <ParameterSlider
                label={`自动强度（${autoStrengthLabel()}）`}
                value={autoStrength()}
                min={0}
                max={100}
                step={1}
                defaultValue={80}
                format={(v) => (Math.round(v) === 0 ? '0%（已暂停）' : `${Math.round(v)}%`)}
                onInput={handleAutoStrengthInput}
              />
            </div>
          </Show>
        </div>

        {/* Geometry / Crop & Straighten (compact by default; auto-expands when Crop mode starts) */}
        <EditAccordion
          title="裁剪与旋转"
          open={cropOpen()}
          dirty={geomDirty()}
          summary={geomSummary()}
          onToggle={() => setCropOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.geometry = { ...defaultRecipe().geometry };
            })
          }
          actions={
            <Toggle pressed={props.cropActive} onChange={() => props.onToggleCrop()}>
              <Icon name="crop" size={14} />
              <span>{props.cropActive ? '完成裁剪' : '裁剪（R）'}</span>
            </Toggle>
          }
        >
          <div class="edit-preset-grid" role="group" aria-label="裁切画幅比例">
            <For each={CROP_ASPECT_PRESETS}>
              {(p) => (
                <button
                  type="button"
                  class="edit-seg-btn"
                  classList={{ active: (props.recipe.geometry.aspect_preset || 'free') === p.key }}
                  onClick={() => selectAspectPreset(p.key)}
                >
                  {p.label}
                </button>
              )}
            </For>
            <button
              type="button"
              class="edit-seg-btn"
              title="切换横竖比例（X）"
              onClick={props.onSwapAspect}
            >
              横/竖
            </button>
          </div>

          <ParameterSlider
            label="拉直角度"
            value={props.recipe.geometry.angle}
            min={-45}
            max={45}
            step={0.1}
            defaultValue={0}
            format={(v) => `${v >= 0 ? '+' : ''}${v.toFixed(1)}°`}
            onInput={(v) => {
              if (!props.cropActive) props.onToggleCrop();
              setAngle(v);
            }}
          />

          <div class="edit-transform-grid">
            <button
              type="button"
              class="edit-seg-btn"
              classList={{ active: props.straightenActive }}
              title="在画面上拉一条地平线自动调平"
              onClick={() => {
                if (!props.cropActive) props.onToggleCrop();
                props.onToggleStraighten();
              }}
            >
              拉直工具
            </button>
            <button
              type="button"
              class="edit-seg-btn"
              title="向左旋转 90°"
              onClick={() => rotate90(270)}
            >
              -90°
            </button>
            <button
              type="button"
              class="edit-seg-btn"
              title="向右旋转 90°"
              onClick={() => rotate90(90)}
            >
              +90°
            </button>
            <button
              type="button"
              class="edit-seg-btn"
              classList={{ active: props.recipe.geometry.flip_h }}
              aria-label="水平翻转"
              title="水平翻转"
              onClick={() =>
                updateRecipe((d) => {
                  d.geometry.flip_h = !d.geometry.flip_h;
                })
              }
            >
              水平
            </button>
            <button
              type="button"
              class="edit-seg-btn"
              classList={{ active: props.recipe.geometry.flip_v }}
              aria-label="垂直翻转"
              title="垂直翻转"
              onClick={() =>
                updateRecipe((d) => {
                  d.geometry.flip_v = !d.geometry.flip_v;
                })
              }
            >
              垂直
            </button>
          </div>

          <Show when={props.cropActive}>
            <Button
              size="sm"
              variant="secondary"
              class="edit-full-btn"
              title="切换构图辅助线（O）"
              onClick={props.onCycleOverlay}
            >
              参考线：{CROP_OVERLAY_LABELS[props.cropOverlay]}（O）
            </Button>
          </Show>
        </EditAccordion>

        {/* White Balance */}
        <EditAccordion
          title="白平衡"
          open={wbOpen()}
          dirty={wbDirty()}
          onToggle={() => setWbOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.wb = { ...defaultRecipe().wb };
            })
          }
          actions={
            <Toggle pressed={props.eyedropperActive} onChange={() => props.onToggleEyedropper()}>
              <Icon name="color-picker" size={13} />
              <span>吸管（W）</span>
            </Toggle>
          }
        >
          <div class="edit-wb-row">
            <span class="edit-wb-row-label">预设</span>
            <Select
              size="sm"
              wrapClass="edit-wb-select"
              aria-label="白平衡预设"
              value={props.recipe.wb.mode}
              options={WB_SELECT_OPTIONS}
              onChange={(v) => selectWbPreset(v as WbMode)}
            />
          </div>
          <ParameterSlider
            label="色温"
            value={props.recipe.wb.temp}
            min={2000}
            max={15000}
            step={50}
            defaultValue={5500}
            format={(v) => `${Math.round(v)} K`}
            trackTone="wb-temp"
            onInput={(v) =>
              updateRecipe((d) => {
                d.wb.mode =
                  Math.abs(v - 5500) < 1 && Math.abs(d.wb.tint) < 1 ? 'as_shot' : 'custom';
                d.wb.temp = v;
              })
            }
          />
          <ParameterSlider
            label="色调"
            value={props.recipe.wb.tint}
            min={-150}
            max={150}
            step={1}
            defaultValue={0}
            trackTone="wb-tint"
            onInput={(v) =>
              updateRecipe((d) => {
                d.wb.mode =
                  Math.abs(d.wb.temp - 5500) < 1 && Math.abs(v) < 1 ? 'as_shot' : 'custom';
                d.wb.tint = v;
              })
            }
          />
        </EditAccordion>

        {/* Tone */}
        <EditAccordion
          title="光影色调"
          open={toneOpen()}
          dirty={toneDirty()}
          onToggle={() => setToneOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.tone = { ...defaultRecipe().tone };
            })
          }
        >
          <ParameterSlider
            label="曝光"
            value={props.recipe.tone.exposure}
            min={-5}
            max={5}
            step={0.05}
            defaultValue={0}
            format={(v) => `${v >= 0 ? '+' : ''}${v.toFixed(2)} EV`}
            onShiftDblClick={() => void autoSingleParam('exposure', '曝光')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.exposure = v;
              })
            }
          />
          <ParameterSlider
            label="对比度"
            value={props.recipe.tone.contrast}
            min={-100}
            max={100}
            onShiftDblClick={() => void autoSingleParam('contrast', '对比度')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.contrast = v;
              })
            }
          />
          <ParameterSlider
            label="高光"
            value={props.recipe.tone.highlights}
            min={-100}
            max={100}
            onShiftDblClick={() => void autoSingleParam('highlights', '高光')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.highlights = v;
              })
            }
          />
          <ParameterSlider
            label="阴影"
            value={props.recipe.tone.shadows}
            min={-100}
            max={100}
            onShiftDblClick={() => void autoSingleParam('shadows', '阴影')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.shadows = v;
              })
            }
          />
          <ParameterSlider
            label="白色色阶"
            value={props.recipe.tone.whites}
            min={-100}
            max={100}
            onAltDrag={(active) => props.onThresholdMode(active ? 'whites' : 'none')}
            onShiftDblClick={() => void autoSingleParam('whites', '白色色阶')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.whites = v;
              })
            }
          />
          <ParameterSlider
            label="黑色色阶"
            value={props.recipe.tone.blacks}
            min={-100}
            max={100}
            onAltDrag={(active) => props.onThresholdMode(active ? 'blacks' : 'none')}
            onShiftDblClick={() => void autoSingleParam('blacks', '黑色色阶')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.tone.blacks = v;
              })
            }
          />
        </EditAccordion>

        {/* Tone Curve */}
        <EditAccordion
          title="色调曲线"
          open={curveOpen()}
          dirty={curveDirty()}
          onToggle={() => setCurveOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.curve = { ...defaultRecipe().curve };
            }, true)
          }
        >
          <ToneCurveEditor
            curve={props.recipe.curve}
            histogram={props.histogram}
            onChange={(nextCurve: CurveEdit, commit?: boolean) =>
              updateRecipe((d) => {
                d.curve = nextCurve;
              }, Boolean(commit))
            }
          />
        </EditAccordion>

        {/* Color */}
        <EditAccordion
          title="色彩"
          open={colorOpen()}
          dirty={colorDirty()}
          onToggle={() => setColorOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.color = { ...defaultRecipe().color };
            })
          }
        >
          <ParameterSlider
            label="自然饱和度"
            value={props.recipe.color.vibrance}
            min={-100}
            max={100}
            onShiftDblClick={() => void autoSingleParam('vibrance', '自然饱和度')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.color.vibrance = v;
              })
            }
          />
          <ParameterSlider
            label="饱和度"
            value={props.recipe.color.saturation}
            min={-100}
            max={100}
            onShiftDblClick={() => void autoSingleParam('saturation', '饱和度')}
            onInput={(v) =>
              updateRecipe((d) => {
                d.color.saturation = v;
              })
            }
          />
          <ParameterSlider
            label="胶片密度"
            value={props.recipe.color.density ?? 0}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.color.density = v;
              })
            }
          />
        </EditAccordion>

        {/* 8-Band HSL Color Mixer */}
        <EditAccordion
          title="混色器（HSL）"
          open={hslOpen()}
          dirty={hslDirty()}
          summary={hslSummary()}
          onToggle={() => setHslOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.hsl = defaultHsl();
            }, true)
          }
        >
          <div class="edit-hsl-swatches" role="radiogroup" aria-label="选择 HSL 颜色通道">
            <For each={HSL_COLORS}>
              {(item) => {
                const isSelected = () => activeHslColor() === item.key;
                const isDirty = () => !isHslChannelIdentity(props.recipe.hsl[item.key]);
                return (
                  <button
                    type="button"
                    role="radio"
                    aria-checked={isSelected()}
                    aria-label={`${item.label}色通道`}
                    data-testid={`hsl-swatch-${item.key}`}
                    class="edit-hsl-swatch-btn"
                    classList={{ active: isSelected() }}
                    title={`${item.label}色`}
                    onClick={() => setActiveHslColor(item.key)}
                  >
                    <span class="edit-hsl-swatch-dot" style={{ background: item.swatch }} />
                    <Show when={isDirty()}>
                      <span class="edit-hsl-swatch-dirty" aria-hidden="true" />
                    </Show>
                  </button>
                );
              }}
            </For>
          </div>
          <div class="edit-hsl-channel-head">
            <span>当前通道：{activeHslMeta().label}色</span>
            <Show when={!isHslChannelIdentity(props.recipe.hsl[activeHslColor()])}>
              <button
                type="button"
                class="edit-link-btn"
                onClick={() =>
                  updateRecipe((d) => {
                    d.hsl[activeHslColor()] = defaultHslChannel();
                  }, true)
                }
              >
                重置{activeHslMeta().label}色
              </button>
            </Show>
          </div>
          <ParameterSlider
            label="色相"
            value={props.recipe.hsl[activeHslColor()].h}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.hsl[activeHslColor()].h = v;
              })
            }
          />
          <ParameterSlider
            label="饱和度"
            value={props.recipe.hsl[activeHslColor()].s}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.hsl[activeHslColor()].s = v;
              })
            }
          />
          <ParameterSlider
            label="明亮度"
            value={props.recipe.hsl[activeHslColor()].l}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.hsl[activeHslColor()].l = v;
              })
            }
          />
        </EditAccordion>

        {/* Presence & 3-Way Color Grading */}
        <EditPresenceAndGrading recipe={props.recipe} updateRecipe={updateRecipe} />

        {/* Parametric Local Masks */}
        <EditAccordion
          title="局部蒙版"
          open={masksOpen()}
          dirty={masksDirty()}
          summary={masksSummary()}
          onToggle={() => {
            const nextOpen = !masksOpen();
            setMasksOpen(nextOpen);
            if (nextOpen && props.recipe.masks.length > 0) {
              const valid = props.recipe.masks.some((m) => m.id === props.selectedMaskId);
              if (!valid) props.onSelectMask?.(props.recipe.masks[0]!.id);
            }
          }}
          onReset={() => {
            updateRecipe((d) => {
              d.masks = [];
            }, true);
            props.onSelectMask?.(null);
          }}
        >
          <div class="edit-mask-add-grid" role="group" aria-label="新建局部蒙版">
            <button
              type="button"
              class="edit-mask-add-btn"
              data-testid="mask-add-linear"
              disabled={props.recipe.masks.length >= MAX_MASKS}
              onClick={() => addMask('linear')}
            >
              <Icon name="plus" size={11} />
              <span>线性</span>
            </button>
            <button
              type="button"
              class="edit-mask-add-btn"
              data-testid="mask-add-radial"
              disabled={props.recipe.masks.length >= MAX_MASKS}
              onClick={() => addMask('radial')}
            >
              <Icon name="plus" size={11} />
              <span>径向</span>
            </button>
            <button
              type="button"
              class="edit-mask-add-btn"
              data-testid="mask-add-luma"
              disabled={props.recipe.masks.length >= MAX_MASKS}
              onClick={() => addMask('luma_range')}
            >
              <Icon name="plus" size={11} />
              <span>亮度</span>
            </button>
            <button
              type="button"
              class="edit-mask-add-btn"
              data-testid="mask-add-color"
              disabled={props.recipe.masks.length >= MAX_MASKS}
              onClick={() => addMask('color_range')}
            >
              <Icon name="plus" size={11} />
              <span>颜色</span>
            </button>
          </div>

          <Show
            when={props.recipe.masks.length > 0}
            fallback={
              <p class="edit-mask-empty">
                添加线性渐变、径向渐变、亮度范围或颜色范围蒙版（最多 {MAX_MASKS} 层），支持叠加/减去/交集组合。
              </p>
            }
          >
            <div class="edit-mask-list" role="listbox" aria-label="蒙版图层列表">
              <For each={props.recipe.masks}>
                {(mask) => {
                  const isSel = () => selectedMask()?.id === mask.id;
                  return (
                    <div
                      class="edit-mask-row"
                      classList={{ selected: isSel(), disabled: !mask.enabled }}
                      data-testid={`mask-row-${mask.id}`}
                    >
                      <button
                        type="button"
                        class="edit-mask-icon-btn"
                        aria-label={mask.enabled ? `停用${mask.name}` : `启用${mask.name}`}
                        aria-pressed={mask.enabled}
                        onClick={() =>
                          updateRecipe((d) => {
                            const target = d.masks.find((item) => item.id === mask.id);
                            if (target) target.enabled = !target.enabled;
                          }, true)
                        }
                      >
                        <Icon name={mask.enabled ? 'eye' : 'eye-off'} size={13} />
                      </button>
                      <button
                        type="button"
                        class="edit-mask-select"
                        aria-selected={isSel()}
                        onClick={() => props.onSelectMask?.(mask.id)}
                      >
                        <span class="edit-mask-name">{mask.name}</span>
                        <span class="edit-mask-meta">
                          {mask.shapes.length} 形状{mask.invert ? ' · 反转' : ''}
                        </span>
                      </button>
                      <button
                        type="button"
                        class="edit-mask-icon-btn"
                        aria-label={`删除${mask.name}`}
                        onClick={() => removeMask(mask.id)}
                      >
                        <Icon name="trash" size={13} />
                      </button>
                    </div>
                  );
                }}
              </For>
            </div>

            <Show when={selectedMask()}>
              {(curMask) => (
                <div class="edit-mask-editor" data-testid="mask-editor">
                  <div class="edit-mask-toolbar">
                    <Toggle
                      pressed={Boolean(props.maskOverlayVisible)}
                      onChange={() => {
                        const target = curMask();
                        if (props.selectedMaskId !== target.id) {
                          props.onSelectMask?.(target.id);
                        }
                        props.onToggleMaskOverlay?.();
                      }}
                    >
                      <span>蒙版叠加（O）</span>
                    </Toggle>
                    <Toggle
                      pressed={curMask().invert}
                      onChange={() =>
                        mutateSelectedMask((m) => {
                          m.invert = !m.invert;
                        }, true)
                      }
                    >
                      <span>反转</span>
                    </Toggle>
                    <button
                      type="button"
                      class="edit-link-btn"
                      onClick={() =>
                        mutateSelectedMask((m) => {
                          m.adjustments = defaultMaskAdjustments();
                        }, true)
                      }
                    >
                      重置参数
                    </button>
                  </div>

                  <div class="edit-mask-shapes">
                    <For each={curMask().shapes}>
                      {(shape, idx) => (
                        <div class="edit-mask-shape-card">
                          <div class="edit-mask-shape-head">
                            <span class="edit-mask-shape-left">
                              <Show when={idx() > 0}>
                                <button
                                  type="button"
                                  class="edit-mask-op-chip"
                                  title="点击切换布尔运算（叠加 / 减去 / 交集）"
                                  onClick={() => cycleShapeOp(idx())}
                                >
                                  {maskOpLabel(shape.op)}
                                </button>
                              </Show>
                              <span>{maskShapeKindLabel(shape.kind)}</span>
                            </span>
                            <span class="edit-mask-shape-left">
                              <button
                                type="button"
                                class="edit-link-btn"
                                onClick={() =>
                                  mutateSelectedMask((m) => {
                                    const s = m.shapes[idx()];
                                    if (s) s.invert = !s.invert;
                                  }, true)
                                }
                              >
                                {shape.invert ? '已反转' : '反转'}
                              </button>
                              <Show when={curMask().shapes.length > 1}>
                                <button
                                  type="button"
                                  class="edit-mask-icon-btn"
                                  aria-label="移除该形状"
                                  onClick={() =>
                                    mutateSelectedMask((m) => {
                                      m.shapes.splice(idx(), 1);
                                    }, true)
                                  }
                                >
                                  <Icon name="x" size={12} />
                                </button>
                              </Show>
                            </span>
                          </div>

                          <Show when={shape.kind === 'radial'}>
                            <ParameterSlider
                              label="羽化"
                              value={shape.kind === 'radial' ? shape.feather : 50}
                              min={0}
                              max={100}
                              defaultValue={50}
                              format={(v) => `${Math.round(v)}`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'radial') s.feather = v;
                                })
                              }
                            />
                          </Show>

                          <Show when={shape.kind === 'luma_range'}>
                            <ParameterSlider
                              label="暗部下限"
                              value={shape.kind === 'luma_range' ? Math.round(shape.min * 100) : 0}
                              min={0}
                              max={100}
                              defaultValue={0}
                              format={(v) => `${Math.round(v)}%`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'luma_range') {
                                    s.min = Math.min(s.max, v / 100);
                                  }
                                })
                              }
                            />
                            <ParameterSlider
                              label="亮部上限"
                              value={shape.kind === 'luma_range' ? Math.round(shape.max * 100) : 45}
                              min={0}
                              max={100}
                              defaultValue={45}
                              format={(v) => `${Math.round(v)}%`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'luma_range') {
                                    s.max = Math.max(s.min, v / 100);
                                  }
                                })
                              }
                            />
                            <ParameterSlider
                              label="过渡羽化"
                              value={shape.kind === 'luma_range' ? Math.round(shape.feather * 100) : 15}
                              min={0}
                              max={50}
                              defaultValue={15}
                              format={(v) => `${Math.round(v)}%`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'luma_range') s.feather = v / 100;
                                })
                              }
                            />
                          </Show>

                          <Show when={shape.kind === 'color_range'}>
                            <ParameterSlider
                              label="目标色相"
                              value={shape.kind === 'color_range' ? Math.round(shape.hue) : 0}
                              min={0}
                              max={360}
                              defaultValue={0}
                              format={(v) => `${Math.round(v)}°`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'color_range') s.hue = v;
                                })
                              }
                            />
                            <ParameterSlider
                              label="色相宽度"
                              value={shape.kind === 'color_range' ? Math.round(shape.hue_width) : 30}
                              min={5}
                              max={180}
                              defaultValue={30}
                              format={(v) => `±${Math.round(v)}°`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'color_range') s.hue_width = v;
                                })
                              }
                            />
                            <ParameterSlider
                              label="最低饱和度"
                              value={shape.kind === 'color_range' ? Math.round(shape.min_sat * 100) : 12}
                              min={0}
                              max={100}
                              defaultValue={12}
                              format={(v) => `${Math.round(v)}%`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'color_range') s.min_sat = v / 100;
                                })
                              }
                            />
                          </Show>

                          <Show when={shape.kind === 'semantic'}>
                            <div class="edit-wb-row">
                              <span class="edit-wb-row-label">目标</span>
                              <Select
                                size="sm"
                                wrapClass="edit-wb-select"
                                aria-label="语义蒙版目标"
                                value={shape.kind === 'semantic' ? shape.target : 'subject'}
                                options={SEMANTIC_MASK_TARGETS.map((t) => ({
                                  value: t.value,
                                  label: t.label,
                                }))}
                                onChange={(v) =>
                                  mutateSelectedMask((m) => {
                                    const s = m.shapes[idx()];
                                    if (s && s.kind === 'semantic') {
                                      s.target = v as SemanticMaskTarget;
                                    }
                                  }, true)
                                }
                              />
                            </div>
                            <ParameterSlider
                              label="边缘羽化"
                              value={shape.kind === 'semantic' ? Math.round(shape.feather * 100) : 15}
                              min={0}
                              max={100}
                              defaultValue={15}
                              format={(v) => `${Math.round(v)}%`}
                              onInput={(v) =>
                                mutateSelectedMask((m) => {
                                  const s = m.shapes[idx()];
                                  if (s && s.kind === 'semantic') s.feather = v / 100;
                                })
                              }
                            />
                          </Show>
                        </div>
                      )}
                    </For>

                    <Show when={curMask().shapes.length < MAX_SHAPES_PER_MASK}>
                      <div class="edit-mask-sub-row">
                        <span class="edit-mask-sub-label">组合：</span>
                        <button
                          type="button"
                          class="edit-mask-op-chip"
                          onClick={() => addShapeToSelectedMask('luma_range', 'intersect')}
                        >
                          ∩ 亮度范围
                        </button>
                        <button
                          type="button"
                          class="edit-mask-op-chip"
                          onClick={() => addShapeToSelectedMask('color_range', 'intersect')}
                        >
                          ∩ 颜色范围
                        </button>
                        <button
                          type="button"
                          class="edit-mask-op-chip"
                          onClick={() => addShapeToSelectedMask('radial', 'subtract')}
                        >
                          − 径向减去
                        </button>
                      </div>
                    </Show>
                  </div>

                  <ParameterSlider
                    label="不透明度"
                    value={curMask().opacity}
                    min={0}
                    max={100}
                    defaultValue={100}
                    format={(v) => `${Math.round(v)}%`}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.opacity = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部曝光"
                    value={curMask().adjustments.exposure}
                    min={-4}
                    max={4}
                    step={0.05}
                    defaultValue={0}
                    format={(v) => `${v >= 0 ? '+' : ''}${v.toFixed(2)} EV`}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.exposure = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部对比度"
                    value={curMask().adjustments.contrast}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.contrast = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部高光"
                    value={curMask().adjustments.highlights}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.highlights = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部阴影"
                    value={curMask().adjustments.shadows}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.shadows = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部色温"
                    value={curMask().adjustments.temp}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.temp = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部色调"
                    value={curMask().adjustments.tint}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.tint = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部饱和度"
                    value={curMask().adjustments.saturation}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.saturation = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部色相"
                    value={curMask().adjustments.hue ?? 0}
                    min={-180}
                    max={180}
                    defaultValue={0}
                    format={(v) => `${v >= 0 ? '+' : ''}${Math.round(v)}°`}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.hue = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部清晰度"
                    value={curMask().adjustments.clarity}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.clarity = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部去雾"
                    value={curMask().adjustments.dehaze ?? 0}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.dehaze = v;
                      })
                    }
                  />
                  <ParameterSlider
                    label="局部纹理"
                    value={curMask().adjustments.texture ?? 0}
                    min={-100}
                    max={100}
                    onInput={(v) =>
                      mutateSelectedMask((m) => {
                        m.adjustments.texture = v;
                      })
                    }
                  />
                </div>
              )}
            </Show>
          </Show>
        </EditAccordion>

        {/* Detail & Denoise */}
        <EditAccordion
          title="细节与降噪"
          open={detailOpen()}
          dirty={detailDirty()}
          onToggle={() => setDetailOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.detail = { ...defaultRecipe().detail };
            })
          }
        >
          <div class="edit-denoise-engine">
            <span class="edit-denoise-engine-label">降噪引擎</span>
            <Segmented
              size="sm"
              role="radiogroup"
              label="降噪引擎"
              value={props.recipe.detail.denoise_mode === 'ai' ? 'ai' : 'fast'}
              options={[
                { value: 'fast', label: '快速小波' },
                { value: 'ai', label: 'AI 深度' },
              ]}
              onChange={(mode) => {
                const nextMode = mode === 'ai' ? 'ai' : 'fast';
                updateRecipe((d) => {
                  d.detail.denoise_mode = nextMode;
                  // Backend canonicalizes denoise_mode back to 'fast' when both chroma & luma are 0.
                  if (nextMode === 'ai' && d.detail.chroma <= 0 && d.detail.luma <= 0) {
                    d.detail.chroma = 25;
                    d.detail.luma = 35;
                  }
                }, true);
              }}
            />
          </div>
          <Show when={props.recipe.detail.denoise_mode === 'ai'}>
            <div
              class="edit-ai-denoise-status"
              classList={{
                'is-ready': aiDenoiseReady(),
                'is-fallback': Boolean(aiPacks()) && !aiDenoiseReady(),
              }}
            >
              <span class="edit-ai-denoise-text">{aiDenoiseStatusCopy().text}</span>
              <Show when={aiDenoiseStatusCopy().linkLabel && props.onOpenAiSettings}>
                <button
                  type="button"
                  class="edit-ai-denoise-link"
                  onClick={() => props.onOpenAiSettings?.()}
                >
                  {aiDenoiseStatusCopy().linkLabel}
                </button>
              </Show>
            </div>
          </Show>
          <ParameterSlider
            label="去杂色（彩噪）"
            value={props.recipe.detail.chroma}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) =>
              updateRecipe((d) => {
                d.detail.chroma = v;
              })
            }
          />
          <ParameterSlider
            label="明度降噪"
            value={props.recipe.detail.luma}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) =>
              updateRecipe((d) => {
                d.detail.luma = v;
              })
            }
          />
          <ParameterSlider
            label="细节保留"
            value={props.recipe.detail.detail}
            min={0}
            max={100}
            defaultValue={50}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) =>
              updateRecipe((d) => {
                d.detail.detail = v;
              })
            }
          />
          <ParameterSlider
            label="锐化"
            value={props.recipe.detail.sharpness}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) =>
              updateRecipe((d) => {
                d.detail.sharpness = v;
              })
            }
          />
          <ParameterSlider
            label="锐化蒙版"
            value={props.recipe.detail.sharpness_mask}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) =>
              updateRecipe((d) => {
                d.detail.sharpness_mask = v;
              })
            }
          />
        </EditAccordion>

        {/* Vignette, Film Grain & Camera Calibration */}
        <EditEffectsAndCalibration recipe={props.recipe} updateRecipe={updateRecipe} />

        {/* Non-destructive Super-Resolution */}
        <EditAccordion
          title="超分辨率放大"
          open={superResOpen()}
          dirty={srDirty()}
          summary={srSummary()}
          onToggle={() => setSuperResOpen((v) => !v)}
          onReset={() => {
            if (srScale() !== 1) props.onRequestSuperRes?.(1);
          }}
        >
          <div class="edit-sr-control" data-testid="edit-super-res-control">
            <Segmented
              size="sm"
              role="radiogroup"
              label="超分辨率倍率"
              value={String(srScale()) as '1' | '2' | '4'}
              onChange={(val) => {
                if (props.superResBusy) return;
                const next = (val === '4' ? 4 : val === '2' ? 2 : 1) as SuperResScale;
                if (next === srScale()) return;
                props.onRequestSuperRes?.(next);
              }}
              options={[
                { value: '1', label: '关闭', disabled: !!props.superResBusy },
                {
                  value: '2',
                  label: '2×',
                  disabled: !!props.superResBusy || !sr2Status().allowed,
                  title: sr2Status().reason || '启用 2× 无损超分辨率（自动缓存于应用内部目录，不生成副本文件）',
                },
                {
                  value: '4',
                  label: '4×',
                  disabled: !!props.superResBusy || !sr4Status().allowed,
                  title: sr4Status().reason || '启用 4× 无损超分辨率（自动缓存于应用内部目录，不生成副本文件）',
                },
              ]}
            />
            <div
              class="edit-sr-dims"
              title={
                props.recipe.geometry.crop && srScale() > 1
                  ? '导出时将按当前裁剪区域同比例放大'
                  : undefined
              }
            >
              <Show
                when={srSourceDims()}
                fallback={<span>正在读取原始尺寸…</span>}
              >
                {(dims) => (
                  <Show
                    when={srScale() > 1}
                    fallback={
                      <>
                        <span>
                          原图 {dims().w} × {dims().h}
                        </span>
                        <span class="edit-sr-dims-mp">
                          ({((dims().w * dims().h) / 1_000_000).toFixed(1)} MP)
                        </span>
                      </>
                    }
                  >
                    <span>
                      {dims().w} × {dims().h} →
                    </span>
                    <span class="edit-sr-dims-target">
                      {dims().w * srScale()} × {dims().h * srScale()}
                    </span>
                    <span class="edit-sr-dims-mp">
                      ({((dims().w * srScale() * dims().h * srScale()) / 1_000_000).toFixed(1)} MP)
                    </span>
                  </Show>
                )}
              </Show>
            </div>
            <div
              class="edit-sr-meta"
              classList={{
                'is-ready': srEngineStatus().tone === 'ready',
                'is-warn': srEngineStatus().tone === 'warn',
              }}
            >
              <span class="edit-sr-engine-dot" aria-hidden="true" />
              <div class="edit-sr-meta-body">
                <span>{srEngineStatus().text}</span>
                <Show when={srEngineStatus().linkLabel && props.onOpenAiSettings}>
                  <button
                    type="button"
                    class="edit-sr-meta-link"
                    onClick={() => props.onOpenAiSettings?.()}
                  >
                    {srEngineStatus().linkLabel}
                  </button>
                </Show>
              </div>
            </div>
            <Show when={srLimitNote()}>
              {(note) => <p class="edit-sr-limit-note">{note()}</p>}
            </Show>
          </div>
        </EditAccordion>

        {/* Lens Optics */}
        <EditAccordion
          title="镜头光学"
          open={opticsOpen()}
          dirty={opticsDirty()}
          summary={opticalInfo()?.lens_profile?.display_name}
          onToggle={() => setOpticsOpen((v) => !v)}
          onReset={() =>
            updateRecipe((d) => {
              d.optics = { ...defaultRecipe().optics };
            })
          }
        >
          <Show when={opticalInfo()?.lens_profile}>
            {(profile) => (
              <div class="edit-lens-profile-meta" title={`已匹配：${profile().display_name}`}>
                <span>已匹配：{profile().display_name}</span>
              </div>
            )}
          </Show>
          <Checkbox
            checked={props.recipe.optics.enabled}
            onChange={(checked) =>
              updateRecipe((d) => {
                d.optics.enabled = checked;
              })
            }
          >
            启用镜头几何与暗角校正
          </Checkbox>
          <Checkbox
            checked={props.recipe.optics.tca_enabled}
            onChange={(checked) =>
              updateRecipe((d) => {
                d.optics.enabled = d.optics.enabled || checked;
                d.optics.tca_enabled = checked;
              })
            }
          >
            消除横向色差（紫边）
          </Checkbox>
          <ParameterSlider
            label="畸变校正"
            value={props.recipe.optics.distortion}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.optics.enabled = true;
                d.optics.distortion = v;
              })
            }
          />
          <ParameterSlider
            label="暗角补偿"
            value={props.recipe.optics.vignetting}
            min={-100}
            max={100}
            onInput={(v) =>
              updateRecipe((d) => {
                d.optics.enabled = true;
                d.optics.vignetting = v;
              })
            }
          />
        </EditAccordion>
      </div>

      {/* Bottom Sticky Footer (Streamlined: Presets, Snapshots & Copy/Paste live in Left Rail) */}
      <footer class="edit-panel-footer">
        <div class="edit-footer-tools">
          <Button
            size="sm"
            variant="secondary"
            icon="layout-columns"
            class={props.splitBeforeAfter ? 'is-active' : undefined}
            aria-pressed={props.splitBeforeAfter}
            title="分屏前后对比（Y · 按住 \ 快速看原图）"
            onClick={props.onToggleSplit}
          >
            前后对比
          </Button>
          <Button
            size="sm"
            variant="ghost"
            icon="restore"
            class="edit-reset-all-btn"
            disabled={!dirty()}
            title="将全部调色与几何参数归零至原始状态"
            onClick={() => props.onResetAll()}
          >
            全部复位
          </Button>
        </div>
        <div class="edit-footer-primary">
          <Button
            size="sm"
            variant="ghost"
            icon="arrow-back-up"
            disabled={!props.sessionDirty}
            title="还原至进入本次编辑前的状态"
            onClick={() => props.onDiscardSession?.()}
          >
            还原本次
          </Button>
          <Button
            size="sm"
            variant="secondary"
            icon="export"
            title="导出成片（Ctrl+Shift+E）"
            onClick={() => props.onSaveWork?.()}
          >
            导出成片
          </Button>
          <Button
            size="sm"
            variant="primary"
            icon="check"
            title="收起编辑面板（已自动保存 · E）"
            onClick={() => (props.onFinish ? props.onFinish() : props.onClose())}
          >
            完成
          </Button>
        </div>
      </footer>
    </aside>
  );
}
