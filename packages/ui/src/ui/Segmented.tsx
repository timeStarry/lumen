import { For, Show } from 'solid-js';
import Icon, { type IconName } from '../Icon';
import { ariaShortcut } from '../keymap';
import './Segmented.css';

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
  shortcut?: string;
  disabled?: boolean;
  title?: string;
  /** Runs on click or Enter but is never selected; arrow keys skip it. */
  action?: boolean;
}

/**
 * A row of mutually exclusive choices: view switches (`tablist`) or option groups
 * (`radiogroup`). Arrow keys move between options. `compact` shows icons only.
 */
export default function Segmented<T extends string>(props: {
  value: T | undefined;
  options: SegmentedOption<T>[];
  onChange: (value: T) => void;
  label: string;
  size?: 'sm' | 'md';
  role?: 'tablist' | 'radiogroup';
  compact?: boolean;
  class?: string;
}) {
  const role = () => props.role ?? 'tablist';
  const itemRole = () => (role() === 'tablist' ? 'tab' : 'radio');
  const enabled = () => props.options.filter((option) => !option.disabled && !option.action);
  const tabStop = () => enabled().find((option) => option.value === props.value) ?? enabled()[0];
  function key(event: KeyboardEvent) {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    const group = event.currentTarget as HTMLElement;
    const enabled = props.options.filter((option) => !option.disabled && !option.action);
    const at = enabled.findIndex((option) => option.value === props.value);
    const next =
      event.key === 'Home'
        ? enabled[0]
        : event.key === 'End'
          ? enabled.at(-1)
          : enabled[(at + (event.key === 'ArrowRight' ? 1 : -1) + enabled.length) % enabled.length];
    if (!next) return;
    event.preventDefault();
    event.stopPropagation();
    props.onChange(next.value);
    queueMicrotask(() =>
      group.querySelector<HTMLElement>(`[data-value="${CSS.escape(next.value)}"]`)
        ?.focus(),
    );
  }
  return (
    <div
      class={`nl-seg nl-seg--${props.size ?? 'md'}${props.compact ? ' nl-seg--compact' : ''}${props.class ? ` ${props.class}` : ''}`}
      role={role()}
      aria-label={props.label}
      onKeyDown={key}
    >
      <For each={props.options}>
        {(option) => {
          const selected = () => option.value === props.value;
          return (
            <button
              type="button"
              role={itemRole()}
              data-value={option.value}
              aria-selected={itemRole() === 'tab' ? selected() : undefined}
              aria-checked={itemRole() === 'radio' ? selected() : undefined}
              aria-label={props.compact ? option.label : undefined}
              aria-keyshortcuts={ariaShortcut(option.shortcut)}
              tabIndex={
                option.action || option === tabStop() ? 0 : -1
              }
              disabled={option.disabled}
              title={option.title ?? (option.shortcut || props.compact ? undefined : option.label)}
              data-tooltip={option.title ? undefined : option.shortcut || props.compact ? option.label : undefined}
              data-kbd={option.shortcut}
              onClick={() => props.onChange(option.value)}
            >
              <Show when={option.icon}>{(name) => <Icon name={name()} />}</Show>
              <Show when={!props.compact}>
                <span>{option.label}</span>
              </Show>
            </button>
          );
        }}
      </For>
    </div>
  );
}
