import { batch, createEffect, createSignal, on, onCleanup, untrack } from 'solid-js';
import { errorMessage, type Asset, type Flag } from '../model';
import type { MarkUpdate } from './marks';
import { readCullPages, type CullFlag, type CullRead } from './cull-snapshot';

type Pass = {
  ids: string[];
  wanted: Set<string>;
  details: boolean;
  working: boolean;
  pending: Map<string, Flag>;
  picks: number;
  flags: Map<string, CullFlag>;
  items: Map<string, Asset>;
};
type ReviewRows = { picks: Asset[]; rejects: Asset[] };

/** Membership comes from the frozen queue. Metadata pages, which follow a live
 * query and can move while marking, are deliberately never used as counts. */
export function createCullCoverage(port: {
  active: () => boolean;
  ids: () => string[];
  reviewing: () => boolean;
  indexed: (id: string) => boolean;
  flush: () => Promise<boolean>;
  read: CullRead;
}) {
  const [counts, setCounts] = createSignal<{ picks: number; rejects: number }>();
  const [review, setReview] = createSignal<ReviewRows>();
  const [problem, setProblem] = createSignal('');
  const [progress, setProgress] = createSignal('');
  const [partial, setPartial] = createSignal(false);
  const [size, setSize] = createSignal(0);
  let current: Pass | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function fail(pass: Pass, reason: string) {
    if (current !== pass) return;
    current = undefined;
    clearTimeout(timer);
    batch(() => {
      setCounts(undefined);
      setReview(undefined);
      setProblem(reason);
      setProgress('');
    });
  }

  function waiting(pass: Pass) {
    clearTimeout(timer);
    timer = setTimeout(() => fail(pass, '核对标记用时较长，请重试。'), 20_000);
  }

  function applyFlag(pass: Pass, id: string, flag: Flag) {
    if (pass.flags.get(id) === 'pick') pass.picks--;
    if (flag === 'pick') pass.picks++;
    if (flag === 'none') pass.flags.delete(id);
    else pass.flags.set(id, flag);
  }

  function publish(pass: Pass) {
    if (current !== pass) return;
    clearTimeout(timer);
    pass.working = false;
    const picks = pass.picks;
    const rows: ReviewRows = { picks: [], rejects: [] };
    if (pass.details) {
      for (const id of pass.ids) {
        const row = pass.items.get(id);
        if (row) (row.flag === 'pick' ? rows.picks : rows.rejects).push(row);
      }
    }
    batch(() => {
      setCounts({ picks, rejects: pass.flags.size - picks });
      setReview(pass.details ? rows : undefined);
      setProgress('');
    });
  }

  async function read(pass: Pass, ids: string[]) {
    waiting(pass);
    return readCullPages(
      ids,
      pass.details,
      port.read,
      () => current === pass,
      (done) => {
        waiting(pass);
        setProgress(`已核对 ${done.toLocaleString()} / ${ids.length.toLocaleString()} 张`);
      },
    );
  }

  async function run(pass: Pass, initial: boolean) {
    pass.working = true;
    setReview(undefined);
    try {
      if (initial) {
        waiting(pass);
        if (pass.details && !(await port.flush()))
          throw new Error('有标记尚未保存，请先回到选片核对。');
        if (current !== pass) return;
        const result = await read(pass, pass.ids);
        if (!result || current !== pass) return;
        pass.flags = result.flags;
        for (const flag of pass.flags.values()) if (flag === 'pick') pass.picks++;
        pass.items = result.items;
      }
      // Older pages can cross a write or an undo. A review re-reads only changed
      // rows, including newly marked photos whose details were never on screen.
      while (pass.pending.size && current === pass) {
        const updates = pass.pending;
        pass.pending = new Map();
        if (pass.details) {
          const ids = [...updates.keys()];
          const delta = await read(pass, ids);
          if (!delta || current !== pass) return;
          for (const id of ids) {
            applyFlag(pass, id, delta.flags.get(id) ?? 'none');
            pass.items.delete(id);
          }
          for (const [id, item] of delta.items) pass.items.set(id, item);
        } else {
          for (const [id, flag] of updates) applyFlag(pass, id, flag);
        }
      }
      publish(pass);
    } catch (error) {
      fail(pass, errorMessage(error));
    }
  }

  function start() {
    clearTimeout(timer);
    current = undefined;
    setProblem('');
    setCounts(undefined);
    setReview(undefined);
    setProgress('');
    if (!port.active()) return;
    const source = port.ids();
    const wanted = new Set(source.filter(port.indexed));
    setSize(wanted.size);
    setPartial(wanted.size < source.length);
    if (!wanted.size) {
      if (port.reviewing()) setProblem('没有可以核对的照片，请返回选片。');
      return;
    }
    const pass: Pass = {
      ids: [...wanted],
      wanted,
      details: port.reviewing(),
      working: false,
      picks: 0,
      flags: new Map(),
      items: new Map(),
      pending: new Map(),
    };
    current = pass;
    void run(pass, true);
  }

  function receive(updates: MarkUpdate[]) {
    const pass = current;
    if (!pass) return;
    for (const { id, flag } of updates) {
      if (!flag || !pass.wanted.has(id)) continue;
      if (pass.working || flag !== (pass.flags.get(id) ?? 'none')) pass.pending.set(id, flag);
    }
    if (!pass.working && pass.pending.size) void run(pass, false);
  }

  createEffect(on([port.active, port.ids, port.reviewing], start));
  onCleanup(() => {
    current = undefined;
    clearTimeout(timer);
  });
  return { counts, review, problem, progress, size, partial, receive, retry: () => untrack(start) };
}
