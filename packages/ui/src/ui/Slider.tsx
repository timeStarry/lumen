import { Show } from 'solid-js';
import './Slider.css';

export default function Slider(props: {
  value: number;
  min: number;
  max: number;
  step?: number;
  label: string;
  onInput: (value: number) => void;
  class?: string;
}) {
  return (
    <input
      class={`nl-slider${props.class ? ` ${props.class}` : ''}`}
      type="range"
      aria-label={props.label}
      min={props.min}
      max={props.max}
      step={props.step ?? 1}
      value={props.value}
      onInput={(event) => props.onInput(Number(event.currentTarget.value))}
    />
  );
}

/**
 * Precision darkroom parameter slider with tabular-nums readout, bipolar zero-origin fill,
 * double-click reset, optional spectrum track (WB temp/tint), and Alt-drag threshold hook.
 */
export function ParameterSlider(props: {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  defaultValue?: number;
  format?: (value: number) => string;
  trackTone?: 'neutral' | 'wb-temp' | 'wb-tint';
  onInput: (value: number) => void;
  onAltDrag?: (active: boolean) => void;
  onShiftDblClick?: () => void;
}) {
  const def = () => props.defaultValue ?? 0;
  const handleDblClick = (event: MouseEvent) => {
    if (event.shiftKey && props.onShiftDblClick) {
      event.preventDefault();
      props.onShiftDblClick();
      return;
    }
    props.onInput(def());
  };
  const dblTitle = () => {
    const parts = ['双击复位'];
    if (props.onShiftDblClick) parts.push('Shift+双击自动');
    if (props.onAltDrag) parts.push('Alt+拖动预览溢出');
    return parts.join(' · ');
  };
  const formatted = () =>
    props.format
      ? props.format(props.value)
      : props.value > 0
        ? `+${Math.round(props.value)}`
        : `${Math.round(props.value)}`;
  const isDirty = () => Math.abs(props.value - def()) > 1e-3;
  const isBipolar = () => props.min < 0 && props.max > 0;
  const pct = () => {
    const span = props.max - props.min;
    if (span <= 0) return 0;
    return Math.max(0, Math.min(100, ((props.value - props.min) / span) * 100));
  };
  const zeroPct = () => {
    const span = props.max - props.min;
    if (span <= 0) return 0;
    return Math.max(0, Math.min(100, ((def() - props.min) / span) * 100));
  };
  const fillLeft = () => (isBipolar() ? Math.min(pct(), zeroPct()) : 0);
  const fillWidth = () => (isBipolar() ? Math.abs(pct() - zeroPct()) : pct());
  const tone = () => props.trackTone ?? 'neutral';

  return (
    <div class="nl-param-slider">
      <div class="nl-param-slider-head">
        <span
          class="nl-param-slider-label"
          classList={{ 'is-dirty': isDirty() }}
          title={dblTitle()}
          onDblClick={handleDblClick}
        >
          {props.label}
        </span>
        <span
          class="nl-param-slider-val"
          classList={{ 'is-dirty': isDirty() }}
          title={dblTitle()}
          onDblClick={handleDblClick}
        >
          {formatted()}
        </span>
      </div>
      <div class="nl-param-slider-control">
        <div
          class={`nl-param-slider-track${tone() !== 'neutral' ? ` nl-param-slider-track--${tone()}` : ''}`}
          aria-hidden="true"
        >
          <Show when={tone() === 'neutral'}>
            <span
              class="nl-param-slider-fill"
              style={{ left: `${fillLeft()}%`, width: `${fillWidth()}%` }}
            />
          </Show>
          <Show when={isBipolar()}>
            <span class="nl-param-slider-zero" style={{ left: `${zeroPct()}%` }} />
          </Show>
        </div>
        <input
          type="range"
          class="nl-param-slider-input"
          aria-label={props.label}
          title={dblTitle()}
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
          onDblClick={handleDblClick}
          onInput={(e) => props.onInput(Number(e.currentTarget.value))}
        />
      </div>
    </div>
  );
}
