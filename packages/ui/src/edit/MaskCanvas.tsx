import { For, Show, createMemo, onCleanup } from 'solid-js';
import type { Crop } from '../model';
import type { MaskLayer, MaskShape } from './recipe';
import './MaskCanvas.css';

interface MaskCanvasProps {
  mask: MaskLayer;
  crop: Crop | null | undefined;
  /** Displayed image aspect ratio (width / height after rotation and crop). */
  imageAspect: number;
  onChangeMask: (next: MaskLayer, commit: boolean) => void;
}

export default function MaskCanvas(props: MaskCanvasProps) {
  let rootRef!: HTMLDivElement;
  let activeDragCleanup: (() => void) | null = null;
  onCleanup(() => {
    activeDragCleanup?.();
    activeDragCleanup = null;
  });

  const activeCrop = createMemo<Crop>(() =>
    props.crop ?? { x: 0, y: 0, width: 1, height: 1 },
  );
  const displayAspect = createMemo(() => Math.max(0.05, props.imageAspect || 1));
  const orientAspect = createMemo(() => {
    const c = activeCrop();
    return Math.max(0.05, displayAspect() * (c.height / Math.max(1e-4, c.width)));
  });

  // Oriented full-frame normalized coords -> displayed viewport [0..1]
  const toView = (nx: number, ny: number): [number, number] => {
    const c = activeCrop();
    return [(nx - c.x) / Math.max(1e-4, c.width), (ny - c.y) / Math.max(1e-4, c.height)];
  };

  // Displayed viewport [0..1] -> oriented full-frame normalized coords
  const toNorm = (vx: number, vy: number): [number, number] => {
    const c = activeCrop();
    return [c.x + vx * c.width, c.y + vy * c.height];
  };

  const clampNorm = (v: number, min = -0.5, max = 1.5) =>
    Math.round(Math.max(min, Math.min(max, v)) * 10_000) / 10_000;

  function patchShape(shapeIdx: number, updater: (shape: MaskShape) => MaskShape, commit: boolean) {
    const nextShapes = props.mask.shapes.map((s, i) => (i === shapeIdx ? updater(s) : s));
    props.onChangeMask({ ...props.mask, shapes: nextShapes }, commit);
  }

  function startPointerDrag(
    event: PointerEvent,
    onDrag: (vx: number, vy: number, dxNorm: number, dyNorm: number, commit: boolean) => void,
  ) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    activeDragCleanup?.();
    const rect = rootRef.getBoundingClientRect();
    const c = activeCrop();
    const startX = event.clientX;
    const startY = event.clientY;
    const compute = (e: PointerEvent) => {
      const vx = (e.clientX - rect.left) / Math.max(1, rect.width);
      const vy = (e.clientY - rect.top) / Math.max(1, rect.height);
      const dxNorm = ((e.clientX - startX) / Math.max(1, rect.width)) * c.width;
      const dyNorm = ((e.clientY - startY) / Math.max(1, rect.height)) * c.height;
      return { vx, vy, dxNorm, dyNorm };
    };
    const cleanup = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onFinish);
      window.removeEventListener('pointercancel', onFinish);
      if (activeDragCleanup === cleanup) activeDragCleanup = null;
    };
    const onMove = (e: PointerEvent) => {
      const { vx, vy, dxNorm, dyNorm } = compute(e);
      onDrag(vx, vy, dxNorm, dyNorm, false);
    };
    const onFinish = (e: PointerEvent) => {
      cleanup();
      const { vx, vy, dxNorm, dyNorm } = compute(e);
      onDrag(vx, vy, dxNorm, dyNorm, true);
    };
    activeDragCleanup = cleanup;
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onFinish);
    window.addEventListener('pointercancel', onFinish);
  }

  const spatialShapes = createMemo(() =>
    props.mask.shapes
      .map((shape, index) => ({ shape, index }))
      .filter(({ shape }) => shape.kind === 'linear' || shape.kind === 'radial'),
  );

  // Metric-scaled SVG width so SVG rotate(angle) matches Rust/GLSL aspect-corrected coordinates with zero shear.
  const svgW = createMemo(() => 1000 * displayAspect());

  return (
    <Show when={spatialShapes().length > 0}>
      <div
        ref={rootRef}
        class="mask-canvas-overlay"
        data-testid="mask-canvas-overlay"
        aria-label="局部蒙版画布控制点"
      >
        <svg
          class="mask-canvas-svg"
          viewBox={`0 0 ${svgW()} 1000`}
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <For each={spatialShapes()}>
            {({ shape }) => {
              if (shape.kind === 'linear') {
                const [vx0, vy0] = toView(shape.x0, shape.y0);
                const [vx1, vy1] = toView(shape.x1, shape.y1);
                return (
                  <g class="mask-svg-linear">
                    <line
                      x1={vx0 * svgW()}
                      y1={vy0 * 1000}
                      x2={vx1 * svgW()}
                      y2={vy1 * 1000}
                      class="mask-guide-line"
                    />
                  </g>
                );
              }
              if (shape.kind === 'radial') {
                const c = activeCrop();
                const [vcx, vcy] = toView(shape.cx, shape.cy);
                const vrx = (shape.rx / Math.max(1e-4, c.width)) * svgW();
                const vry = (shape.ry / Math.max(1e-4, c.height)) * 1000;
                const innerScale = Math.max(0.05, 1 - shape.feather / 100);
                return (
                  <g
                    class="mask-svg-radial"
                    transform={`rotate(${shape.rotation} ${vcx * svgW()} ${vcy * 1000})`}
                  >
                    <ellipse
                      cx={vcx * svgW()}
                      cy={vcy * 1000}
                      rx={vrx}
                      ry={vry}
                      class="mask-guide-ellipse"
                    />
                    <Show when={shape.feather > 2}>
                      <ellipse
                        cx={vcx * svgW()}
                        cy={vcy * 1000}
                        rx={vrx * innerScale}
                        ry={vry * innerScale}
                        class="mask-guide-ellipse-inner"
                      />
                    </Show>
                  </g>
                );
              }
              return null;
            }}
          </For>
        </svg>

        <For each={spatialShapes()}>
          {({ shape, index }) => {
            if (shape.kind === 'linear') {
              const p0 = () => toView(shape.x0, shape.y0);
              const p1 = () => toView(shape.x1, shape.y1);
              const mid = () => [(p0()[0] + p1()[0]) * 0.5, (p0()[1] + p1()[1]) * 0.5];
              return (
                <>
                  <button
                    type="button"
                    class="mask-pin mask-pin--start"
                    style={{ left: `${p0()[0] * 100}%`, top: `${p0()[1] * 100}%` }}
                    aria-label="线性渐变起点（全效）"
                    data-testid={`mask-linear-start-${index}`}
                    onPointerDown={(e) =>
                      startPointerDrag(e, (vx, vy, _dx, _dy, commit) => {
                        const [nx, ny] = toNorm(vx, vy);
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'linear'
                              ? { ...s, x0: clampNorm(nx, -1, 2), y0: clampNorm(ny, -1, 2) }
                              : s,
                          commit,
                        );
                      })
                    }
                  />
                  <button
                    type="button"
                    class="mask-pin mask-pin--mid"
                    style={{ left: `${mid()[0] * 100}%`, top: `${mid()[1] * 100}%` }}
                    aria-label="拖动整体移动线性渐变"
                    data-testid={`mask-linear-mid-${index}`}
                    onPointerDown={(e) => {
                      const base = { x0: shape.x0, y0: shape.y0, x1: shape.x1, y1: shape.y1 };
                      startPointerDrag(e, (_vx, _vy, dx, dy, commit) => {
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'linear'
                              ? {
                                  ...s,
                                  x0: clampNorm(base.x0 + dx, -1, 2),
                                  y0: clampNorm(base.y0 + dy, -1, 2),
                                  x1: clampNorm(base.x1 + dx, -1, 2),
                                  y1: clampNorm(base.y1 + dy, -1, 2),
                                }
                              : s,
                          commit,
                        );
                      });
                    }}
                  />
                  <button
                    type="button"
                    class="mask-pin mask-pin--end"
                    style={{ left: `${p1()[0] * 100}%`, top: `${p1()[1] * 100}%` }}
                    aria-label="线性渐变终点（衰减至零）"
                    data-testid={`mask-linear-end-${index}`}
                    onPointerDown={(e) =>
                      startPointerDrag(e, (vx, vy, _dx, _dy, commit) => {
                        const [nx, ny] = toNorm(vx, vy);
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'linear'
                              ? { ...s, x1: clampNorm(nx, -1, 2), y1: clampNorm(ny, -1, 2) }
                              : s,
                          commit,
                        );
                      })
                    }
                  />
                </>
              );
            }
            if (shape.kind === 'radial') {
              const center = () => toView(shape.cx, shape.cy);
              const rad = () => (shape.rotation * Math.PI) / 180;
              const edgeX = () => {
                const a = orientAspect();
                const rxM = shape.rx * a;
                const nx = shape.cx + (rxM * Math.cos(rad())) / a;
                const ny = shape.cy + rxM * Math.sin(rad());
                return toView(nx, ny);
              };
              const edgeY = () => {
                const a = orientAspect();
                const nx = shape.cx - (shape.ry * Math.sin(rad())) / a;
                const ny = shape.cy + shape.ry * Math.cos(rad());
                return toView(nx, ny);
              };
              return (
                <>
                  <button
                    type="button"
                    class="mask-pin mask-pin--center"
                    style={{ left: `${center()[0] * 100}%`, top: `${center()[1] * 100}%` }}
                    aria-label="拖动径向渐变中心"
                    data-testid={`mask-radial-center-${index}`}
                    onPointerDown={(e) => {
                      const base = { cx: shape.cx, cy: shape.cy };
                      startPointerDrag(e, (_vx, _vy, dx, dy, commit) => {
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'radial'
                              ? {
                                  ...s,
                                  cx: clampNorm(base.cx + dx, -0.5, 1.5),
                                  cy: clampNorm(base.cy + dy, -0.5, 1.5),
                                }
                              : s,
                          commit,
                        );
                      });
                    }}
                  />
                  <button
                    type="button"
                    class="mask-pin mask-pin--radius"
                    style={{ left: `${edgeX()[0] * 100}%`, top: `${edgeX()[1] * 100}%` }}
                    aria-label="调整径向渐变水平半径"
                    data-testid={`mask-radial-rx-${index}`}
                    onPointerDown={(e) => {
                      const baseRx = shape.rx;
                      const r = rad();
                      const a = orientAspect();
                      startPointerDrag(e, (_vx, _vy, dx, dy, commit) => {
                        const projM = dx * a * Math.cos(r) + dy * Math.sin(r);
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'radial'
                              ? { ...s, rx: clampNorm(Math.abs(baseRx + projM / a), 0.01, 2) }
                              : s,
                          commit,
                        );
                      });
                    }}
                  />
                  <button
                    type="button"
                    class="mask-pin mask-pin--radius"
                    style={{ left: `${edgeY()[0] * 100}%`, top: `${edgeY()[1] * 100}%` }}
                    aria-label="调整径向渐变垂直半径"
                    data-testid={`mask-radial-ry-${index}`}
                    onPointerDown={(e) => {
                      const baseRy = shape.ry;
                      const r = rad();
                      const a = orientAspect();
                      startPointerDrag(e, (_vx, _vy, dx, dy, commit) => {
                        const projM = -dx * a * Math.sin(r) + dy * Math.cos(r);
                        patchShape(
                          index,
                          (s) =>
                            s.kind === 'radial'
                              ? { ...s, ry: clampNorm(Math.abs(baseRy + projM), 0.01, 2) }
                              : s,
                          commit,
                        );
                      });
                    }}
                  />
                </>
              );
            }
            return null;
          }}
        </For>
      </div>
    </Show>
  );
}
