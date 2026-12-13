import { createEffect, createMemo, createSignal, on, onCleanup } from 'solid-js';
import { execute } from '../api';
import { errorMessage } from '../model';

export type KeywordsUpdated = (assetId: string, keywords: string[]) => void | Promise<void>;

/** The inspector stays mounted across navigation. Bind both the draft and any
 * pending writes to the photo that owned the input, even if its pane closes. */
export function createKeywordEditor(port: {
  assetId: () => string;
  disabled: () => boolean;
  updated: () => KeywordsUpdated | undefined;
  refresh: () => void;
}) {
  const [draft, setDraft] = createSignal('');
  const [error, setError] = createSignal('');
  const [pending, setPending] = createSignal<ReadonlySet<string>>(new Set());
  const assetId = createMemo(port.assetId);
  const saving = () => pending().has(assetId());
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  createEffect(
    on(assetId, () => {
      setDraft('');
      setError('');
    }),
  );

  async function mutateKeywords(add: string[], remove: string[]) {
    if (disposed || saving() || port.disabled()) return;
    const id = assetId();
    const notify = port.updated();
    setPending((previous) => new Set(previous).add(id));
    setError('');
    let saved = false;
    try {
      const result = await execute<{ keywords: string[] }>('asset.keywords.set', {
        ids: [id],
        add,
        remove,
      });
      saved = true;
      await notify?.(id, result.keywords);
      if (!disposed) port.refresh();
    } catch (cause) {
      if (!disposed && id === assetId()) {
        setError((saved ? '关键词已保存，刷新失败。' : '') + errorMessage(cause));
      }
    } finally {
      if (!disposed) {
        setPending((previous) => {
          const next = new Set(previous);
          next.delete(id);
          return next;
        });
      }
    }
  }

  function submitDraft(event: Event) {
    event.preventDefault();
    if (disposed || saving() || port.disabled()) return;
    const parts = draft()
      .split(/[,，;；]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    if (!parts.length) return;
    setDraft('');
    void mutateKeywords(parts, []);
  }

  return { draft, setDraft, saving, error, mutateKeywords, submitDraft };
}
