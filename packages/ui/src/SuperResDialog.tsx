import { Show, createMemo, createSignal, onCleanup, onMount } from 'solid-js';
import {
  AI_PACKS_CHANGED_EVENT,
  cancelSuperRes,
  desktop,
  execute,
  runSuperRes,
  type AiPacksSnapshot,
  type SuperResFormat,
  type SuperResOutputMode,
  type SuperResProgressEvent,
  type SuperResResponse,
} from './api';
import Icon from './Icon';
import { errorMessage, type Asset } from './model';
import { Badge, Banner, Button, Dialog, Field, Progress, Segmented } from './ui';
import './SuperResDialog.css';

const MAX_SR_EDGE = 16384;
const MAX_SR_PIXELS = 150_000_000;

function formatMegapixels(w: number, h: number): string {
  const mp = (w * h) / 1_000_000;
  return mp >= 10 ? `${mp.toFixed(1)} MP` : `${mp.toFixed(2)} MP`;
}

export default function SuperResDialog(props: {
  asset: Asset;
  onClose: () => void;
  onCompleted: (response: SuperResResponse) => void;
  onOpenAiSettings?: () => void;
}) {
  const [scale, setScale] = createSignal<2 | 4>(2);
  const [format, setFormat] = createSignal<SuperResFormat>('jpg');
  const [outputMode, setOutputMode] = createSignal<SuperResOutputMode>('alongside');
  const [packs, setPacks] = createSignal<AiPacksSnapshot | null>(null);
  const [resolvedAsset, setResolvedAsset] = createSignal<Asset>(props.asset);
  const [running, setRunning] = createSignal(false);
  const [cancelling, setCancelling] = createSignal(false);
  const [progress, setProgress] = createSignal<SuperResProgressEvent | null>(null);
  const [error, setError] = createSignal('');
  let activeJobId = '';

  onMount(() => {
    void execute<AiPacksSnapshot>('ai.packs.list', { verify: false, implemented_only: true })
      .then((snap) => setPacks(snap))
      .catch(() => undefined);
    const onPacksChanged = (ev: Event) => {
      const detail = (ev as CustomEvent<AiPacksSnapshot>).detail;
      if (detail) setPacks(detail);
    };
    window.addEventListener(AI_PACKS_CHANGED_EVENT, onPacksChanged);
    onCleanup(() => window.removeEventListener(AI_PACKS_CHANGED_EVENT, onPacksChanged));
    // Fetch full dimensions if opened from Gallery on an uninspected photo
    if (!props.asset.width || !props.asset.height) {
      void execute<Asset>('asset.get', { id: props.asset.id })
        .then((fresh) => setResolvedAsset(fresh))
        .catch(() => undefined);
    }
  });

  const effectiveSourceDims = createMemo(() => {
    const src = resolvedAsset();
    const rawW = src.width || 0;
    const rawH = src.height || 0;
    if (!rawW || !rawH) return { w: 0, h: 0 };
    const rot = src.edit?.geometry?.rotate_90 ?? 0;
    const baseW = rot === 90 || rot === 270 ? rawH : rawW;
    const baseH = rot === 90 || rot === 270 ? rawW : rawH;
    const crop = src.edit?.geometry?.crop ?? src.crop;
    if (crop) {
      return {
        w: Math.max(1, Math.round(baseW * crop.width)),
        h: Math.max(1, Math.round(baseH * crop.height)),
      };
    }
    return { w: baseW, h: baseH };
  });

  const targetDims = createMemo(() => {
    const s = effectiveSourceDims();
    const factor = scale();
    return { w: s.w * factor, h: s.h * factor };
  });

  const exceedsBounds = createMemo(() => {
    const t = targetDims();
    if (!t.w || !t.h) return false;
    return t.w > MAX_SR_EDGE || t.h > MAX_SR_EDGE || t.w * t.h > MAX_SR_PIXELS;
  });

  const activePack = createMemo(() => {
    const packId = scale() === 4 ? 'sr-4x' : 'sr-2x';
    return packs()?.packs.find((p) => p.id === packId) ?? null;
  });

  const aiModelReady = createMemo(() => {
    const snap = packs();
    const pack = activePack();
    return Boolean(
      snap?.runtime.runtime_available &&
        pack &&
        pack.status === 'installed' &&
        pack.active_engine.startsWith('onnx:'),
    );
  });

  const fallbackReason = createMemo(() => {
    const snap = packs();
    const pack = activePack();
    if (!snap) return '检测引擎状态…';
    if (!snap.runtime.runtime_available && pack?.status !== 'installed') {
      return `未安装 ONNX 运行库与 ${scale()}× 模型`;
    }
    if (!snap.runtime.runtime_available) return '未检测到 ONNX 运行库';
    if (pack?.status === 'corrupted') return '模型校验异常，请重新导入';
    return `未安装 ${scale()}× 模型`;
  });

  const previewFilename = createMemo(() => {
    const stem = props.asset.filename.replace(/\.[^.]+$/, '') || 'photo';
    const file = `${stem}_SR${scale()}x.${format()}`;
    return outputMode() === 'subfolder' ? `SuperRes/${file}` : file;
  });

  const isRemote = createMemo(() => Boolean(props.asset.source_key));

  async function handleStart(event: SubmitEvent) {
    event.preventDefault();
    if (running() || exceedsBounds() || isRemote()) return;
    setError('');
    setRunning(true);
    const jobId = `sr-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    activeJobId = jobId;
    setProgress({
      job_id: jobId,
      asset_id: props.asset.id,
      phase: 'decode',
      completed_tiles: 0,
      total_tiles: 1,
      percent: 2,
      engine: aiModelReady() ? `onnx:sr-${scale()}x` : 'builtin:lanczos_detail',
      execution_provider: aiModelReady() ? packs()?.runtime.provider || 'CPU' : 'builtin',
    });
    try {
      const response = await runSuperRes(
        {
          job_id: jobId,
          id: props.asset.id,
          scale: scale(),
          format: format(),
          quality: 95,
          color_space: 'preserve',
          apply_edits: true,
          output_mode: outputMode(),
          subfolder_name: 'SuperRes',
        },
        (ev) => setProgress(ev),
      );
      props.onCompleted(response);
    } catch (err) {
      const msg = errorMessage(err);
      if (msg.includes('E_CANCELLED') || msg.includes('已取消')) {
        setError('已取消本次超分辨率处理。');
      } else {
        setError(msg || '超分辨率处理失败，请重试。');
      }
    } finally {
      activeJobId = '';
      setCancelling(false);
      setRunning(false);
    }
  }

  function handleCancel() {
    if (running() && activeJobId) {
      if (cancelling()) return;
      setCancelling(true);
      void cancelSuperRes(activeJobId);
      return;
    }
    props.onClose();
  }

  return (
    <Dialog
      title="超分辨率放大"
      subtitle="应用当前无损编辑与裁剪，生成独立高分辨率副本，绝不修改原片。"
      width={500}
      busy={running()}
      onClose={handleCancel}
      footer={
        <>
          <Button
            variant={running() ? 'secondary' : 'ghost'}
            disabled={cancelling()}
            onClick={handleCancel}
          >
            {cancelling() ? '正在取消…' : running() ? '取消处理' : '取消'}
          </Button>
          <Button
            type="submit"
            form="super-res-dialog-form"
            variant="primary"
            icon="sparkles"
            disabled={running() || exceedsBounds() || isRemote()}
            busy={running()}
          >
            {running() ? '处理中…' : aiModelReady() ? '开始 AI 超分' : '开始高清放大'}
          </Button>
        </>
      }
    >
      <form id="super-res-dialog-form" class="sr-dialog-form" onSubmit={(e) => void handleStart(e)}>
        {/* 1. Source -> Target Resolution Preview Card */}
        <div class="sr-preview-card" data-testid="sr-preview-card">
          <div class="sr-preview-head">
            <span class="sr-source-name" title={props.asset.filename}>
              {props.asset.filename}
            </span>
            <div class="sr-source-badges">
              <Show when={props.asset.kind === 'raw'}>
                <Badge>RAW 原片</Badge>
              </Show>
              <Show when={props.asset.has_edits || props.asset.crop}>
                <Badge tone="info">含无损编辑</Badge>
              </Show>
            </div>
          </div>
          <Show
            when={effectiveSourceDims().w > 0 && effectiveSourceDims().h > 0}
            fallback={<p class="sr-dims-unknown">正在读取原始尺寸…</p>}
          >
            <div class="sr-dims-row">
              <span class="sr-dim-src">
                <span>
                  {effectiveSourceDims().w} × {effectiveSourceDims().h}
                </span>
                <small>{formatMegapixels(effectiveSourceDims().w, effectiveSourceDims().h)}</small>
              </span>
              <Icon name="arrow-right" size={16} class="sr-dim-arrow" />
              <span class="sr-dim-dst" classList={{ 'is-limit': exceedsBounds() }}>
                <span>
                  {targetDims().w} × {targetDims().h}
                </span>
                <small>{formatMegapixels(targetDims().w, targetDims().h)}</small>
              </span>
            </div>
          </Show>
        </div>

        {/* 2. Conditional Safety Bounds / Remote Warning */}
        <Show when={isRemote()}>
          <Banner
            tone="warn"
            message="远端图库照片暂不支持原地超分"
            detail="请先将原片下载至本地图片库后再执行超分辨率放大。"
          />
        </Show>
        <Show when={!isRemote() && exceedsBounds()}>
          <Banner
            tone="warn"
            message={`${scale()}× 输出超过安全上限（16384 px / 150 MP）`}
            detail="请改用 2× 倍率或先裁剪画面，防止内存占用过高。"
          />
        </Show>
        <Show when={error()}>
          <Banner tone="error" message={error()} onClose={() => setError('')} />
        </Show>

        {/* 3. Honest Engine Status Row */}
        <div class="sr-engine-row" data-testid="sr-engine-row">
          <div class="sr-engine-meta">
            <Show
              when={aiModelReady()}
              fallback={
                <>
                  <Badge tone="neutral">内置高精度放大</Badge>
                  <span class="sr-engine-detail">
                    Lanczos3 + 边缘细节重构（{fallbackReason()}）
                  </span>
                </>
              }
            >
              <Badge tone="pick" icon="sparkles">
                本地 AI · ONNX {packs()?.runtime.provider || 'CPU'}
              </Badge>
              <span class="sr-engine-detail">Real-ESRGAN x{scale()}（离线分块推理）</span>
            </Show>
          </div>
          <Show when={!aiModelReady() && props.onOpenAiSettings}>
            <Button
              size="sm"
              variant="ghost"
              disabled={running()}
              onClick={() => {
                props.onClose();
                props.onOpenAiSettings?.();
              }}
            >
              导入 AI 模型 →
            </Button>
          </Show>
        </div>

        {/* 4. 3 Restrained Controls */}
        <Field label="放大倍率">
          {() => (
            <Segmented
              size="sm"
              label="超分辨率放大倍率"
              value={String(scale())}
              options={[
                { value: '2', label: '2×（推荐）' },
                { value: '4', label: '4×' },
              ]}
              onChange={(v) => !running() && setScale(v === '4' ? 4 : 2)}
            />
          )}
        </Field>

        <Field label="输出格式">
          {() => (
            <Segmented
              size="sm"
              label="超分辨率输出格式"
              value={format()}
              options={[
                { value: 'jpg', label: 'JPEG · 95%' },
                { value: 'png', label: 'PNG 无损' },
                { value: 'tiff', label: 'TIFF 母版' },
              ]}
              onChange={(v) => !running() && setFormat(v as SuperResFormat)}
            />
          )}
        </Field>

        <Field label="保存位置">
          {() => (
            <Segmented
              size="sm"
              label="超分辨率保存位置"
              value={outputMode()}
              options={[
                { value: 'alongside', label: '原片同目录' },
                { value: 'subfolder', label: '子文件夹（SuperRes/）' },
              ]}
              onChange={(v) => !running() && setOutputMode(v as SuperResOutputMode)}
            />
          )}
        </Field>

        {/* 5. Output Filename Preview OR Determinate Tile Progress Card */}
        <Show
          when={running() && progress()}
          fallback={
            <div class="sr-output-preview">
              <span>输出副本</span>
              <code>{previewFilename()}</code>
              <Show when={desktop}>
                <small>完成后自动入库并紧邻原片</small>
              </Show>
            </div>
          }
        >
          {(prog) => (
            <div class="sr-progress-card" role="status" aria-live="polite">
              <div class="sr-progress-head">
                <span>
                  {prog().phase === 'decode'
                    ? '正在解码原片与应用无损配方…'
                    : prog().phase === 'encode'
                      ? '正在编码写入并注册图库…'
                      : `正在分块处理… ${prog().completed_tiles} / ${prog().total_tiles} 块`}
                </span>
                <code>{prog().percent}%</code>
              </div>
              <Progress value={prog().percent / 100} label="超分辨率处理进度" />
              <div class="sr-progress-foot">
                引擎：
                {prog().engine.startsWith('onnx:')
                  ? `本地 ONNX AI（${prog().execution_provider}）`
                  : '内置高精度放大（Lanczos3 + 边缘细节重构）'}
              </div>
            </div>
          )}
        </Show>
      </form>
    </Dialog>
  );
}
