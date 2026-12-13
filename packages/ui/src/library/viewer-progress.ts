import { batch, createMemo, createSignal } from 'solid-js';

/** The queue is replaced only on navigation-scope changes, removal and undo.
 * Stepping through photos should neither scan the whole queue nor copy every
 * previously seen ID. Remember removed IDs so undo also restores their state. */
export function createViewerProgress(order: () => string[]) {
  const visited = new Set<string>();
  const [seen, announce] = createSignal(visited, { equals: false });
  const queue = createMemo(() => {
    const positions = new Map<string, number>();
    let alreadySeen = 0;
    const ids = order();
    for (let i = 0; i < ids.length; i++) {
      positions.set(ids[i], i);
      if (visited.has(ids[i])) alreadySeen++;
    }
    const [count, add] = createSignal(alreadySeen);
    return { positions, count, add };
  });

  function visit(id: string) {
    const current = queue();
    if (!current.positions.has(id) || visited.has(id)) return;
    visited.add(id);
    batch(() => {
      current.add((n) => n + 1);
      announce(visited);
    });
  }

  return {
    seen,
    visit,
    count: () => queue().count(),
    includes: (id: string) => queue().positions.has(id),
    position: (id: string) => queue().positions.get(id) ?? -1,
  };
}
