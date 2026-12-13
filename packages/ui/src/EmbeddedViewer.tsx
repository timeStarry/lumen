import { createSignal, ErrorBoundary, onCleanup, Show, type ComponentProps } from 'solid-js';
import type { createMarkActions } from './library/mark-actions';
import { createViewerSession } from './library/viewer-session';
import { errorMessage } from './model';
import type { UndoHistory } from './undo';
import { Button, Dialog, Spinner } from './ui';

type PhotoViewer = typeof import('./Viewer').default;
type Props = ComponentProps<PhotoViewer> & {
  history: UndoHistory;
  marks: ReturnType<typeof createMarkActions>;
  onClose: () => void;
  onTrashed: () => void;
};

let loaded: PhotoViewer | undefined;
let request: Promise<PhotoViewer> | undefined;

export function loadViewer() {
  return (request ??= import('./Viewer')
    .then((module) => {
      loaded = module.default;
      return module.default;
    })
    .catch((error: unknown) => {
      request = undefined;
      throw error;
    }));
}

function PendingViewer(props: { cancel: () => void }) {
  const [slow, setSlow] = createSignal(false);
  const timer = setTimeout(() => setSlow(true), 180);
  let button: HTMLButtonElement | undefined;
  function key(event: KeyboardEvent) {
    if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopImmediatePropagation();
      props.cancel();
    } else if (event.key === 'Tab') {
      event.preventDefault();
      button?.focus();
    } else if (event.target !== button && ['Enter', ' '].includes(event.key)) {
      event.preventDefault();
    }
  }
  window.addEventListener('keydown', key, true);
  onCleanup(() => {
    clearTimeout(timer);
    window.removeEventListener('keydown', key, true);
  });
  return (
    <div class="viewer-pending" role="dialog" aria-modal="true" aria-label="正在打开查看器">
      <Show when={slow()}>
        <div class="viewer-pending-status">
          <Spinner />
          <span role="status">正在打开查看器…</span>
          <Button size="sm" ref={(el) => (button = el)} onClick={props.cancel}>
            取消
          </Button>
        </div>
      </Show>
    </div>
  );
}

export default function EmbeddedViewer(props: Props) {
  const session = createViewerSession(props.history, props.marks, props.onTrashed);
  const [component, setComponent] = createSignal(loaded);
  const [error, setError] = createSignal<string>();
  let disposed = false;
  if (!loaded) {
    void loadViewer().then(
      (viewer) => {
        if (!disposed) setComponent(() => viewer);
      },
      (cause: unknown) => {
        if (!disposed) setError(errorMessage(cause));
      },
    );
  }
  onCleanup(() => {
    disposed = true;
    session.dispose();
  });
  function failure(message: string) {
    return (
      <Dialog
        title="未能打开查看器"
        onClose={props.onClose}
        footer={<Button onClick={props.onClose}>返回图片库</Button>}
      >
        <p class="viewer-load-error" role="alert">
          {message}
        </p>
      </Dialog>
    );
  }
  return (
    <ErrorBoundary fallback={(cause) => failure(errorMessage(cause))}>
      <Show
        when={error()}
        keyed
        fallback={
          <Show when={component()} keyed fallback={<PendingViewer cancel={props.onClose} />}>
            {(Viewer) => <Viewer {...props} session={session} />}
          </Show>
        }
      >
        {failure}
      </Show>
    </ErrorBoundary>
  );
}
