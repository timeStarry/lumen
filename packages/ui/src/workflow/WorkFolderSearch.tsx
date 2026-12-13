import { For, Show, createMemo, onMount } from 'solid-js';
import Icon from '../Icon';
import { Button, IconButton, TextInput } from '../ui';
import type { createWorkForm } from './work-form';

type FormState = ReturnType<typeof createWorkForm>;

export default function WorkFolderSearch(props: {
  model: FormState;
  done: (path: string) => void;
}) {
  const m = props.model;
  const hits = createMemo(m.results);
  let input!: HTMLInputElement;
  let list!: HTMLDivElement;
  onMount(() => input.focus());
  return (
    <div class="work-search-folders">
      <TextInput
        ref={input}
        aria-label="搜索目录"
        icon="search"
        placeholder="输入目录名或相对路径"
        value={m.query()}
        onInput={(event) => m.search(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.isComposing) return event.stopPropagation();
          if (event.key !== 'Enter' && event.key !== 'ArrowDown') return;
          event.preventDefault();
          if (event.key === 'Enter' && hits().total === 1) props.done(hits().paths[0]);
          else list.querySelector('button')?.focus();
        }}
      />
      <div class="work-form-line">
        <span role="status">
          {hits().total ? `找到 ${hits().total.toLocaleString()} 个目录` : '没有匹配的目录'}
        </span>
        <Show when={hits().pages > 1}>
          <IconButton
            icon="chevron-left"
            label="上一页"
            size="sm"
            disabled={!hits().index}
            onClick={() => m.setPage(hits().index - 1)}
          />
          <span>
            {hits().index + 1} / {hits().pages}
          </span>
          <IconButton
            icon="chevron-right"
            label="下一页"
            size="sm"
            disabled={hits().index + 1 === hits().pages}
            onClick={() => m.setPage(hits().index + 1)}
          />
        </Show>
      </div>
      <div class="work-search-hits" ref={list}>
        <For each={hits().paths}>
          {(path) => (
            <Button variant="ghost" icon="folder" title={path} onClick={() => props.done(path)}>
              <span class="work-form-path">{path}</span>
              <Show when={m.folder() === path}>
                <Icon name="check" />
              </Show>
            </Button>
          )}
        </For>
      </div>
    </div>
  );
}
