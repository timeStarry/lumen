import { Show, type JSX } from 'solid-js';
import Icon from '../Icon';

export function EditAccordion(props: {
  title: string;
  open: boolean;
  dirty?: boolean;
  summary?: string;
  onToggle: () => void;
  onReset?: () => void;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  return (
    <section class="edit-section" aria-label={props.title}>
      <div class="edit-section-head">
        <button
          type="button"
          class="edit-section-trigger"
          aria-expanded={props.open}
          onClick={props.onToggle}
        >
          <Icon name={props.open ? 'chevron-down' : 'chevron-right'} size={14} />
          <span class="edit-section-title">{props.title}</span>
          <Show when={props.dirty}>
            <span class="edit-dirty-dot" aria-hidden="true" />
          </Show>
          <Show when={!props.open && props.summary}>
            <span class="edit-section-summary">{props.summary}</span>
          </Show>
        </button>
        <div class="edit-section-actions">
          {props.actions}
          <Show when={props.dirty && props.onReset}>
            <button type="button" class="edit-link-btn" onClick={() => props.onReset?.()}>
              重置
            </button>
          </Show>
        </div>
      </div>
      <Show when={props.open}>
        <div class="edit-section-body">{props.children}</div>
      </Show>
    </section>
  );
}
