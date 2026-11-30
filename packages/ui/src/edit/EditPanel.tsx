import { For, Show, createEffect, createMemo, createSignal } from 'solid-js';
import { execute } from '../api';
import Icon from '../Icon';
import type { Asset, Crop, PairVariant } from '../model';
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
  defaultRecipe,
  extractSections,
  isIdentityRecipe,
  readRecipeClipboard,
  writeRecipeClipboard,
  type AspectPresetKey,
  type EditPreset,
  type EditRecipe,
  type EditSection,
  type EditSnapshot,
  type WbMode,
} from './recipe';
import type { LiveHistogram, ThresholdMode } from './webgl-engine';
import './EditPanel.css';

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

function SliderRow(props: {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  defaultValue?: number;
  format?: (v: number) => string;
  trackClass?: string;
  onInput: (v: number) => void;
  onAltDrag?: (active: boolean) => void;
}) {
  const def = () => props.defaultValue ?? 0;
  const formatted = () =>
    props.format
      ? props.format(props.value)
      : props.value > 0
        ? `+${Math.round(props.value)}`
        : `${Math.round(props.value)}`;
  const isDirty = () => Math.abs(props.value - def()) > 1e-3;

  return (
    <div class="edit-slider-row">
      <div class="edit-slider-head">
        <span
          class="edit-slider-label"
          classList={{ dirty: isDirty() }}
          title="双击复位"
          onDblClick={() => props.onInput(def())}
        >
          {props.label}
        </span>
        <span
          class="edit-slider-val"
          title="双击复位"
          onDblClick={() => props.onInput(def())}
        >
          {formatted()}
        </span>
      </div>
      <input
        type="range"
        class={`edit-slider-input ${props.trackClass || ''}`}
        aria-label={props.label}
        min={props.min}
        max={props.max}
        step={props.step ?? 1}
        value={props.value}
        onPointerDown={(e) => {
          if (e.altKey) props.onAltDrag?.(true);
        }}
        onPointerUp={() => props.onAltDrag?.(false)}
        onPointerCancel={() => props.onAltDrag?.(false)}
        onBlur={() => props.onAltDrag?.(false)}
        onInput={(e) => props.onInput(Number(e.currentTarget.value))}
      />
    </div>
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
  variants?: PairVariant[];
  onSwitchVariant?: (variantId: string) => void;
  onChangeRecipe: (next: EditRecipe) => void;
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
}) {
  const [opticsOpen, setOpticsOpen] = createSignal(false);
  const [popover, setPopover] = createSignal<'none' | 'presets' | 'snapshots' | 'paste'>('none');
  const [presets, setPresets] = createSignal<EditPreset[]>([]);
  const [snapshots, setSnapshots] = createSignal<EditSnapshot[]>([]);
  const [newPresetName, setNewPresetName] = createSignal('');
  const [newSnapshotName, setNewSnapshotName] = createSignal('');
  const [pasteSections, setPasteSections] = createSignal<EditSection[]>([...DEFAULT_SYNC_SECTIONS]);
  const [hasClipboard, setHasClipboard] = createSignal(Boolean(readRecipeClipboard()));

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

  createEffect(() => {
    props.asset.id;
    if (popover() === 'snapshots') void loadSnapshots();
  });

  async function loadPresets() {
    try {
      const list = await execute<EditPreset[]>('edit.preset.list', {});
      setPresets(list);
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

  function updateRecipe(mutator: (draft: EditRecipe) => void) {
    const next: EditRecipe = {
      version: 1,
      geometry: {
        ...props.recipe.geometry,
        crop: props.recipe.geometry.crop ? { ...props.recipe.geometry.crop } : null,
      },
      optics: { ...props.recipe.optics },
      wb: { ...props.recipe.wb },
      tone: { ...props.recipe.tone },
      color: { ...props.recipe.color },
      detail: { ...props.recipe.detail },
    };
    mutator(next);
    props.onChangeRecipe(next);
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
    } catch {
      props.onNotify?.('保存预设失败');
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
    const name = newSnapshotName().trim() || `快照 ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
    try {
      await execute('edit.snapshot.create', {
        asset_id: props.asset.id,
        name,
        source: 'user',
      });
      setNewSnapshotName('');
      await loadSnapshots();
      props.onNotify?.(`已保存快照「${name}」`);
    } catch {
      props.onNotify?.('保存快照失败');
    }
  }

  async function restoreSnapshot(snap: EditSnapshot) {
    try {
      const updated = await execute<Asset>('edit.snapshot.restore', { id: snap.id });
      props.onChangeRecipe(updated.edit ?? defaultRecipe());
      setPopover('none');
      props.onNotify?.(`已恢复快照「${snap.name}」`);
    } catch {
      props.onNotify?.('恢复快照失败');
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
      <div class="edit-panel-header">
        <div class="edit-panel-title-wrap">
          <Icon name="adjustments-horizontal" size={16} />
          <h2 class="edit-panel-title">编辑</h2>
          <span class="edit-target-badge" title="当前编辑目标文件">
            {props.asset.extension.toUpperCase()}
          </span>
          <Show when={props.saving}>
            <span class="edit-saving-dot" aria-label="正在保存" />
          </Show>
        </div>
        <button
          type="button"
          class="edit-icon-btn"
          aria-label="关闭编辑面板"
          title="关闭编辑面板（E）"
          onClick={props.onClose}
        >
          <Icon name="close" size={15} />
        </button>
      </div>

      <Show when={props.variants && props.variants.length === 2}>
        <div class="edit-variant-bar" role="group" aria-label="切换编辑源文件">
          <span class="edit-variant-label">编辑目标</span>
          <div class="edit-variant-pills">
            <For each={props.variants}>
              {(v) => (
                <button
                  type="button"
                  class="edit-chip"
                  classList={{ active: v.id === props.asset.id }}
                  onClick={() => props.onSwitchVariant?.(v.id)}
                >
                  {v.extension.toUpperCase()}
                </button>
              )}
            </For>
          </div>
        </div>
      </Show>

      <Show when={props.asset.external_xmp_advanced}>
        <div class="edit-xmp-notice">
          <Icon name="info" size={13} />
          <span>检测到外部 XMP 高级曲线/蒙版，Lumen 将完整保留不覆盖</span>
        </div>
      </Show>

      {/* Compact Live 76px Histogram */}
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
        <svg class="edit-hist-svg" viewBox="0 0 256 64" preserveAspectRatio="none" aria-label="实时直方图">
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

      <div class="edit-panel-scroll">
        {/* Geometry / Crop & Straighten */}
        <section class="edit-section" aria-label="裁剪与旋转">
          <div class="edit-section-head">
            <span>裁剪与旋转</span>
            <div class="edit-section-actions">
              <button
                type="button"
                class="edit-chip"
                classList={{ active: props.cropActive }}
                aria-pressed={props.cropActive}
                title="进入/退出裁剪模式（R）"
                onClick={props.onToggleCrop}
              >
                <Icon name="crop" size={13} />
                <span>{props.cropActive ? '完成裁剪' : '裁剪（R）'}</span>
              </button>
              <button
                type="button"
                class="edit-link-btn"
                onClick={() =>
                  updateRecipe((d) => {
                    d.geometry = { ...defaultRecipe().geometry };
                  })
                }
              >
                重置
              </button>
            </div>
          </div>

          <div class="edit-preset-grid" role="group" aria-label="裁切画幅比例">
            <For each={CROP_ASPECT_PRESETS}>
              {(p) => (
                <button
                  type="button"
                  class="edit-chip"
                  classList={{ active: (props.recipe.geometry.aspect_preset || 'free') === p.key }}
                  onClick={() => selectAspectPreset(p.key)}
                >
                  {p.label}
                </button>
              )}
            </For>
            <button
              type="button"
              class="edit-chip"
              title="切换横竖比例（X）"
              onClick={props.onSwapAspect}
            >
              横/竖
            </button>
          </div>

          <SliderRow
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

          <div class="edit-tool-row">
            <button
              type="button"
              class="edit-chip"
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
              class="edit-chip"
              title="向左旋转 90°"
              onClick={() => rotate90(270)}
            >
              -90°
            </button>
            <button
              type="button"
              class="edit-chip"
              title="向右旋转 90°"
              onClick={() => rotate90(90)}
            >
              +90°
            </button>
            <button
              type="button"
              class="edit-chip"
              classList={{ active: props.recipe.geometry.flip_h }}
              title="水平翻转"
              onClick={() => updateRecipe((d) => { d.geometry.flip_h = !d.geometry.flip_h; })}
            >
              水平翻转
            </button>
            <button
              type="button"
              class="edit-chip"
              classList={{ active: props.recipe.geometry.flip_v }}
              title="垂直翻转"
              onClick={() => updateRecipe((d) => { d.geometry.flip_v = !d.geometry.flip_v; })}
            >
              垂直翻转
            </button>
          </div>

          <Show when={props.cropActive}>
            <div class="edit-tool-row">
              <button
                type="button"
                class="edit-chip"
                title="切换构图辅助线（O）"
                onClick={props.onCycleOverlay}
              >
                参考线：{CROP_OVERLAY_LABELS[props.cropOverlay]}（O）
              </button>
            </div>
          </Show>
        </section>

        {/* White Balance */}
        <section class="edit-section" aria-label="白平衡">
          <div class="edit-section-head">
            <span>白平衡</span>
            <div class="edit-section-actions">
              <button
                type="button"
                class="edit-chip"
                classList={{ active: props.eyedropperActive }}
                aria-pressed={props.eyedropperActive}
                title="白平衡中性灰吸管（W）"
                onClick={props.onToggleEyedropper}
              >
                吸管（W）
              </button>
              <select
                class="edit-select"
                aria-label="白平衡预设"
                value={props.recipe.wb.mode}
                onChange={(e) => selectWbPreset(e.currentTarget.value as WbMode)}
              >
                <For each={WB_PRESETS}>
                  {(p) => <option value={p.mode}>{p.label}</option>}
                </For>
              </select>
            </div>
          </div>
          <SliderRow
            label="色温"
            value={props.recipe.wb.temp}
            min={2000}
            max={15000}
            step={50}
            defaultValue={5500}
            format={(v) => `${Math.round(v)} K`}
            trackClass="track-wb-temp"
            onInput={(v) =>
              updateRecipe((d) => {
                d.wb.mode = Math.abs(v - 5500) < 1 && Math.abs(d.wb.tint) < 1 ? 'as_shot' : 'custom';
                d.wb.temp = v;
              })
            }
          />
          <SliderRow
            label="色调"
            value={props.recipe.wb.tint}
            min={-150}
            max={150}
            step={1}
            defaultValue={0}
            trackClass="track-wb-tint"
            onInput={(v) =>
              updateRecipe((d) => {
                d.wb.mode = Math.abs(d.wb.temp - 5500) < 1 && Math.abs(v) < 1 ? 'as_shot' : 'custom';
                d.wb.tint = v;
              })
            }
          />
        </section>

        {/* Tone */}
        <section class="edit-section" aria-label="光影色调">
          <div class="edit-section-head">
            <span>光影色调</span>
            <button
              type="button"
              class="edit-link-btn"
              onClick={() => updateRecipe((d) => { d.tone = { ...defaultRecipe().tone }; })}
            >
              重置
            </button>
          </div>
          <SliderRow
            label="曝光"
            value={props.recipe.tone.exposure}
            min={-5}
            max={5}
            step={0.05}
            defaultValue={0}
            format={(v) => `${v >= 0 ? '+' : ''}${v.toFixed(2)} EV`}
            onInput={(v) => updateRecipe((d) => { d.tone.exposure = v; })}
          />
          <SliderRow
            label="对比度"
            value={props.recipe.tone.contrast}
            min={-100}
            max={100}
            onInput={(v) => updateRecipe((d) => { d.tone.contrast = v; })}
          />
          <SliderRow
            label="高光"
            value={props.recipe.tone.highlights}
            min={-100}
            max={100}
            onInput={(v) => updateRecipe((d) => { d.tone.highlights = v; })}
          />
          <SliderRow
            label="阴影"
            value={props.recipe.tone.shadows}
            min={-100}
            max={100}
            onInput={(v) => updateRecipe((d) => { d.tone.shadows = v; })}
          />
          <SliderRow
            label="白色色阶"
            value={props.recipe.tone.whites}
            min={-100}
            max={100}
            onAltDrag={(active) => props.onThresholdMode(active ? 'whites' : 'none')}
            onInput={(v) => updateRecipe((d) => { d.tone.whites = v; })}
          />
          <SliderRow
            label="黑色色阶"
            value={props.recipe.tone.blacks}
            min={-100}
            max={100}
            onAltDrag={(active) => props.onThresholdMode(active ? 'blacks' : 'none')}
            onInput={(v) => updateRecipe((d) => { d.tone.blacks = v; })}
          />
        </section>

        {/* Color */}
        <section class="edit-section" aria-label="色彩">
          <div class="edit-section-head">
            <span>色彩</span>
            <button
              type="button"
              class="edit-link-btn"
              onClick={() => updateRecipe((d) => { d.color = { ...defaultRecipe().color }; })}
            >
              重置
            </button>
          </div>
          <SliderRow
            label="自然饱和度"
            value={props.recipe.color.vibrance}
            min={-100}
            max={100}
            onInput={(v) => updateRecipe((d) => { d.color.vibrance = v; })}
          />
          <SliderRow
            label="饱和度"
            value={props.recipe.color.saturation}
            min={-100}
            max={100}
            onInput={(v) => updateRecipe((d) => { d.color.saturation = v; })}
          />
        </section>

        {/* Detail & Denoise */}
        <section class="edit-section" aria-label="细节与降噪">
          <div class="edit-section-head">
            <span>细节与降噪</span>
            <button
              type="button"
              class="edit-link-btn"
              onClick={() => updateRecipe((d) => { d.detail = { ...defaultRecipe().detail }; })}
            >
              重置
            </button>
          </div>
          <SliderRow
            label="去杂色（彩噪）"
            value={props.recipe.detail.chroma}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) => updateRecipe((d) => { d.detail.chroma = v; })}
          />
          <SliderRow
            label="明度降噪"
            value={props.recipe.detail.luma}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) => updateRecipe((d) => { d.detail.luma = v; })}
          />
          <SliderRow
            label="细节保留"
            value={props.recipe.detail.detail}
            min={0}
            max={100}
            defaultValue={50}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) => updateRecipe((d) => { d.detail.detail = v; })}
          />
          <SliderRow
            label="锐化"
            value={props.recipe.detail.sharpness}
            min={0}
            max={100}
            defaultValue={0}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) => updateRecipe((d) => { d.detail.sharpness = v; })}
          />
          <SliderRow
            label="锐化蒙版"
            value={props.recipe.detail.sharpness_mask}
            min={0}
            max={100}
            defaultValue={25}
            format={(v) => `${Math.round(v)}`}
            onInput={(v) => updateRecipe((d) => { d.detail.sharpness_mask = v; })}
          />
        </section>

        {/* Collapsible Lens Optics */}
        <section class="edit-section" aria-label="镜头光学">
          <button
            type="button"
            class="edit-section-toggle"
            aria-expanded={opticsOpen()}
            onClick={() => setOpticsOpen((o) => !o)}
          >
            <span>镜头光学</span>
            <Icon name={opticsOpen() ? 'chevron-up' : 'chevron-down'} size={14} />
          </button>
          <Show when={opticsOpen()}>
            <div class="edit-optics-body">
              <label class="edit-check-row">
                <input
                  type="checkbox"
                  checked={props.recipe.optics.enabled}
                  onChange={(e) =>
                    updateRecipe((d) => {
                      d.optics.enabled = e.currentTarget.checked;
                    })
                  }
                />
                <span>启用镜头几何与暗角校正</span>
              </label>
              <label class="edit-check-row">
                <input
                  type="checkbox"
                  checked={props.recipe.optics.tca_enabled}
                  onChange={(e) =>
                    updateRecipe((d) => {
                      d.optics.enabled = d.optics.enabled || e.currentTarget.checked;
                      d.optics.tca_enabled = e.currentTarget.checked;
                    })
                  }
                />
                <span>消除横向色差（紫边）</span>
              </label>
              <SliderRow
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
              <SliderRow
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
            </div>
          </Show>
        </section>
      </div>

      {/* Popovers for Presets / Snapshots / Selective Paste */}
      <Show when={popover() !== 'none'}>
        <div class="edit-popover" role="dialog" aria-label="编辑辅助面板">
          <Show when={popover() === 'presets'}>
            <div class="edit-popover-head">
              <span>调色预设</span>
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>关闭</button>
            </div>
            <div class="edit-popover-form">
              <input
                type="text"
                class="edit-text-input"
                placeholder="输入新预设名称…"
                value={newPresetName()}
                onInput={(e) => setNewPresetName(e.currentTarget.value)}
                onKeyDown={(e) => e.key === 'Enter' && void savePreset()}
              />
              <button type="button" class="edit-chip active" onClick={() => void savePreset()}>
                保存当前
              </button>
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
                          props.onChangeRecipe(applySections(props.recipe, preset.recipe, preset.sections));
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
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>关闭</button>
            </div>
            <div class="edit-popover-form">
              <input
                type="text"
                class="edit-text-input"
                placeholder="快照名称（留空使用时间）"
                value={newSnapshotName()}
                onInput={(e) => setNewSnapshotName(e.currentTarget.value)}
                onKeyDown={(e) => e.key === 'Enter' && void createSnapshot()}
              />
              <button type="button" class="edit-chip active" onClick={() => void createSnapshot()}>
                新建快照
              </button>
            </div>
            <div class="edit-popover-list">
              <Show when={snapshots().length > 0} fallback={<p class="edit-empty">暂无版本快照</p>}>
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
              <button type="button" class="edit-link-btn" onClick={() => setPopover('none')}>关闭</button>
            </div>
            <div class="edit-section-checks">
              <For each={Object.keys(EDIT_SECTION_LABELS) as EditSection[]}>
                {(sec) => (
                  <label class="edit-check-row">
                    <input
                      type="checkbox"
                      checked={pasteSections().includes(sec)}
                      onChange={(e) => {
                        const checked = e.currentTarget.checked;
                        setPasteSections((prev) =>
                          checked ? [...new Set([...prev, sec])] : prev.filter((s) => s !== sec),
                        );
                      }}
                    />
                    <span>{EDIT_SECTION_LABELS[sec]}</span>
                  </label>
                )}
              </For>
            </div>
            <button
              type="button"
              class="edit-chip active"
              disabled={!hasClipboard() || !pasteSections().length}
              onClick={() => pasteRecipe(pasteSections())}
            >
              确认粘贴所选模块
            </button>
          </Show>
        </div>
      </Show>

      {/* Bottom Sticky Footer */}
      <div class="edit-panel-footer">
        <div class="edit-footer-row">
          <button
            type="button"
            class="edit-chip"
            classList={{ active: props.splitBeforeAfter }}
            title="分屏前后对比（按住 \ 快速看原图）"
            onClick={props.onToggleSplit}
          >
            前后对比
          </button>
          <button
            type="button"
            class="edit-chip"
            classList={{ active: popover() === 'presets' }}
            onClick={() => openPopover('presets')}
          >
            预设
          </button>
          <button
            type="button"
            class="edit-chip"
            classList={{ active: popover() === 'snapshots' }}
            onClick={() => openPopover('snapshots')}
          >
            快照
          </button>
        </div>
        <div class="edit-footer-row">
          <button type="button" class="edit-chip" onClick={copyRecipe}>
            <Icon name="copy" size={13} />
            <span>复制</span>
          </button>
          <button
            type="button"
            class="edit-chip"
            classList={{ active: popover() === 'paste' }}
            onClick={() => openPopover('paste')}
          >
            粘贴…
          </button>
          <button
            type="button"
            class="edit-chip danger"
            disabled={!dirty()}
            onClick={props.onResetAll}
          >
            全部复位
          </button>
        </div>
      </div>
    </aside>
  );
}
