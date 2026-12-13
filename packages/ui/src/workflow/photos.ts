import { batch, createEffect, createMemo, createSignal, on, onCleanup } from 'solid-js';
import type { Library, LibraryStats, Asset, AssetListResult } from '../model';
import { networkAsset, networkLibrary } from '../network-path';
import { thumbnailIdentity } from '../library/thumbnail-pool';
import { contactSheet, overviewAction } from '../library/overview-actions';
import { nextPhotoAction, workScope, workIssue, workLibrary } from './model';
import type { WorkRequest } from './changes';
import type { WorkStore } from './store';

export function createWorkPhotos(port: {
  store: WorkStore;
  libraries: () => Library[];
  execute: WorkRequest;
}) {
  const { store } = port;
  const library = createMemo(() => {
    const work = store.current();
    if (store.ready() && !store.failure() && work) return workLibrary(work, port.libraries());
  });
  // A stage change is never a catalog mutation. Distinct work IDs validate distinct bindings.
  const key = createMemo(() => {
    const work = store.current();
    return library() && work ? JSON.stringify({ ...workScope(work), workflow_id: work.id }) : '';
  });
  const cachedOnly = (asset: Asset) =>
    networkLibrary(library()) ||
    networkAsset(asset) ||
    library()?.connected === false ||
    asset.library_id !== library()?.id;
  const identity = (asset: Asset) => thumbnailIdentity(asset, cachedOnly(asset)).identity;
  const [stats, setStats] = createSignal<LibraryStats>();
  const [photos, setPhotos] = createSignal<Asset[]>([]);
  const [failure, setFailure] = createSignal('');
  const [loading, setLoading] = createSignal(false);
  const [retry, refresh] = createSignal(0);
  const review = createMemo(() => stats() && overviewAction(stats()!));
  const action = createMemo(() => {
    const data = stats();
    const work = store.current();
    return !failure() && library() && work && data && data.photos > 0
      ? nextPhotoAction(work, data)
      : undefined;
  });
  let shown = '';
  let refreshMarks: (() => void) | undefined;

  createEffect(
    on([key, store.version, retry], ([scope]) => {
      const different = shown !== scope;
      shown = scope;
      batch(() => {
        if (different) {
          setStats(undefined);
          setPhotos([]);
        }
        setFailure('');
        setLoading(!!scope);
      });
      if (!scope) return;
      let live = true;
      let inFlight = false;
      let again = false;
      const options = JSON.parse(scope);
      async function readMarks() {
        if (inFlight) {
          again = true;
          return;
        }
        inFlight = true;
        try {
          const data = await port.execute<LibraryStats>('asset.stats', options);
          if (!live) return;
          if (!data || !Number.isFinite(data.photos)) throw new Error('暂时无法读取照片标记。');
          setFailure('');
          setStats(data);
        } catch (error) {
          if (live) setFailure(workIssue(error));
        } finally {
          inFlight = false;
          if (live) {
            setLoading(false);
            if (again) {
              again = false;
              void readMarks();
            }
          }
        }
      }
      // Arrowing through the list should never queue one full aggregation per keystroke.
      const timer = setTimeout(
        () => {
          refreshMarks = readMarks;
          void readMarks();
          // A missing cover must not block stage changes, counts or navigation.
          void port
            .execute<AssetListResult>('asset.list', {
              ...options,
              limit: 12,
              offset: 0,
              sort_by: 'captured_at',
              sort_direction: 'desc',
            })
            .then((result) => {
              if (!live || !Array.isArray(result?.items)) return;
              const next = contactSheet(
                result.items.filter((item) => item.library_id === options.library_id),
              );
              setPhotos((old) =>
                old.length === next.length &&
                old.every((item, index) => identity(item) === identity(next[index]))
                  ? old
                  : next,
              );
            })
            .catch(() => undefined);
        },
        different ? 75 : 0,
      );
      onCleanup(() => {
        live = false;
        clearTimeout(timer);
        refreshMarks = undefined;
      });
    }),
  );

  return {
    stats,
    photos,
    review,
    action,
    failure,
    loading,
    library,
    cachedOnly,
    retry: () => refresh((v) => v + 1),
    marksChanged: () => refreshMarks?.(),
  };
}

export type WorkPhotos = ReturnType<typeof createWorkPhotos>;
