import { createEffect, createSignal, on, onCleanup } from 'solid-js';
import { observeMarks } from '../library/flag-sync';
import type { Library } from '../model';
import { workIssue } from './model';
import type { UndoHistory } from '../undo';
import type { OverviewPick } from '../overview-model';
import type { WorkBridge, WorkRoute } from './bridge';
import type { WorkRequest } from './changes';
import { createWorkPhotos } from './photos';
import { createWorkStore } from './store';
import type { WorkFormValues } from './types';

export interface WorkPageProps {
  bridge: WorkBridge;
  libraries: Library[];
  history: UndoHistory;
  beforeRead: () => Promise<unknown>;
  onError: (message: string) => void;
  onLibrary: () => void;
}

export function createWorkSession(props: WorkPageProps, execute: WorkRequest) {
  const bridge = props.bridge;
  const store = createWorkStore({
    execute,
    history: props.history,
    active: bridge.active,
    beforeRead: props.beforeRead,
    error: props.onError,
    takeReturnId: bridge.takeReturnId,
  });
  const photos = createWorkPhotos({ store, libraries: () => props.libraries, execute });
  const [problem, setProblem] = createSignal('');
  createEffect(
    on([bridge.active, bridge.revision], ([active, change], previous) => {
      if (active) void store.reload(!previous?.[0] || change.photos);
      else store.suspend();
    }),
  );
  createEffect(on(bridge.draft, () => setProblem('')));
  createEffect(() => {
    if (bridge.active()) onCleanup(observeMarks(bridge.marksChanged));
  });

  createEffect(on(bridge.markRevision, photos.marksChanged, { defer: true }));

  async function save(values: WorkFormValues) {
    const draft = bridge.draft();
    if (!draft || store.writing()) return;
    setProblem('');
    try {
      await store.save(draft, values);
      if (bridge.draft() === draft) bridge.close(true);
    } catch (error) {
      if (bridge.draft() === draft) setProblem(workIssue(error, draft.mode === 'create'));
      else props.onError(workIssue(error));
    }
  }

  function open(route: WorkRoute, pick?: OverviewPick) {
    const work = store.current();
    if (!work || !photos.library() || bridge.draft()) return;
    void store.open(work, (fresh) => {
      if (!bridge.draft()) bridge.open(fresh, route, pick);
    });
  }
  const busy = () => store.opening() || store.writing();
  return { store, photos, bridge, problem, save, open, busy };
}

export type WorkSession = ReturnType<typeof createWorkSession>;
