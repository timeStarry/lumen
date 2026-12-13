import { Show, createEffect, createMemo, createSignal, onCleanup, onMount } from 'solid-js';
import type { Asset } from '../model';
import { decodedThumbnail, type PhotoViewportState } from '../PhotoView';
import { previewCrossOrigin } from '../preview-url';
import type { DevelopedSurface } from './webgl-engine';

export default function DevelopNavigator(props: {
  asset: Asset;
  surface?: DevelopedSurface;
  viewport: PhotoViewportState | null;
  onNavigateCenter: (nx: number, ny: number) => void;
}) {
  let stage!: HTMLDivElement;
  let imageBox!: HTMLDivElement;
  let canvas!: HTMLCanvasElement;
  const [bounds, setBounds] = createSignal({ width: 0, height: 0 });
  const fallback = createMemo(() => decodedThumbnail(props.asset));
  onMount(() => {
    const measure = () => setBounds({ width: stage.clientWidth, height: stage.clientHeight });
    const observer = new ResizeObserver(measure);
    observer.observe(stage);
    measure();
    onCleanup(() => observer.disconnect());
  });
  // The pan target and the viewport outline share the contained image rectangle.
  // Letterboxing on a portrait frame must not absorb any of the pan range.
  const size = createMemo(() => {
    const width = props.surface?.width || props.asset.width || 1;
    const height = props.surface?.height || props.asset.height || 1;
    const fit = Math.min(bounds().width / width, bounds().height / height);
    return { width: `${width * fit}px`, height: `${height * fit}px` };
  });
  createEffect(() => {
    const frame = props.surface;
    if (!frame) return;
    if (canvas.width !== frame.width) canvas.width = frame.width;
    if (canvas.height !== frame.height) canvas.height = frame.height;
    const rgba = new Uint8ClampedArray(frame.data);
    canvas.getContext('2d')?.putImageData(new ImageData(rgba, frame.width, frame.height), 0, 0);
  });
  function navigate(event: PointerEvent) {
    if (!imageBox.hasPointerCapture(event.pointerId) || !props.viewport?.pannable) return;
    const rect = imageBox.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const clamp = (value: number) => Math.max(0, Math.min(1, value));
    props.onNavigateCenter(
      clamp((event.clientX - rect.left) / rect.width),
      clamp((event.clientY - rect.top) / rect.height),
    );
  }
  return (
    <div
      ref={stage}
      class="edit-nav-preview"
      title={props.viewport?.pannable ? '拖动视口框平移主画面' : '放大画面后可在此处快速平移'}
    >
      <div
        ref={imageBox}
        class="edit-nav-image"
        classList={{ 'is-pannable': Boolean(props.viewport?.pannable) }}
        style={size()}
        onPointerDown={(event) => {
          if (event.button !== 0 || !props.viewport?.pannable) return;
          event.preventDefault();
          imageBox.setPointerCapture(event.pointerId);
          navigate(event);
        }}
        onPointerMove={navigate}
      >
        <canvas
          ref={canvas}
          role="img"
          aria-label={props.asset.filename}
          hidden={!props.surface}
          classList={{ 'is-bottom-up': props.surface?.bottomUp }}
        />
        <Show when={!props.surface && fallback()}>
          {(src) => (
            <img
              src={src()}
              crossOrigin={previewCrossOrigin(src())}
              alt={props.asset.filename}
              draggable={false}
            />
          )}
        </Show>
        <Show when={props.viewport?.pannable && props.viewport.rect}>
          {(rect) => (
            <div
              class="edit-nav-viewport"
              style={{
                left: `${rect().x * 100}%`,
                top: `${rect().y * 100}%`,
                width: `${rect().width * 100}%`,
                height: `${rect().height * 100}%`,
              }}
            />
          )}
        </Show>
      </div>
    </div>
  );
}
