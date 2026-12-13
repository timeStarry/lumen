import { createMemo, Show } from 'solid-js';
import { Button, EmptyState, Spinner } from '../ui';
import { emptyPhotos, type EmptyScope } from './photo-scope';

export default function EmptyPhotos(props: EmptyScope) {
  const state = createMemo(() => emptyPhotos(props));
  return (
    <EmptyState
      icon="photo"
      role={state().busy ? 'status' : undefined}
      loading={state().busy}
      title={state().title}
      description={state().description}
      actions={
        <Button disabled={state().disabled} onClick={() => state().run()}>
          <Show when={state().disabled}>
            <Spinner size="sm" />
          </Show>
          {state().label}
        </Button>
      }
    />
  );
}
