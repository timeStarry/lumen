import { For, Show, createEffect, createMemo, createSignal, type JSX } from 'solid-js';
import { execute } from '../api';
import Icon from '../Icon';
import { errorMessage, type Asset, type Crop, type PairVariant } from '../model';
import {
  Badge,
  Button,
  Checkbox,
  IconButton,
  ParameterSlider,
  Segmented,
  Select,
  TextInput,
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
  DEFAULT_SYNC_SECTIONS,
  EDIT_SECTION_LABELS,
  WB_PRESETS,
  applySections,
  blendRecipes,
  defaultRecipe,
  extractSections,
  isCurveIdentity,
  isIdentityRecipe,
  normalizeRecipe,
  readRecipeClipboard,
  writeRecipeClipboard,
  type AspectPresetKey,
  type AutoEditResult,
  type AutoStyle,
  type CurveEdit,
  type EditPreset,
  type EditRecipe,
  type EditSection,
  type EditSnapshot,
  type OpticalAnalysisSummary,
  type WbMode,
} from './recipe';
import ToneCurveEditor from './ToneCurveEditor';
import type { LiveHistogram, ThresholdMode } from './webgl-engine';
import './EditPanel.css';

const WB_SELECT_OPTIONS = WB_PRESETS.map((p) => ({ value: p.mode, label: p.label }));
const DENOISE_MODE_OPTIONS: Array<{ value: 'fast' | 'ai'; label: string }> = [
  { value: 'fast', label: '快速小波' },
  { value: 'ai', label: 'AI 深度' },
];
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

function EditAccordion(props: {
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
  canUndo?: boolean;
  canRedo?: boolean;
  sessionDirty?: boolean;
  leftRailOpen?: boolean;
  onToggleLeftRail?: () => void;
  variants?: PairVariant[];
  onSwitchVariant?: (variantId: string) => void;
  onChangeRecipe: (
    next: EditRecipe,
    opts?: { commit?: boolean; label?: string; detail?: string },
  ) => void;
  onUndo?: () => void;
  onRedo?: () => void;
  onDiscardSession?: () => void;
  onSaveWork?: () => void;
  onEnsureSaved?: () => Promise<void>;
  onFinish?: () => void;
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
  const [detailOpen, setDetailOpen] = createSignal(false);
  const [opticsOpen, setOpticsOpen] = createSignal(false);
  const [variantMenuOpen, setVariantMenuOpen] = createSignal(false);

  // Milestone 2 / Phase 4: Intelligent auto-editing state with reversible per-module toggle feedback
  const [autoBusy, setAutoBusy] = createSignal(false);
  const [autoStyle, setAutoStyle] = createSignal<AutoStyle>('natural');
  const [autoStrength, setAutoStrength] = createSignal(80);
  const [activeAutoKeys, setActiveAutoKeys] = createSignal<Set<string>>(new Set());
  const autoPreSnapshots = new Map<string, EditRecipe>();
  const [autoBlendState, setAutoBlendState] = createSignal<{
    assetId: string;
    actions: string[];
    base: EditRecipe;
    target100: EditRecipe;
  } | null>(null);
  const [opticalInfo, setOpticalInfo] = createSignal<OpticalAnalysisSummary | null>(null);

  const [popover, setPopover] = createSignal<'none' | 'presets' | 'snapshots' | 'paste'>('none');
  const [presets, setPresets] = createSignal<EditPreset[]>([]);
  const [snapshots, setSnapshots] = createSignal<EditSnapshot[]>([]);
  const [newPresetName, setNewPresetName] = createSignal('');
  const [newSnapshotName, setNewSnapshotName] = createSignal('');
  const [pasteSections, setPasteSections] = createSignal<EditSection[]>([...DEFAULT_SYNC_SECTIONS]);
  const [hasClipboard, setHasClipboard] = createSignal(Boolean(readRecipeClipboard()));

  // Auto-expand Crop & Straighten section whenever crop mode becomes active (via R or toggle).
  createEffect(() => {
    if (props.cropActive) setCropOpen(true);
  });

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

  const variantOptions = createMemo(() =>
    (props.variants ?? []).map((v) => ({ value: v.id, label: v.extension.toUpperCase() })),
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
    return Math.abs(c.vibrance) > 0.5 || Math.abs(c.saturation) > 0.5;
  });
  const curveDirty = createMemo(() => !isCurveIdentity(props.recipe.curve));
  const detailDirty = createMemo(() => {
    const d = props.recipe.detail;
    return d.chroma > 0.5 || d.luma > 0.5 || d.sharpness > 0.5;
  });
  const opticsDirty = createMemo(() => {
    const o = props.recipe.optics;
    return o.enabled && (o.tca_enabled || Math.abs(o.distortion) > 0.5 || Math.abs(o.vignetting) > 0.5);
  });

  createEffect(() => {
    props.asset.id;
    setAutoBlendState(null);
    setActiveAutoKeys(new Set<string>());
    autoPreSnapshots.clear();
    setOpticalInfo(null);
    setVariantMenuOpen(false);
    if (popover() === 'snapshots') void loadSnapshots();
  });

  type AutoChipKey = 'all' | 'level' | 'wb' | 'tone_color' | 'denoise' | 'optics';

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

  function revertAutoKey(key: AutoChipKey) {
    const pre = autoPreSnapshots.get(key);
    const nextKeys = new Set(activeAutoKeys());
    nextKeys.delete(key);
    if (key === 'all') {
      nextKeys.clear();
      setAutoBlendState(null);
    } else {
      nextKeys.delete('all');
    }
    setActiveAutoKeys(nextKeys);
    autoPreSnapshots.delete(key);
    if (pre) {
      const reverted =
        key === 'all' ? pre : applySections(props.recipe, pre, sectionsForAutoKey(key));
      props.onChangeRecipe(reverted, {
        commit: true,
        label: `撤销自动${autoKeyLabel(key)}`,
      });
      props.onNotify?.(`已撤销自动${autoKeyLabel(key)}`);
    }
  }

  async function runAutoActions(
    actions: string[],
    opts?: { style?: AutoStyle; forceOptics?: boolean; chipKey?: AutoChipKey; allowToggleOff?: boolean },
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
    const existing = autoBlendState();
    const baseRecipe =
      existing && existing.assetId === assetId && opts?.allowToggleOff === false
        ? existing.base
        : props.recipe;
    if (!autoPreSnapshots.has(chipKey)) {
      autoPreSnapshots.set(chipKey, baseRecipe);
    }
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
        autoPreSnapshots.delete(chipKey);
        const firstReason = Object.values(res.skipped || {})[0];
        props.onNotify?.(firstReason || '当前画面已平衡，无需自动调整');
        return;
      }
      const effectiveStrength = autoStrength() === 0 ? 80 : autoStrength();
      if (autoStrength() === 0) setAutoStrength(effectiveStrength);
      const target100 = normalizeRecipe(res.recipe);
      setAutoBlendState({
        assetId,
        actions,
        base: baseRecipe,
        target100,
      });
      const nextKeys = new Set(activeAutoKeys());
      nextKeys.add(chipKey);
      if (chipKey === 'all') {
        if (res.applied_actions.includes('level')) nextKeys.add('level');
        if (res.applied_actions.includes('wb')) nextKeys.add('wb');
        if (res.applied_actions.includes('tone') || res.applied_actions.includes('color'))
          nextKeys.add('tone_color');
        if (res.applied_actions.includes('denoise')) nextKeys.add('denoise');
        if (res.applied_actions.includes('optics')) nextKeys.add('optics');
      }
      setActiveAutoKeys(nextKeys);
      const styleLabel = AUTO_STYLE_OPTIONS.find((s) => s.value === style)?.label ?? style;
      const blended = blendRecipes(baseRecipe, target100, effectiveStrength / 100);
      props.onChangeRecipe(blended, {
        commit: true,
        label: chipKey === 'all' ? `一键优化（${styleLabel}）` : `自动${autoKeyLabel(chipKey)}`,
        detail: `${Math.round(effectiveStrength)}%`,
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
      autoPreSnapshots.delete(chipKey);
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(
        detail ? `自动分析失败：${detail}` : '自动分析未完成，请稍后重试',
      );
    } finally {
      setAutoBusy(false);
    }
  }

  function handleAutoStrengthInput(nextStrength: number) {
    setAutoStrength(nextStrength);
    const state = autoBlendState();
    if (state && state.assetId === props.asset.id) {
      if (nextStrength === 0 && activeAutoKeys().size > 0) {
        setActiveAutoKeys(new Set<string>());
      }
      props.onChangeRecipe(blendRecipes(state.base, state.target100, nextStrength / 100), {
        label: '自动强度',
        detail: `${Math.round(nextStrength)}%`,
      });
    }
  }

  function handleAutoStyleChange(nextStyle: AutoStyle) {
    setAutoStyle(nextStyle);
    const state = autoBlendState();
    if (state && state.assetId === props.asset.id) {
      void runAutoActions(state.actions, { style: nextStyle, allowToggleOff: false });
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

  async function loadPresets() {
    try {
      const list = await execute<EditPreset[]>('edit.preset.list', {});
      setPresets(list.map((p) => ({ ...p, recipe: normalizeRecipe(p.recipe) })));
    } catch {
      setPresets([]);
    }
  }

  async function loadSnapshots() {
    try {
      const list = await execute<EditSnapshot[]>('edit.snapshot.list', {
        asset_id: props.asset.id,
      });
      setSnapshots(list);
    } catch {
      setSnapshots([]);
    }
  }

  function openPopover(kind: 'presets' | 'snapshots' | 'paste') {
    if (popover() === kind) {
      setPopover('none');
      return;
    }
    setPopover(kind);
    if (kind === 'presets') void loadPresets();
    if (kind === 'snapshots') void loadSnapshots();
    if (kind === 'paste') setHasClipboard(Boolean(readRecipeClipboard()));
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
      curve: {
        rgb: props.recipe.curve.rgb.map((p) => [p[0], p[1]]),
        red: props.recipe.curve.red.map((p) => [p[0], p[1]]),
        green: props.recipe.curve.green.map((p) => [p[0], p[1]]),
        blue: props.recipe.curve.blue.map((p) => [p[0], p[1]]),
      },
      color: { ...props.recipe.color },
      detail: { ...props.recipe.detail },
    };
    mutator(next);
    // Clear active auto highlights for manually overridden modules so users can re-trigger auto cleanly.
    if (activeAutoKeys().size > 0) {
      const nextKeys = new Set(activeAutoKeys());
      if (JSON.stringify(next.geometry) !== JSON.stringify(props.recipe.geometry)) {
        nextKeys.delete('level');
        nextKeys.delete('all');
      }
      if (JSON.stringify(next.wb) !== JSON.stringify(props.recipe.wb)) {
        nextKeys.delete('wb');
        nextKeys.delete('all');
      }
      if (
        JSON.stringify(next.tone) !== JSON.stringify(props.recipe.tone) ||
        JSON.stringify(next.color) !== JSON.stringify(props.recipe.color)
      ) {
        nextKeys.delete('tone_color');
        nextKeys.delete('all');
      }
      if (JSON.stringify(next.detail) !== JSON.stringify(props.recipe.detail)) {
        nextKeys.delete('denoise');
        nextKeys.delete('all');
      }
      if (JSON.stringify(next.optics) !== JSON.stringify(props.recipe.optics)) {
        nextKeys.delete('optics');
        nextKeys.delete('all');
      }
      if (nextKeys.size !== activeAutoKeys().size) {
        setActiveAutoKeys(nextKeys);
      }
    }
    props.onChangeRecipe(next, { commit });
  }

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

  function copyRecipe() {
    writeRecipeClipboard({
      recipe: props.recipe,
      sections: DEFAULT_SYNC_SECTIONS,
      sourceFilename: props.asset.filename,
    });
    setHasClipboard(true);
    props.onNotify?.('已复制调色参数（可在单张或批量工具栏粘贴）');
  }

  function pasteRecipe(sections: EditSection[]) {
    const clip = readRecipeClipboard();
    if (!clip) {
      props.onNotify?.('剪贴板中暂无已复制的调色参数');
      return;
    }
    const merged = applySections(props.recipe, clip.recipe, sections);
    props.onChangeRecipe(merged);
    setPopover('none');
    props.onNotify?.('已粘贴调色参数');
  }

  async function savePreset() {
    const name = newPresetName().trim();
    if (!name) return;
    try {
      await execute('edit.preset.save', {
        name,
        category: '自定义',
        recipe: extractSections(props.recipe, DEFAULT_SYNC_SECTIONS),
        sections: DEFAULT_SYNC_SECTIONS,
      });
      setNewPresetName('');
      await loadPresets();
      props.onNotify?.(`已保存预设「${name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `保存预设失败：${detail}` : '保存预设失败');
    }
  }

  async function deletePreset(id: string) {
    try {
      await execute('edit.preset.delete', { id });
      await loadPresets();
    } catch {
      /* ignore */
    }
  }

  async function createSnapshot() {
    const name =
      newSnapshotName().trim() ||
      `快照 ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
    try {
      await props.onEnsureSaved?.();
      await execute('edit.snapshot.create', {
        asset_id: props.asset.id,
        name,
        source: 'user',
      });
      setNewSnapshotName('');
      await loadSnapshots();
      props.onNotify?.(`已保存快照「${name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `保存快照失败：${detail}` : '保存快照失败');
    }
  }

  async function restoreSnapshot(snap: EditSnapshot) {
    try {
      const updated = await execute<Asset>('edit.snapshot.restore', { id: snap.id });
      props.onChangeRecipe(normalizeRecipe(updated.edit, updated.crop));
      setPopover('none');
      props.onNotify?.(`已恢复快照「${snap.name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `恢复快照失败：${detail}` : '恢复快照失败');
    }
  }

  async function deleteSnapshot(id: string) {
    try {
      await execute('edit.snapshot.delete', { id });
      await loadSnapshots();
    } catch {
      /* ignore */
    }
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
              title="点击切换配对的 RAW / JPG 源文件（各自独立保存无损配方）"
              onClick={() => setVariantMenuOpen((v) => !v)}
            >
              <span>{props.asset.extension.toUpperCase()}</span>
              <Icon name="chevron-down" size={11} />
            </button>
          </Show>
          <Show
            when={props.saving}
            fallback={
              <Show
                when={props.sessionDirty}
                fallback={
                  <Show when={dirty()}>
                    <span class="edit-save-state">已保存</span>
                  </Show>
                }
              >
                <span class="edit-save-state is-dirty">未保存</span>
              </Show>
            }
          >
            <span class="edit-save-state is-saving">保存中…</span>
          </Show>
        </div>
        <div class="edit-header-actions">
          <Show when={props.onToggleLeftRail}>
            <IconButton
              size="sm"
              icon="layout-sidebar"
              label={props.leftRailOpen ? '收起导航与历史栏' : '展开导航与历史栏'}
              pressed={props.leftRailOpen}
              onClick={() => props.onToggleLeftRail?.()}
            />
          </Show>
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
            label="关闭编辑面板"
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
            RAW 保留更高宽容度，JPG 为机身直出成片；可在「设置 → 外观与浏览」配置默认编辑目标。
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
            title="切换暗部溢出提示（J）"
            aria-label="暗部溢出提示"
            onClick={props.onToggleClipping}
          />
          <button
            type="button"
            class="edit-clip-tri right"
            classList={{
              active: props.clippingWarning,
              warn: Boolean(props.histogram?.highlightClipped),
            }}
            title="切换高光溢出提示（J）"
            aria-label="高光溢出提示"
            onClick={props.onToggleClipping}
          />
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

      {/* Intelligent Auto Bar (Explicit Auto Header + Reversible Toggle Chips + 60fps Strength) */}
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
                ? '已应用一键优化，再次点击可撤销'
                : '智能分析画面并一键自动优化光影、白平衡与降噪'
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
          <div class="edit-auto-strength">
            <ParameterSlider
              label="自动强度"
              value={autoStrength()}
              min={0}
              max={100}
              step={1}
              defaultValue={80}
              format={(v) => `${Math.round(v)}%`}
              onInput={handleAutoStrengthInput}
            />
          </div>
        </Show>
      </div>

      <div class="edit-panel-scroll">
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
              吸管（W）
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
          <div class="edit-row-between">
            <span class="edit-field-label">降噪引擎</span>
            <Segmented
              size="sm"
              role="radiogroup"
              label="降噪引擎模式"
              value={props.recipe.detail.denoise_mode}
              options={DENOISE_MODE_OPTIONS}
              onChange={(mode) =>
                updateRecipe((d) => {
                  d.detail.denoise_mode = mode;
                })
              }
            />
          </div>
          <Show when={props.recipe.detail.denoise_mode === 'ai'}>
            <div class="edit-lens-profile-meta">
              <span>可在「设置 → 智能与 AI」导入 NAFNet 模型包；未安装时自动回退内置小波降噪</span>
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
              <div class="edit-lens-profile-meta">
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

      {/* Popovers for Presets / Snapshots / Selective Paste */}
      <Show when={popover() !== 'none'}>
        <div class="edit-popover" role="dialog" aria-label="编辑辅助面板">
          <Show when={popover() === 'presets'}>
            <div class="edit-popover-head">
              <span>调色预设</span>
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>
                关闭
              </button>
            </div>
            <div class="edit-popover-form">
              <TextInput
                size="sm"
                wrapClass="edit-popover-input"
                placeholder="输入新预设名称…"
                value={newPresetName()}
                onInput={(e) => setNewPresetName(e.currentTarget.value)}
                onKeyDown={(e) => e.key === 'Enter' && void savePreset()}
              />
              <Button size="sm" variant="primary" onClick={() => void savePreset()}>
                保存当前
              </Button>
            </div>
            <div class="edit-popover-list">
              <Show when={presets().length > 0} fallback={<p class="edit-empty">暂无已保存预设</p>}>
                <For each={presets()}>
                  {(preset) => (
                    <div class="edit-list-item">
                      <button
                        type="button"
                        class="edit-list-main"
                        onClick={() => {
                          props.onChangeRecipe(
                            applySections(props.recipe, preset.recipe, preset.sections),
                          );
                          setPopover('none');
                          props.onNotify?.(`已应用预设「${preset.name}」`);
                        }}
                      >
                        {preset.name}
                      </button>
                      <button
                        type="button"
                        class="edit-link-btn"
                        aria-label={`删除预设 ${preset.name}`}
                        onClick={() => void deletePreset(preset.id)}
                      >
                        删除
                      </button>
                    </div>
                  )}
                </For>
              </Show>
            </div>
          </Show>

          <Show when={popover() === 'snapshots'}>
            <div class="edit-popover-head">
              <span>编辑快照</span>
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>
                关闭
              </button>
            </div>
            <div class="edit-popover-form">
              <TextInput
                size="sm"
                wrapClass="edit-popover-input"
                placeholder="快照名称（留空使用时间）"
                value={newSnapshotName()}
                onInput={(e) => setNewSnapshotName(e.currentTarget.value)}
                onKeyDown={(e) => e.key === 'Enter' && void createSnapshot()}
              />
              <Button size="sm" variant="primary" onClick={() => void createSnapshot()}>
                新建快照
              </Button>
            </div>
            <div class="edit-popover-list">
              <Show
                when={snapshots().length > 0}
                fallback={<p class="edit-empty">暂无版本快照</p>}
              >
                <For each={snapshots()}>
                  {(snap) => (
                    <div class="edit-list-item">
                      <button
                        type="button"
                        class="edit-list-main"
                        onClick={() => void restoreSnapshot(snap)}
                      >
                        {snap.name}
                      </button>
                      <button
                        type="button"
                        class="edit-link-btn"
                        aria-label={`删除快照 ${snap.name}`}
                        onClick={() => void deleteSnapshot(snap.id)}
                      >
                        删除
                      </button>
                    </div>
                  )}
                </For>
              </Show>
            </div>
          </Show>

          <Show when={popover() === 'paste'}>
            <div class="edit-popover-head">
              <span>选择性粘贴参数</span>
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>
                关闭
              </button>
            </div>
            <div class="edit-section-checks">
              <For each={Object.keys(EDIT_SECTION_LABELS) as EditSection[]}>
                {(sec) => (
                  <Checkbox
                    checked={pasteSections().includes(sec)}
                    onChange={(checked) =>
                      setPasteSections((prev) =>
                        checked ? [...new Set([...prev, sec])] : prev.filter((s) => s !== sec),
                      )
                    }
                  >
                    {EDIT_SECTION_LABELS[sec]}
                  </Checkbox>
                )}
              </For>
            </div>
            <Button
              size="sm"
              variant="primary"
              class="edit-full-btn"
              disabled={!hasClipboard() || !pasteSections().length}
              onClick={() => pasteRecipe(pasteSections())}
            >
              确认粘贴所选模块
            </Button>
          </Show>
        </div>
      </Show>

      {/* Bottom Sticky Footer */}
      <footer class="edit-panel-footer">
        <div class="edit-footer-grid">
          <Button
            size="sm"
            variant="secondary"
            icon="layout-columns"
            class={props.splitBeforeAfter ? 'is-active' : undefined}
            aria-pressed={props.splitBeforeAfter}
            title="分屏前后对比（按住 \ 快速看原图）"
            onClick={props.onToggleSplit}
          >
            对比
          </Button>
          <Button
            size="sm"
            variant="secondary"
            icon="bookmarks"
            class={popover() === 'presets' ? 'is-active' : undefined}
            onClick={() => openPopover('presets')}
          >
            预设
          </Button>
          <Button
            size="sm"
            variant="secondary"
            icon="bookmark"
            class={popover() === 'snapshots' ? 'is-active' : undefined}
            onClick={() => openPopover('snapshots')}
          >
            快照
          </Button>
        </div>
        <div class="edit-footer-grid">
          <Button size="sm" variant="secondary" icon="copy" onClick={copyRecipe}>
            复制
          </Button>
          <Button
            size="sm"
            variant="secondary"
            icon="clipboard"
            class={popover() === 'paste' ? 'is-active' : undefined}
            onClick={() => openPopover('paste')}
          >
            粘贴…
          </Button>
          <Button
            size="sm"
            variant="danger"
            icon="restore"
            disabled={!dirty()}
            onClick={() => {
              setActiveAutoKeys(new Set<string>());
              autoPreSnapshots.clear();
              setAutoBlendState(null);
              props.onResetAll();
            }}
          >
            复位
          </Button>
        </div>
        <div class="edit-footer-primary">
          <Button
            size="sm"
            variant="ghost"
            icon="arrow-back-up"
            disabled={!props.sessionDirty}
            title="放弃本次修改并还原至进入编辑前的状态"
            onClick={() => {
              setActiveAutoKeys(new Set<string>());
              autoPreSnapshots.clear();
              setAutoBlendState(null);
              props.onDiscardSession?.();
            }}
          >
            放弃
          </Button>
          <Button
            size="sm"
            variant="secondary"
            icon="export"
            title="另存作品（Ctrl+Shift+E）"
            onClick={() => props.onSaveWork?.()}
          >
            另存作品
          </Button>
          <Button
            size="sm"
            variant="primary"
            icon="check"
            title="保存编辑并退出（Ctrl+S 仅保存）"
            onClick={() => (props.onFinish ? props.onFinish() : props.onClose())}
          >
            完成
          </Button>
        </div>
      </footer>
    </aside>
  );
}
