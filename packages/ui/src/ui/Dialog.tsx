import { Show, onCleanup, onMount, type JSX } from 'solid-js';
import IconButton from './IconButton';
import './Dialog.css';

const FOCUSABLE =
  'button, input, select, textarea, a[href], summary, [tabindex], [contenteditable="true"]';

function focusable(panel: HTMLElement) {
  return [...panel.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (el) =>
      el.tabIndex >= 0 &&
      !el.matches(':disabled') &&
      !el.closest('[inert]') &&
      el.getClientRects().length > 0 &&
      getComputedStyle(el).visibility === 'visible',
  );
}

function trapTab(event: KeyboardEvent, panel: HTMLElement) {
  if (event.key !== 'Tab' || event.defaultPrevented) return;
  const nodes = focusable(panel);
  const first = nodes[0];
  const last = nodes.at(-1);
  if (!first || !nodes.includes(document.activeElement as HTMLElement)) {
    event.preventDefault();
    (event.shiftKey ? last : first)?.focus();
  } else if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

/** Traps focus while open and returns it to the opener; Escape and the scrim close it unless busy. */
export function Dialog(props: {
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: JSX.Element;
  footer?: JSX.Element;
  width?: number;
  busy?: boolean;
  class?: string;
  closeLabel?: string;
}) {
  let dialog!: HTMLDivElement;
  let previous: HTMLElement | null;
  onMount(() => {
    previous = document.activeElement as HTMLElement;
    const nodes = focusable(dialog);
    const input = nodes.find((el) =>
      el.matches('.nl-dialog-body :is(input, [role="combobox"], select, textarea)'),
    );
    (input ?? nodes[0])?.focus();
  });
  onCleanup(() => previous?.focus());
  function keydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.stopPropagation();
      if (!props.busy) props.onClose();
    }
    trapTab(event, dialog);
  }
  return (
    <div
      class="nl-scrim modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !props.busy) props.onClose();
      }}
    >
      <div
        ref={dialog}
        class={`nl-dialog modal${props.class ? ` ${props.class}` : ''}`}
        style={{ width: `${props.width ?? 480}px` }}
        role="dialog"
        aria-modal="true"
        aria-label={props.title}
        aria-busy={props.busy || undefined}
        onKeyDown={keydown}
      >
        <header class="nl-dialog-head">
          <div>
            <h2>{props.title}</h2>
            <Show when={props.subtitle}>
              <p>{props.subtitle}</p>
            </Show>
          </div>
          <IconButton
            icon="x"
            size="sm"
            tipAlign="end"
            label={props.closeLabel ?? '关闭对话框'}
            disabled={props.busy}
            onClick={() => props.onClose()}
          />
        </header>
        <div class="nl-dialog-body">{props.children}</div>
        <Show when={props.footer}>
          <footer class="nl-dialog-foot">{props.footer}</footer>
        </Show>
      </div>
    </div>
  );
}

/** A side sheet from the right edge, for lists that sit beside the page (import history). */
export function Drawer(props: {
  title: string;
  onClose: () => void;
  children: JSX.Element;
  width?: number;
}) {
  let panel!: HTMLDivElement;
  let previous: HTMLElement | null;
  onMount(() => {
    previous = document.activeElement as HTMLElement;
    focusable(panel)[0]?.focus();
  });
  onCleanup(() => previous?.focus());
  return (
    <div
      class="nl-drawer-scrim"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) props.onClose();
      }}
    >
      <div
        ref={panel}
        class="nl-drawer"
        style={{ width: `${props.width ?? 360}px` }}
        role="dialog"
        aria-modal="true"
        aria-label={props.title}
        onKeyDown={(event) => {
          trapTab(event, panel);
          if (event.key === 'Escape') {
            event.stopPropagation();
            props.onClose();
          }
        }}
      >
        <header class="nl-dialog-head">
          <h2>{props.title}</h2>
          <IconButton icon="x" size="sm" label="关闭" onClick={() => props.onClose()} />
        </header>
        <div class="nl-drawer-body">{props.children}</div>
      </div>
    </div>
  );
}
