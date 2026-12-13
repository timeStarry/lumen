import { For, Show, createMemo, createResource, createSignal } from 'solid-js';
import { execute } from './api';
import Icon from './Icon';
import { Button, IconButton } from './ui';
import { exposureParameters } from './inspector-metadata';
import {
  histogramPath,
  imageRequestKey,
  type Asset,
  type ColorLabel,
  type Flag,
  type Histogram,
} from './model';
import { COLOR_LABEL_NAMES } from './undo';
import { FLAG_LABELS } from './library/photo-scope';

const CULL_COLORS: Array<Exclude<ColorLabel, 'none'>> = ['red', 'yellow', 'green', 'blue'];

/**
 * Immersive bottom culling dock: keeps 100% horizontal photo width while placing
 * progress, keep/reject flags, rating stars, color labels, filmstrip toggle, and finish
 * action within one calm horizontal bar.
 */
export function CullBar(props: {
  asset: Asset;
  total: number;
  seen: number;
  picks?: number;
  rejects?: number;
  problem: string;
  partial: boolean;
  onRetry: () => void;
  busy: boolean;
  stripVisible?: boolean;
  hasStrip?: boolean;
  onToggleStrip?: () => void;
  onFlag: (flag: Flag) => void;
  onRate: (rating: number) => void;
  onColorLabel?: (color: ColorLabel) => void;
  onFinish: () => void;
  pulse?: 'rate' | 'flag';
  position?: number;
}) {
  const [hoverRating, setHoverRating] = createSignal(0);
  return (
    <aside
      class={`cull-panel cull-bar${props.pulse ? ` pulse pulse-${props.pulse}` : ''}`}
      aria-label="选片面板"
    >
      <div class="cull-bar-section cull-bar-meta">
        <div class="cull-status" role="status" aria-live="polite">
          <CullStatus asset={props.asset} position={props.position} total={props.total} />
        </div>
        <span class="cull-bar-sep" aria-hidden="true" />
        <span class="cull-bar-seen">
          已看 {props.seen} / {props.total}
        </span>
        <Show
          when={props.picks !== undefined && props.rejects !== undefined}
          fallback={
            <Show when={props.problem} fallback={<span role="status">正在核对标记…</span>}>
              <Button size="sm" variant="ghost" title={props.problem} onClick={props.onRetry}>
                重试核对
              </Button>
            </Show>
          }
        >
          <Show when={props.partial}><span>已载入</span></Show>
          <span class="count-pick">
            <Icon name="flag-check" size={14} />
            {props.picks} 留用
          </span>
          <span class="count-reject">
            <Icon name="flag-x" size={14} />
            {props.rejects} 淘汰
          </span>
        </Show>
      </div>
      <div class="cull-bar-section cull-bar-controls">
        <div class="cull-bar-flags">
          <button
            type="button"
            class={`cull-key pick ${props.asset.flag === 'pick' ? 'on' : ''}`}
            aria-pressed={props.asset.flag === 'pick'}
            disabled={props.busy}
            onClick={() => props.onFlag(props.asset.flag === 'pick' ? 'none' : 'pick')}
          >
            <Icon name="flag-check" size={14} />
            留用<kbd>P</kbd>
          </button>
          <button
            type="button"
            class={`cull-key reject ${props.asset.flag === 'reject' ? 'on' : ''}`}
            aria-pressed={props.asset.flag === 'reject'}
            disabled={props.busy}
            onClick={() => props.onFlag(props.asset.flag === 'reject' ? 'none' : 'reject')}
          >
            <Icon name="flag-x" size={14} />
            淘汰<kbd>X</kbd>
          </button>
        </div>
        <span class="cull-bar-sep" aria-hidden="true" />
        <div
          class="cull-bar-stars"
          role="group"
          aria-label="评级"
          onMouseLeave={() => setHoverRating(0)}
        >
          <For each={[1, 2, 3, 4, 5]}>
            {(value) => (
              <button
                type="button"
                class="cull-bar-star"
                classList={{
                  on: hoverRating() ? value <= hoverRating() : value <= props.asset.rating,
                }}
                aria-label={`评为 ${value} 星`}
                aria-pressed={value === props.asset.rating}
                title={`${value} 星`}
                disabled={props.busy}
                onMouseEnter={() => setHoverRating(value)}
                onFocus={() => setHoverRating(value)}
                onBlur={() => setHoverRating(0)}
                onClick={() => props.onRate(value === props.asset.rating ? 0 : value)}
              >
                <Icon name="star" size={15} />
              </button>
            )}
          </For>
        </div>
        <Show when={props.onColorLabel}>
          <span class="cull-bar-sep" aria-hidden="true" />
          <div class="cull-bar-colors" role="group" aria-label="色标">
            <For each={CULL_COLORS}>
              {(color) => (
                <button
                  type="button"
                  class={`cull-color-btn${props.asset.color_label === color ? ' on' : ''}`}
                  aria-label={`设为${COLOR_LABEL_NAMES[color]}`}
                  aria-pressed={props.asset.color_label === color}
                  title={COLOR_LABEL_NAMES[color]}
                  disabled={props.busy}
                  onClick={() =>
                    props.onColorLabel!(props.asset.color_label === color ? 'none' : color)
                  }
                >
                  <span class="cull-color-dot" data-color={color} />
                </button>
              )}
            </For>
          </div>
        </Show>
      </div>
      <div class="cull-bar-section cull-bar-end">
        <Button size="sm" variant="primary" icon="checks" disabled={props.busy} onClick={() => props.onFinish()}>
          完成选片
        </Button>
      </div>
    </aside>
  );
}

/**
 * Culling side panel: what decides keep or reject at a glance (histogram, exposure,
 * camera) and the marks themselves, with progress through the frozen queue.
 */
export default function CullPanel(props: {
  asset: Asset;
  total: number;
  seen: number;
  picks: number;
  rejects: number;
  busy: boolean;
  onFlag: (flag: Flag) => void;
  onRate: (rating: number) => void;
  onFinish: () => void;
  /** The last mark's kind while its confirmation plays. */
  pulse?: 'rate' | 'flag';
  /** 1-based position in the queue; undefined while the queue loads. */
  position?: number;
}) {
  // The service answers from its histogram memory for photos already seen.
  const [histogram] = createResource(
    () => imageRequestKey(props.asset),
    (key) =>
      execute<Histogram>('asset.histogram', { id: JSON.parse(key).id }).catch(() => undefined),
  );
  const ceiling = createMemo(() => {
    const h = histogram();
    return h ? Math.max(...h.red, ...h.green, ...h.blue, 1) : 1;
  });
  const exposure = createMemo(() => exposureParameters(props.asset.metadata));
  const details = createMemo(() =>
    [
      ['相机', props.asset.metadata.Camera || props.asset.metadata.Model],
      ['镜头', props.asset.metadata.Lens],
      ['拍摄', props.asset.captured_at?.replace('T', ' ').slice(0, 16)],
      [
        '尺寸',
        props.asset.width && props.asset.height
          ? `${props.asset.width} × ${props.asset.height}`
          : '',
      ],
    ].filter((row): row is [string, string] => !!row[1]),
  );
  const seenShare = () => (props.total ? (props.seen / props.total) * 100 : 0);
  return (
    <aside
      class={`cull-panel${props.pulse ? ` pulse pulse-${props.pulse}` : ''}`}
      aria-label="选片面板"
    >
      <div class="cull-status" role="status" aria-live="polite">
        <CullStatus asset={props.asset} position={props.position} total={props.total} />
      </div>
      <div class="cull-progress">
        <div class="cull-progress-line">
          <span>
            已看 {props.seen} / {props.total}
          </span>
          <span class="cull-progress-track" aria-hidden="true">
            <span style={{ width: `${seenShare()}%` }} />
          </span>
        </div>
        <div class="cull-counts">
          <span class="count-pick">
            <Icon name="flag-check" size={14} />
            {props.picks} 留用
          </span>
          <span class="count-reject">
            <Icon name="flag-x" size={14} />
            {props.rejects} 淘汰
          </span>
          <Button size="sm" variant="primary" icon="checks" onClick={() => props.onFinish()}>
            完成选片
          </Button>
        </div>
      </div>
      <div class="cull-panel-name">
        <strong title={props.asset.filename}>{props.asset.filename}</strong>
        <span>{props.asset.extension.toUpperCase()}</span>
      </div>
      <div class="cull-panel-scroll">
        <div class="cull-histogram" aria-busy={histogram.loading}>
          <Show
            when={histogram()}
            fallback={<span>{histogram.loading ? '正在计算直方图…' : '直方图不可用'}</span>}
          >
            {(h) => (
              <svg
                viewBox="0 0 255 80"
                preserveAspectRatio="none"
                role="img"
                aria-label="RGB 直方图"
              >
                <path class="hist-red" d={histogramPath(h().red, ceiling())} />
                <path class="hist-green" d={histogramPath(h().green, ceiling())} />
                <path class="hist-blue" d={histogramPath(h().blue, ceiling())} />
              </svg>
            )}
          </Show>
        </div>
        <dl class="cull-exposure" aria-label="曝光参数">
          <For each={exposure()}>
            {(field) => (
              <div>
                <dt>{field.label}</dt>
                <dd>{field.value || '—'}</dd>
              </div>
            )}
          </For>
        </dl>
        <dl class="cull-details">
          <For each={details()}>
            {([label, value]) => (
              <>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </>
            )}
          </For>
        </dl>
      </div>
      <div class="cull-keys">
        <div class="cull-flag-keys">
          <button
            class={`cull-key pick ${props.asset.flag === 'pick' ? 'on' : ''}`}
            aria-pressed={props.asset.flag === 'pick'}
            disabled={props.busy}
            onClick={() => props.onFlag(props.asset.flag === 'pick' ? 'none' : 'pick')}
          >
            <Icon name="flag-check" size={14} />
            留用<kbd>P</kbd>
          </button>
          <button
            class={`cull-key reject ${props.asset.flag === 'reject' ? 'on' : ''}`}
            aria-pressed={props.asset.flag === 'reject'}
            disabled={props.busy}
            onClick={() => props.onFlag(props.asset.flag === 'reject' ? 'none' : 'reject')}
          >
            <Icon name="flag-x" size={14} />
            淘汰<kbd>X</kbd>
          </button>
        </div>
        <div class="cull-stars" role="group" aria-label="评级">
          <For each={[1, 2, 3, 4, 5]}>
            {(value) => (
              <button
                class={value <= props.asset.rating ? 'on' : ''}
                aria-label={`评为 ${value} 星`}
                aria-pressed={value === props.asset.rating}
                disabled={props.busy}
                onClick={() => props.onRate(value === props.asset.rating ? 0 : value)}
              >
                ★
              </button>
            )}
          </For>
        </div>
      </div>
    </aside>
  );
}

/** Position, stars and flag of the photo on screen: the confirmation that a mark landed. */
export function CullStatus(props: { asset: Asset; position?: number; total: number }) {
  return (
    <>
      <span class="cull-status-position">
        {props.position === undefined ? '队列载入中…' : `${props.position} / ${props.total}`}
      </span>
      <span class="cull-status-stars" aria-label={`${props.asset.rating} 星`}>
        <For each={[1, 2, 3, 4, 5]}>
          {(value) => <i class={value <= props.asset.rating ? 'on' : ''}>★</i>}
        </For>
      </span>
      <span class={`cull-status-flag ${props.asset.flag || 'none'}`}>
        <Show when={props.asset.flag === 'pick'}>
          <Icon name="flag-check" size={12} />
        </Show>
        <Show when={props.asset.flag === 'reject'}>
          <Icon name="flag-x" size={12} />
        </Show>
        {FLAG_LABELS[props.asset.flag ?? 'none']}
      </span>
    </>
  );
}
