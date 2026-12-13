import { createEffect, createMemo, For, Index, on, onCleanup, onMount, Show } from 'solid-js';
import { KEYS } from '../keymap';
import { TextInput } from '../ui';
import { createWorkWindow, ROW_HEIGHT } from './list-window';
import { sourceName } from './model';
import type { WorkStore } from './store';

export default function WorkList(props: { store: WorkStore; searchIntent: number }) {
  const s = props.store;
  const list = createWorkWindow(s);
  let scroller!: HTMLDivElement;
  let input!: HTMLInputElement;
  function reveal() {
    if (!scroller?.clientHeight) return;
    list.setHeight(scroller.clientHeight);
    const next = list.reveal();
    list.setTop(next);
    scroller.scrollTop = next;
  }
  onMount(() => {
    const observer = new ResizeObserver(reveal);
    observer.observe(scroller);
    onCleanup(() => observer.disconnect());
  });
  createEffect(on([list.selected, () => s.current()?.id, s.ready], reveal));
  createEffect(
    on(
      () => props.searchIntent,
      () => {
        input.focus();
        input.select();
      },
      { defer: true },
    ),
  );
  const activeId = createMemo(() => {
    const index = list.selected();
    const range = list.window();
    if (index >= range.start && index < range.end) return `work-${index}`;
  });
  return (
    <aside class="wf-list" aria-label="工作列表">
      <div class="wf-find">
        <TextInput
          type="search"
          icon="search"
          ref={input}
          value={s.query()}
          shortcut={KEYS.search}
          placeholder="搜索工作或目录"
          aria-label="搜索工作"
          onInput={(e) => s.setQuery(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.isComposing) return;
            if ((e.key === 'ArrowDown' || e.key === 'Enter') && s.current()) {
              e.preventDefault();
              scroller.focus();
              reveal();
            }
            if (e.key === 'Escape') {
              e.preventDefault();
              if (s.query()) s.setQuery('');
              else scroller.focus();
            }
          }}
        />
      </div>
      <div
        ref={scroller}
        role="listbox"
        class="wf-rows"
        aria-label="选择工作"
        aria-activedescendant={activeId()}
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
          if (list.move(e.key)) {
            e.preventDefault();
            reveal();
          }
        }}
        onScroll={(e) => list.setTop(e.currentTarget.scrollTop)}
      >
        <Show
          when={s.list().rows.length}
          fallback={<p class="wf-empty-list">{s.query() ? '没有匹配的工作' : '这里还没有工作'}</p>}
        >
          <div style={{ height: `${list.window().height}px` }}>
            <div style={{ transform: `translateY(${list.window().start * ROW_HEIGHT}px)` }}>
              <Index each={list.visible()}>
                {(item, i) => {
                  const index = () => list.window().start + i;
                  const stage = () => item().stages[item().completed] || '已完成';
                  const path = () => `${item().library_name} / ${sourceName(item())}`;
                  return (
                    <div
                      id={`work-${index()}`}
                      role="option"
                      aria-posinset={index() + 1}
                      aria-setsize={s.list().rows.length}
                      aria-selected={s.current()?.id === item().id}
                      class="wf-option"
                      style={{ height: `${ROW_HEIGHT}px` }}
                      onClick={() => {
                        scroller.focus({ preventScroll: true });
                        s.choose(item().id);
                      }}
                    >
                      <strong title={item().name}>{item().name}</strong>
                      <span class="wf-path" title={path()}>
                        {path()}
                      </span>
                      <div class="wf-progress">
                        <span title={stage()}>
                          {item().source_unavailable ? '来源失效' : stage()}
                        </span>
                        <span class="wf-ticks" aria-hidden="true">
                          <For each={item().stages}>
                            {(_, j) => <i classList={{ done: j() < item().completed }} />}
                          </For>
                        </span>
                        <span
                          aria-label={`已完成 ${item().completed} 个阶段，共 ${item().stages.length} 个`}
                        >
                          {item().completed} / {item().stages.length}
                        </span>
                      </div>
                    </div>
                  );
                }}
              </Index>
            </div>
          </div>
        </Show>
      </div>
    </aside>
  );
}
