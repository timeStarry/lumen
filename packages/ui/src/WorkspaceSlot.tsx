import { createMemo, ErrorBoundary, Show, Suspense, type JSX } from 'solid-js';
import { EmptyState, Spinner } from './ui';
import { errorMessage } from './model';

/** Open a workspace only on first visit. Keep the live import and its draft
 * mounted when the user checks a different part of the library. */
export default function WorkspaceSlot(props: {
  active: boolean;
  /** Load an out-of-page dialog without leaving the current workspace. */
  prepare?: boolean;
  label: string;
  children: JSX.Element;
}) {
  const visited = createMemo<boolean>((seen) => seen || props.active || !!props.prepare, false);
  return (
    <Show when={visited()}>
      <div class="persistent-workspace" hidden={!props.active}>
        <ErrorBoundary
          fallback={(cause) => (
            <EmptyState
              role="alert"
              icon="alert-triangle"
              title={`未能打开${props.label}`}
              description={errorMessage(cause)}
            />
          )}
        >
          <Suspense
            fallback={
              <div class="workspace-loading" role="status">
                <Spinner /> 正在打开{props.label}…
              </div>
            }
          >
            {props.children}
          </Suspense>
        </ErrorBoundary>
      </div>
    </Show>
  );
}
