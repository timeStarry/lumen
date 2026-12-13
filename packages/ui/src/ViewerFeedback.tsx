import { Show } from 'solid-js';
import Icon from './Icon';
import { UndoFailureToast } from './feedback';
import { KEYS } from './keymap';
import { Kbd, type Hud } from './ui';
import type { UndoEntry, UndoHistory } from './undo';
import type { createViewerNotice } from './viewer-notice';

export function ViewerFeedback(props: {
  history: UndoHistory;
  hud: Hud;
  notice: ReturnType<typeof createViewerNotice>;
  error: string;
  busy: boolean;
  editing: boolean;
  dismissError: () => void;
  undo: (entry: UndoEntry) => void;
}) {
  const hud = props.hud;
  const shortcutApplies = (entry: UndoEntry) => !props.editing && props.history.peek() === entry;
  return (
    <div class="viewer-alerts">
      <hud.Host tone="viewer" stacked />
      <Show when={props.error}>
        <div class="viewer-alert error" role="alert">
          <Icon name="info" />
          <span>{props.error}</span>
          <button class="icon-button" aria-label="关闭错误提示" onClick={props.dismissError}>
            <Icon name="close" size={15} />
          </button>
        </div>
      </Show>
      <Show when={!props.busy}>
        <UndoFailureToast history={props.history} hud={hud} retry={props.undo} />
      </Show>
      <Show when={!props.error && !props.history.failure() && props.notice.current()} keyed>
        {(notice) => (
          <div
            class="viewer-alert success"
            role="status"
            onMouseEnter={props.notice.pause}
            onMouseLeave={props.notice.resume}
            onFocusIn={props.notice.pause}
            onFocusOut={props.notice.resume}
          >
            <Icon name="check" />
            <span>{notice.message}</span>
            <Show when={notice.action}>
              {(action) => (
                <button
                  type="button"
                  class="button small viewer-alert-action"
                  onClick={() => {
                    props.notice.clear();
                    action().onClick();
                  }}
                >
                  {action().label}
                </button>
              )}
            </Show>
            <button class="icon-button" aria-label="关闭完成提示" onClick={props.notice.clear}>
              <Icon name="close" size={15} />
            </button>
          </div>
        )}
      </Show>
      <Show when={props.history.offer()} keyed>
        {(entry) => (
          <div class="viewer-alert success" role="status">
            <Icon name="check" />
            <span>{entry.label}</span>
            <button
              class="button small"
              aria-keyshortcuts={shortcutApplies(entry) ? 'Meta+Z Control+Z' : undefined}
              disabled={props.busy}
              onClick={() => props.undo(entry)}
            >
              撤销 <Show when={shortcutApplies(entry)}><Kbd>{KEYS.undo}</Kbd></Show>
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}
