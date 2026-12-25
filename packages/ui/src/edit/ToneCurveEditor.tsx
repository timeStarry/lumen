import { For, Show, createMemo, createSignal } from 'solid-js';
import {
  CURVE_PRESETS,
  buildCurveLut,
  canonicalizeCurvePoints,
  isCurveChannelIdentity,
  type CurveChannel,
  type CurveEdit,
  type CurvePoint,
} from './recipe';
import type { LiveHistogram } from './webgl-engine';
import './ToneCurveEditor.css';

const CHANNELS: Array<{ key: CurveChannel; label: string }> = [
  { key: 'rgb', label: 'RGB 主曲线' },
  { key: 'luma', label: '明度曲线（保色）' },
  { key: 'red', label: '红通道曲线' },
  { key: 'green', label: '绿通道曲线' },
  { key: 'blue', label: '蓝通道曲线' },
];

const VIEW = 200;
const PAD = 6;

function lutToSvgPath(lut: Float32Array): string {
  const parts: string[] = [];
  for (let i = 0; i <= 64; i++) {
    const idx = Math.min(255, Math.round((i / 64) * 255));
    const x = (idx / 255) * VIEW;
    const y = (1 - lut[idx]) * VIEW;
    parts.push(`${i === 0 ? 'M' : 'L'} ${x.toFixed(1)} ${y.toFixed(1)}`);
  }
  return parts.join(' ');
}

function histSilhouettePath(bins: number[]): string {
  if (!bins.length) return '';
  let max = 1;
  for (let i = 4; i < 252; i++) max = Math.max(max, bins[i] || 0);
  const parts = [`M 0 ${VIEW}`];
  for (let i = 0; i < 256; i += 4) {
    const v = Math.max(bins[i] || 0, bins[i + 1] || 0, bins[i + 2] || 0, bins[i + 3] || 0);
    const x = (i / 255) * VIEW;
    const y = VIEW - Math.min(VIEW * 0.85, (v / max) * VIEW * 0.85);
    parts.push(`L ${x.toFixed(1)} ${y.toFixed(1)}`);
  }
  parts.push(`L ${VIEW} ${VIEW} Z`);
  return parts.join(' ');
}

export default function ToneCurveEditor(props: {
  curve: CurveEdit;
  histogram: LiveHistogram | null;
  onChange: (next: CurveEdit, commit?: boolean) => void;
}) {
  const [channel, setChannel] = createSignal<CurveChannel>('rgb');
  const [dragIdx, setDragIdx] = createSignal<number | null>(null);
  const [hoverPoint, setHoverPoint] = createSignal<CurvePoint | null>(null);
  let svgRef!: SVGSVGElement;

  const activePoints = createMemo<CurvePoint[]>(() => {
    const raw = props.curve[channel()] ?? [];
    return raw.length >= 2 ? raw : [[0, 0], [1, 1]];
  });

  const activeLut = createMemo(() => buildCurveLut(props.curve[channel()]));
  const activePath = createMemo(() => lutToSvgPath(activeLut()));

  const histPath = createMemo(() => {
    const h = props.histogram;
    if (!h) return '';
    const ch = channel();
    const bins = ch === 'red' ? h.red : ch === 'green' ? h.green : ch === 'blue' ? h.blue : h.luma;
    return histSilhouettePath(bins);
  });

  function updateChannel(pts: CurvePoint[], commit = false) {
    const clean = canonicalizeCurvePoints(pts);
    props.onChange(
      {
        ...props.curve,
        [channel()]: clean,
      },
      commit,
    );
  }

  function svgCoordsRaw(e: PointerEvent): CurvePoint {
    const rect = svgRef.getBoundingClientRect();
    const padPxX = (PAD / (VIEW + PAD * 2)) * rect.width;
    const padPxY = (PAD / (VIEW + PAD * 2)) * rect.height;
    const innerW = Math.max(1, rect.width - padPxX * 2);
    const innerH = Math.max(1, rect.height - padPxY * 2);
    const nx = (e.clientX - rect.left - padPxX) / innerW;
    const ny = 1 - (e.clientY - rect.top - padPxY) / innerH;
    return [nx, ny];
  }

  function svgCoords(e: PointerEvent): CurvePoint {
    const [nx, ny] = svgCoordsRaw(e);
    return [Math.max(0, Math.min(1, nx)), Math.max(0, Math.min(1, ny))];
  }

  function handlePointerDown(e: PointerEvent) {
    if (e.button === 2) return;
    const [nx, ny] = svgCoords(e);
    const pts = activePoints().map((p): CurvePoint => [p[0], p[1]]);

    // Hit-test existing control points first (radius ~ 7% of canvas)
    let hit = -1;
    let bestDist = 0.075;
    for (let i = 0; i < pts.length; i++) {
      const d = Math.hypot(pts[i][0] - nx, pts[i][1] - ny);
      if (d < bestDist) {
        bestDist = d;
        hit = i;
      }
    }

    if (hit >= 0) {
      setDragIdx(hit);
      setHoverPoint(pts[hit]);
    } else if (pts.length < 16) {
      // Insert new control point at clicked position
      const clampedX = Math.max(0.02, Math.min(0.98, nx));
      let insertAt = pts.findIndex((p) => p[0] > clampedX);
      if (insertAt < 0) insertAt = pts.length;
      pts.splice(insertAt, 0, [clampedX, ny]);
      setDragIdx(insertAt);
      setHoverPoint([clampedX, ny]);
      updateChannel(pts, false);
    } else {
      return;
    }

    svgRef.setPointerCapture(e.pointerId);
    e.preventDefault();
  }

  function handlePointerMove(e: PointerEvent) {
    const idx = dragIdx();
    const [rawX, rawY] = svgCoordsRaw(e);
    if (idx === null) {
      if (rawX >= 0 && rawX <= 1 && rawY >= 0 && rawY <= 1) {
        const lutIdx = Math.max(0, Math.min(255, Math.round(rawX * 255)));
        setHoverPoint([rawX, activeLut()[lutIdx]]);
      } else {
        setHoverPoint(null);
      }
      return;
    }
    const pts = activePoints().map((p): CurvePoint => [p[0], p[1]]);
    if (idx >= pts.length) return;

    // Dragging an interior point far outside the box removes it cleanly
    if (
      idx > 0 &&
      idx < pts.length - 1 &&
      (rawX < -0.18 || rawX > 1.18 || rawY < -0.18 || rawY > 1.18)
    ) {
      pts.splice(idx, 1);
      setDragIdx(null);
      setHoverPoint(null);
      updateChannel(pts, true);
      return;
    }

    const minX = idx === 0 ? 0 : pts[idx - 1][0] + 0.02;
    const maxX = idx === pts.length - 1 ? 1 : pts[idx + 1][0] - 0.02;
    const nextX = Math.max(minX, Math.min(maxX, rawX));
    const nextY = Math.max(0, Math.min(1, rawY));
    pts[idx] = [nextX, nextY];
    setHoverPoint(pts[idx]);
    updateChannel(pts, false);
  }

  function handlePointerLeave() {
    if (dragIdx() === null) {
      setHoverPoint(null);
    }
  }

  function handlePointerUp(e: PointerEvent) {
    if (dragIdx() !== null) {
      setDragIdx(null);
      setHoverPoint(null);
      updateChannel(activePoints(), true);
    }
    if (svgRef.hasPointerCapture(e.pointerId)) {
      svgRef.releasePointerCapture(e.pointerId);
    }
  }

  function removePointAt(idx: number) {
    const pts = activePoints().map((p): CurvePoint => [p[0], p[1]]);
    if (idx <= 0 || idx >= pts.length - 1) {
      // Double-clicking an endpoint resets that endpoint to (0,0) or (1,1)
      if (idx === 0) pts[0] = [0, 0];
      else if (idx === pts.length - 1) pts[pts.length - 1] = [1, 1];
    } else {
      pts.splice(idx, 1);
    }
    updateChannel(pts, true);
  }

  const channelDirty = (ch: CurveChannel) => !isCurveChannelIdentity(props.curve[ch]);

  function matchesPreset(presetPts: CurvePoint[]): boolean {
    const target = canonicalizeCurvePoints(presetPts);
    const current = props.curve[channel()] ?? [];
    if (target.length === 0 && current.length === 0) return true;
    if (target.length !== current.length) return false;
    return target.every(
      (pt, i) => Math.abs(pt[0] - current[i][0]) < 0.008 && Math.abs(pt[1] - current[i][1]) < 0.008,
    );
  }

  return (
    <div class="tone-curve-wrap" data-testid="tone-curve-editor">
      <div class="tone-curve-head">
        <div class="tone-curve-channels" role="radiogroup" aria-label="曲线通道">
          <For each={CHANNELS}>
            {(ch) => (
              <button
                type="button"
                role="radio"
                aria-checked={channel() === ch.key}
                aria-label={ch.label}
                title={ch.label}
                class="tone-curve-ch-btn"
                classList={{ active: channel() === ch.key, dirty: channelDirty(ch.key) }}
                onClick={() => setChannel(ch.key)}
              >
                <span class={`tone-curve-dot ${ch.key}`} />
              </button>
            )}
          </For>
        </div>
        <Show
          when={hoverPoint()}
          fallback={
            <Show when={channelDirty(channel())}>
              <button
                type="button"
                class="edit-link-btn"
                onClick={() => updateChannel([], true)}
              >
                重置通道
              </button>
            </Show>
          }
        >
          {(pt) => (
            <span class="tone-curve-readout">
              {Math.round(pt()[0] * 255)} → {Math.round(pt()[1] * 255)}
            </span>
          )}
        </Show>
      </div>

      <div class="tone-curve-canvas">
        <svg
          ref={svgRef}
          class="tone-curve-svg"
          viewBox={`${-PAD} ${-PAD} ${VIEW + PAD * 2} ${VIEW + PAD * 2}`}
          aria-label="色调曲线画布"
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
          onPointerLeave={handlePointerLeave}
          onContextMenu={(e) => e.preventDefault()}
        >
          <Show when={histPath()}>
            <path class="tone-curve-hist" d={histPath()} />
          </Show>
          <line class="tone-curve-grid" x1={VIEW * 0.25} y1={0} x2={VIEW * 0.25} y2={VIEW} />
          <line class="tone-curve-grid" x1={VIEW * 0.5} y1={0} x2={VIEW * 0.5} y2={VIEW} />
          <line class="tone-curve-grid" x1={VIEW * 0.75} y1={0} x2={VIEW * 0.75} y2={VIEW} />
          <line class="tone-curve-grid" x1={0} y1={VIEW * 0.25} x2={VIEW} y2={VIEW * 0.25} />
          <line class="tone-curve-grid" x1={0} y1={VIEW * 0.5} x2={VIEW} y2={VIEW * 0.5} />
          <line class="tone-curve-grid" x1={0} y1={VIEW * 0.75} x2={VIEW} y2={VIEW * 0.75} />
          <line class="tone-curve-diag" x1={0} y1={VIEW} x2={VIEW} y2={0} />

          {/* Ghost curves for other active channels */}
          <For each={CHANNELS.filter((c) => c.key !== channel() && channelDirty(c.key))}>
            {(other) => (
              <path
                class={`tone-curve-path ghost ${other.key}`}
                d={lutToSvgPath(buildCurveLut(props.curve[other.key]))}
              />
            )}
          </For>

          <Show when={dragIdx() === null ? hoverPoint() : null}>
            {(pt) => (
              <g class="tone-curve-crosshair">
                <line x1={pt()[0] * VIEW} y1={0} x2={pt()[0] * VIEW} y2={VIEW} />
                <line x1={0} y1={(1 - pt()[1]) * VIEW} x2={VIEW} y2={(1 - pt()[1]) * VIEW} />
              </g>
            )}
          </Show>

          <path class={`tone-curve-path ${channel()}`} d={activePath()} />

          <For each={activePoints()}>
            {(pt, idx) => (
              <circle
                class={`tone-curve-pt ${channel()}`}
                classList={{ active: dragIdx() === idx() }}
                cx={pt[0] * VIEW}
                cy={(1 - pt[1]) * VIEW}
                r={4.5}
                onDblClick={(e) => {
                  e.stopPropagation();
                  removePointAt(idx());
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  removePointAt(idx());
                }}
              />
            )}
          </For>
        </svg>
      </div>

      <div class="tone-curve-presets" role="group" aria-label="快捷曲线预设">
        <For each={CURVE_PRESETS}>
          {(preset) => (
            <button
              type="button"
              class="edit-seg-btn"
              classList={{ active: matchesPreset(preset.points) }}
              aria-pressed={matchesPreset(preset.points)}
              onClick={() => updateChannel(preset.points, true)}
            >
              {preset.label}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}
