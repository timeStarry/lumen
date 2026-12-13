import { batch, createEffect, createMemo, createSignal, on, onCleanup } from 'solid-js';
import type { Library, WriteCheck, WriteCapability } from '../model';
import { isRemoteLibrary } from '../workspace';
import { destinationKey, importProblem } from './review-state';

export function createWriteVerification(options: {
  target: () => Library | undefined;
  active: () => boolean;
  check: (library: Library) => Promise<WriteCheck>;
  apply: (library: Library, checked: WriteCheck) => void;
  leftover: (message: string) => void;
}) {
  const [checking, setChecking] = createSignal(false);
  const [failure, setFailure] = createSignal('');
  const [observed, setObserved] = createSignal<WriteCapability>();
  const targetKey = createMemo(() => destinationKey(options.target()));
  let generation = 0;

  createEffect(
    on(targetKey, () => {
      generation++;
      setChecking(false);
      setObserved(undefined);
      setFailure('');
    }),
  );
  onCleanup(() => generation++);

  const capability = () => {
    const target = options.target();
    if (!isRemoteLibrary(target)) return undefined;
    return observed() ?? target?.write_capability ?? 'unverified';
  };

  // A server may accept writes in its virtual root but refuse them in a share
  // or the reverse. Only an explicit user action may create the test object.
  async function verify() {
    const target = options.target();
    if (!target?.storage_id || !isRemoteLibrary(target) || checking() || !options.active()) return;
    const key = destinationKey(target);
    const token = ++generation;
    const current = () => generation === token && targetKey() === key;
    setChecking(true);
    setFailure('');
    try {
      const check = await options.check(target);
      if (check.leftover)
        options.leftover(`${target.name} 未能清理写入测试文件，请检查 ${check.leftover}`);
      if (!current()) return;
      const prefix = (value?: string) => (value ?? '').replace(/^\/+|\/+$/g, '');
      if (
        check.id !== target.storage_id ||
        (check.prefix !== undefined && prefix(check.prefix) !== prefix(target.source_prefix))
      )
        throw new Error('返回的验证结果与目标目录不一致，请重新验证。');
      batch(() => {
        setObserved(check.write_capability);
        if (check.write_capability !== 'verified')
          setFailure(
            check.error ? importProblem(check.error) : '位置无法安全写入，请检查共享目录的权限。',
          );
        options.apply(target, check);
      });
    } catch (error) {
      if (current()) {
        setObserved('unverified');
        setFailure(importProblem(error));
      }
    } finally {
      if (current()) setChecking(false);
    }
  }

  return { checking, capability, failure, verify };
}
