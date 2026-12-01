import { For, Show, createEffect, on } from 'solid-js';
import Icon from './Icon';
import { Thumbnail } from './PhotoView';
import type { Asset } from './model';
import './Filmstrip.css';

export type FilmstripMode = 'view' | 'cull' | 'edit';

/**
 * Universal bottom filmstrip shared across View, Cull, and Edit modes.
 * Each mode surfaces only the corner badges most relevant to its workflow.
 */
export default function Filmstrip(props: {
  ids: string[];
  items: Record<string, Asset>;
  current?: string;
  mode: FilmstripMode;
  seen: Set<string>;
  /** Slot ID currently holding unsaved draft edits in Edit mode. */
  dirtySlotId?: string | null;
  onSelect: (id: string) => void;
}) {
  let strip!: HTMLDivElement;

  const windowed = () => {
    const index = Math.max(0, props.ids.indexOf(props.current || ''));
    const start = Math.max(0, index - 40);
    return props.ids.slice(start, index + 41);
  };

  createEffect(
    on(
      () => props.current,
      (current) =>
        queueMicrotask(() =>
          strip
            ?.querySelector<HTMLElement>(`[data-id="${CSS.escape(current || '')}"]`)
            ?.scrollIntoView({ block: 'nearest', inline: 'center' }),
        ),
    ),
  );

  return (
    <div
      ref={strip}
      class={`filmstrip filmstrip--${props.mode}`}
      role="listbox"
      aria-label="底部胶片条"
      data-testid="viewer-filmstrip"
    >
      <For each={windowed()}>
        {(id) => {
          const item = () => props.items[id];
          const isCurrent = () => id === props.current;
          const isDirtyDraft = () => props.mode === 'edit' && props.dirtySlotId === id;

          return (
            <div
              class="filmstrip-item"
              classList={{
                current: isCurrent(),
                seen: props.mode === 'cull' ? props.seen.has(id) : true,
                rejected: props.mode === 'cull' && item()?.flag === 'reject',
              }}
              data-id={id}
            >
              <Show when={item()} fallback={<span class="filmstrip-empty" />}>
                {(loaded) => (
                  <>
                    <Thumbnail
                      asset={loaded()}
                      tier="t256"
                      compact
                      tabbable={false}
                      selected={isCurrent()}
                      onSelect={() => props.onSelect(id)}
                      onOpen={() => props.onSelect(id)}
                    />
                    {/* Cull mode: bold Pick/Reject flag badge + rating + bottom status stripe */}
                    <Show when={props.mode === 'cull'}>
                      <Show when={loaded().flag === 'pick' || loaded().flag === 'reject'}>
                        <span class={`filmstrip-flag-badge ${loaded().flag}`} aria-hidden="true">
                          <Icon
                            name={loaded().flag === 'pick' ? 'flag-check' : 'flag-x'}
                            size={11}
                          />
                        </span>
                        <span class={`filmstrip-stripe ${loaded().flag}`} aria-hidden="true" />
                      </Show>
                      <Show when={loaded().rating > 0}>
                        <span class="filmstrip-stars" aria-hidden="true">
                          {'★'.repeat(loaded().rating)}
                        </span>
                      </Show>
                    </Show>

                    {/* Edit mode: saving indicator + compact star badge + subtle flag icon */}
                    <Show when={props.mode === 'edit'}>
                      <Show when={isDirtyDraft()}>
                        <span
                          class="filmstrip-draft-dot"
                          classList={{ 'has-color': Boolean(loaded().color_label && loaded().color_label !== 'none') }}
                          title="正在同步无损编辑"
                          aria-label="正在同步"
                        />
                      </Show>
                      <Show when={loaded().flag === 'pick' || loaded().flag === 'reject'}>
                        <span class={`filmstrip-mini-flag ${loaded().flag}`} aria-hidden="true">
                          <Icon
                            name={loaded().flag === 'pick' ? 'flag-check' : 'flag-x'}
                            size={10}
                          />
                        </span>
                      </Show>
                      <Show when={loaded().rating > 0}>
                        <span
                          class="filmstrip-edit-star"
                          classList={{ 'offset-flag': loaded().flag === 'pick' || loaded().flag === 'reject' }}
                          aria-hidden="true"
                        >
                          ★{loaded().rating}
                        </span>
                      </Show>
                    </Show>

                    {/* View mode: subtle non-intrusive flag icon (Thumbnail already renders edited/crop badge) */}
                    <Show when={props.mode === 'view'}>
                      <Show when={loaded().flag === 'pick' || loaded().flag === 'reject'}>
                        <span class={`filmstrip-mini-flag ${loaded().flag}`} aria-hidden="true">
                          <Icon
                            name={loaded().flag === 'pick' ? 'flag-check' : 'flag-x'}
                            size={10}
                          />
                        </span>
                      </Show>
                    </Show>
                  </>
                )}
              </Show>
            </div>
          );
        }}
      </For>
    </div>
  );
}
