import { For, Show, createMemo, createSignal } from 'solid-js';
import type { Picker } from './collection-actions';
import { errorMessage, type Collection } from '../model';
import { readLastCollectionId } from '../preferences';
import { Button, Dialog, TextInput } from '../ui';
import './CollectionDialogs.css';

export function CollectionPickerDialog(props: { request: Picker; collections: Collection[] }) {
  const [newName, setNewName] = createSignal('');
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');
  const lastUsedId = createMemo(() => readLastCollectionId(props.request.libraryId));
  const manualCollections = createMemo(() => {
    const manual = props.collections.filter((item) => item.kind === 'manual');
    const recent = lastUsedId();
    if (!recent) return manual;
    const hit = manual.find((item) => item.id === recent);
    if (!hit) return manual;
    return [hit, ...manual.filter((item) => item.id !== recent)];
  });

  async function submit(write: () => Promise<void>) {
    if (busy()) return;
    setBusy(true);
    setError('');
    try {
      await write();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  function createAndAdd(event?: Event) {
    event?.preventDefault();
    const clean = newName().trim();
    if (!clean) return;
    void submit(() => props.request.create(clean));
  }

  return (
    <Dialog
      title={`将 ${props.request.count} 张照片加入精选集`}
      subtitle="精选集只建立虚拟引用，不复制或移动原始照片。"
      width={440}
      busy={busy()}
      onClose={props.request.close}
    >
      <div class="collection-dialog-form">
        <Show
          when={manualCollections().length}
          fallback={<p class="muted">当前图片库还没有手动精选集，可在下方直接新建并加入。</p>}
        >
          <ul class="collection-picker-list" aria-label="可用精选集">
            <For each={manualCollections()}>
              {(item) => (
                <li>
                  <button
                    type="button"
                    class="collection-picker-row"
                    disabled={busy()}
                    onClick={() => void submit(() => props.request.add(item))}
                  >
                    <span>{item.name}</span>
                    <small>
                      {item.id === lastUsedId() ? '上次使用 · ' : ''}
                      {item.item_count} 张
                    </small>
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <form class="collection-picker-create" onSubmit={(e) => void createAndAdd(e)}>
          <TextInput
            size="sm"
            value={newName()}
            disabled={busy()}
            onInput={(e) => setNewName(e.currentTarget.value)}
            placeholder="新建精选集名称并加入…"
            aria-label="新建精选集名称"
            maxLength={80}
          />
          <Button size="sm" variant="primary" type="submit" disabled={busy() || !newName().trim()}>
            新建并加入
          </Button>
        </form>
        <Show when={error()}>
          <p class="form-error" role="alert">
            {error()}
          </p>
        </Show>
      </div>
    </Dialog>
  );
}
