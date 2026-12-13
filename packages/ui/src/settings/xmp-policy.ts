import { createSignal } from 'solid-js';
import { errorMessage, type XmpPolicy } from '../model';

/** Never infer permission to write to a network location from a missing
 * setting or a failed read. Both fields are saved in one database transaction. */
export function createXmpPolicy(options: {
  read: () => Promise<XmpPolicy>;
  save: (value: XmpPolicy) => Promise<XmpPolicy>;
}) {
  const [policy, setPolicy] = createSignal<XmpPolicy>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');

  function normalize(value: XmpPolicy) {
    if (typeof value?.auto_write !== 'boolean') throw new Error('未能读取伴随文件同步设置。');
    return { auto_write: value.auto_write, remote_auto_write: value.remote_auto_write === true };
  }

  async function load() {
    if (busy()) return;
    setBusy(true);
    setError('');
    try {
      setPolicy(normalize(await options.read()));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  async function set(field: keyof XmpPolicy, enabled: boolean) {
    const before = policy();
    if (busy() || !before || (field === 'remote_auto_write' && !before.auto_write)) return;
    const next = { ...before, [field]: enabled };
    setBusy(true);
    setError('');
    setPolicy(next);
    try {
      const saved = normalize(await options.save(next));
      setPolicy(saved);
      if (saved[field] !== enabled) setError('桌面端没有保存这项选择，请检查应用版本后重试。');
    } catch (cause) {
      setPolicy(before);
      setError('设置未保存。' + errorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  return { policy, busy, error, load, set };
}
