import { Show, createUniqueId, type JSX } from 'solid-js';
import './Field.css';

/** Label above, help or error below; the child receives the id to put on its control. */
export default function Field(props: {
  label: string;
  help?: string;
  error?: string;
  children: (id: string, describedBy?: string) => JSX.Element;
}) {
  const id = createUniqueId();
  // Keep the render-prop arguments stable. Reading live validation here would
  // remount the input on every keystroke and discard its selection and IME state.
  const describedBy = 'error' in props || 'help' in props ? `${id}-help` : undefined;
  return (
    <div class="nl-field">
      <label for={id}>{props.label}</label>
      {props.children(id, describedBy)}
      <Show when={describedBy}>
        <span
          id={describedBy}
          hidden={!props.error && !props.help}
          class={`nl-field-help${props.error ? ' nl-field-help--error' : ''}`}
        >
          {props.error || props.help}
        </span>
      </Show>
    </div>
  );
}
