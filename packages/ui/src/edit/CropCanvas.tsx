import { For, Show, createSignal } from 'solid-js';
import type { Crop } from '../model';
import {
  applyCropHandleDrag,
  constrainRotatedCrop,
  moveCropRect,
  straightenDeltaFromLine,
  type CropHandle,
  type CropOverlayKind,
} from './crop-geometry';
import './CropCanvas.css';

const HANDLES: CropHandle[] = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'];

export default function CropCanvas(props: {
  crop: Crop;
  angle: number;
  imageAspect: number;
  targetAspect: number | null;
  overlay: CropOverlayKind;
  straightenActive: boolean;
  onChangeCrop: (next: Crop) => void;
  onChangeAngle: (nextAngle: number, nextCrop: Crop) => void;
  onFinishStraighten?: () => void;
}) {
  let rootRef!: HTMLDivElement;
  const [dragging, setDragging] = createSignal(false);
  const [rotating, setRotating] = createSignal(false);
  const [straightenLine, setStraightenLine] = createSignal<{
    x1: number;
    y1: number;
    x2: number;
    y2: number;
    angle: number;
  } | null>(null);

  const boxStyle = () => ({
    left: `${props.crop.x * 100}%`,
    top: `${props.crop.y * 100}%`,
    width: `${props.crop.width * 100}%`,
    height: `${props.crop.height * 100}%`,
  });

  function beginMove(event: PointerEvent) {
    if (props.straightenActive || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = rootRef.getBoundingClientRect();
    const startCrop = { ...props.crop };
    const sx = event.clientX;
    const sy = event.clientY;
    setDragging(true);
    const onMove = (e: PointerEvent) => {
      const dx = (e.clientX - sx) / Math.max(1, rect.width);
      const dy = (e.clientY - sy) / Math.max(1, rect.height);
      props.onChangeCrop(moveCropRect(startCrop, dx, dy, props.angle, props.imageAspect));
    };
    const onUp = () => {
      setDragging(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function beginHandle(handle: CropHandle, event: PointerEvent) {
    if (props.straightenActive || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = rootRef.getBoundingClientRect();
    const startCrop = { ...props.crop };
    const sx = event.clientX;
    const sy = event.clientY;
    setDragging(true);
    const onMove = (e: PointerEvent) => {
      const dx = (e.clientX - sx) / Math.max(1, rect.width);
      const dy = (e.clientY - sy) / Math.max(1, rect.height);
      props.onChangeCrop(
        applyCropHandleDrag(
          startCrop,
          handle,
          dx,
          dy,
          props.targetAspect,
          props.imageAspect,
          props.angle,
        ),
      );
    };
    const onUp = () => {
      setDragging(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function beginOutsideAction(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = rootRef.getBoundingClientRect();

    if (props.straightenActive) {
      const x1 = event.clientX - rect.left;
      const y1 = event.clientY - rect.top;
      const baseAngle = props.angle;
      const baseCrop = { ...props.crop };
      setStraightenLine({ x1, y1, x2: x1, y2: y1, angle: 0 });
      const onMove = (e: PointerEvent) => {
        const x2 = e.clientX - rect.left;
        const y2 = e.clientY - rect.top;
        const delta = straightenDeltaFromLine(x1, y1, x2, y2);
        setStraightenLine({ x1, y1, x2, y2, angle: delta });
      };
      const onUp = (e: PointerEvent) => {
        const x2 = e.clientX - rect.left;
        const y2 = e.clientY - rect.top;
        const delta = straightenDeltaFromLine(x1, y1, x2, y2);
        setStraightenLine(null);
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        if (Math.abs(delta) >= 0.05) {
          const nextAngle = Math.max(-45, Math.min(45, Number((baseAngle + delta).toFixed(2))));
          const constrained = constrainRotatedCrop(baseCrop, nextAngle, props.imageAspect);
          props.onChangeAngle(nextAngle, constrained);
        }
        props.onFinishStraighten?.();
      };
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
      return;
    }

    // Outside-crop drag rotates the frame smoothly around its center (LR convention)
    const cx = rect.left + rect.width * 0.5;
    const cy = rect.top + rect.height * 0.5;
    const startPointerAngle = (Math.atan2(event.clientY - cy, event.clientX - cx) * 180) / Math.PI;
    const startAngle = props.angle;
    const startCrop = { ...props.crop };
    setRotating(true);
    const onMove = (e: PointerEvent) => {
      const curPointerAngle = (Math.atan2(e.clientY - cy, e.clientX - cx) * 180) / Math.PI;
      let delta = curPointerAngle - startPointerAngle;
      if (delta > 180) delta -= 360;
      if (delta < -180) delta += 360;
      const nextAngle = Math.max(-45, Math.min(45, Number((startAngle + delta).toFixed(2))));
      const constrained = constrainRotatedCrop(startCrop, nextAngle, props.imageAspect);
      props.onChangeAngle(nextAngle, constrained);
    };
    const onUp = () => {
      setRotating(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  return (
    <div
      ref={rootRef}
      class="crop-canvas"
      classList={{
        'is-straighten': props.straightenActive,
        'is-rotating': rotating(),
        'is-dragging': dragging(),
      }}
      data-testid="crop-canvas"
      onPointerDown={beginOutsideAction}
    >
      <div
        class="crop-canvas-box"
        style={boxStyle()}
        data-testid="crop-box"
        onPointerDown={(e) => {
          if (props.straightenActive) {
            beginOutsideAction(e);
            return;
          }
          beginMove(e);
        }}
      >
        <Show when={props.overlay !== 'none' || dragging() || rotating()}>
          <svg
            class="crop-canvas-guides"
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <Show when={props.overlay === 'thirds'}>
              <line x1="33.333" y1="0" x2="33.333" y2="100" />
              <line x1="66.667" y1="0" x2="66.667" y2="100" />
              <line x1="0" y1="33.333" x2="100" y2="33.333" />
              <line x1="0" y1="66.667" x2="100" y2="66.667" />
            </Show>
            <Show when={props.overlay === 'golden'}>
              <line x1="38.196" y1="0" x2="38.196" y2="100" />
              <line x1="61.804" y1="0" x2="61.804" y2="100" />
              <line x1="0" y1="38.196" x2="100" y2="38.196" />
              <line x1="0" y1="61.804" x2="100" y2="61.804" />
            </Show>
            <Show when={props.overlay === 'diagonal'}>
              <line x1="0" y1="0" x2="100" y2="100" />
              <line x1="100" y1="0" x2="0" y2="100" />
            </Show>
            <Show when={props.overlay === 'grid' || rotating()}>
              <line x1="20" y1="0" x2="20" y2="100" />
              <line x1="40" y1="0" x2="40" y2="100" />
              <line x1="60" y1="0" x2="60" y2="100" />
              <line x1="80" y1="0" x2="80" y2="100" />
              <line x1="0" y1="20" x2="100" y2="20" />
              <line x1="0" y1="40" x2="100" y2="40" />
              <line x1="0" y1="60" x2="100" y2="60" />
              <line x1="0" y1="80" x2="100" y2="80" />
            </Show>
          </svg>
        </Show>

        <Show when={!props.straightenActive}>
          <For each={HANDLES}>
            {(handle) => (
              <div
                class={`crop-handle crop-handle-${handle}`}
                data-handle={handle}
                onPointerDown={(e) => beginHandle(handle, e)}
              />
            )}
          </For>
        </Show>
      </div>

      <Show when={!straightenLine() && (rotating() || Math.abs(props.angle) >= 0.05)}>
        <div class="crop-angle-pill" aria-live="polite">
          {props.angle >= 0 ? `+${props.angle.toFixed(1)}°` : `${props.angle.toFixed(1)}°`}
        </div>
      </Show>

      <Show when={straightenLine()}>
        {(line) => (
          <>
            <svg class="crop-straighten-svg" aria-hidden="true">
              <line
                x1={line().x1}
                y1={line().y1}
                x2={line().x2}
                y2={line().y2}
              />
              <circle cx={line().x1} cy={line().y1} r="4" />
              <circle cx={line().x2} cy={line().y2} r="4" />
            </svg>
            <div class="crop-angle-pill">
              拉直 {line().angle >= 0 ? `+${line().angle.toFixed(1)}°` : `${line().angle.toFixed(1)}°`}
            </div>
          </>
        )}
      </Show>
    </div>
  );
}
