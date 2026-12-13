import { Index, Show, createMemo, createSignal, createUniqueId } from 'solid-js';
import { execute } from '../api';
import Icon from '../Icon';
import { batchLabel } from '../library/batch-navigation';
import type { Library, LibraryFolders } from '../model';
import { Button, Dialog, Field, IconButton, Select, TextInput } from '../ui';
import type { WorkDraft, WorkFormValues } from './types';
import { createWorkForm, workTextError } from './work-form';
import WorkFolderSearch from './WorkFolderSearch';
import './work-form.css';

type FormState = ReturnType<typeof createWorkForm>;

function StageFields(props: { model: FormState; busy: boolean }) {
  const m = props.model;
  const [expanded, setExpanded] = createSignal(false);
  const summary = () =>
    m
      .stages()
      .map((s) => s.trim() || '未命名')
      .join('  →  ');
  let list!: HTMLDivElement;
  function focus(index: number) {
    queueMicrotask(() => list?.querySelectorAll('input')[index - m.completed]?.focus());
  }
  return (
    <section class="work-form-stages" aria-label="工作阶段">
      <div class="work-form-line">
        <span>工作阶段</span>
        <Show when={!m.finished} fallback={<span>已全部完成</span>}>
          <Button
            size="sm"
            variant="ghost"
            aria-expanded={expanded()}
            disabled={props.busy}
            onClick={() => setExpanded(!expanded())}
          >
            {expanded() ? '收起阶段' : '调整阶段'}
          </Button>
        </Show>
      </div>
      <Show
        when={expanded()}
        fallback={
          <div class="work-stage-summary" title={summary()}>
            {summary()}
          </div>
        }
      >
        <div class="work-form-stage-list" ref={list}>
          <Index each={m.stages()}>
            {(stage, i) => (
              <div class="work-form-step">
                <Show
                  when={m.canEdit(i)}
                  fallback={
                    <>
                      <Icon name="check" />
                      <span class="work-form-path" title={stage()}>
                        {stage()}
                      </span>
                      <span>已完成</span>
                    </>
                  }
                >
                  <span>{i + 1}</span>
                  <TextInput
                    aria-label={`阶段 ${i + 1}`}
                    disabled={props.busy}
                    invalid={!!workTextError(stage(), true)}
                    value={stage()}
                    placeholder="输入阶段名称"
                    onInput={(event) => m.change(i, event.currentTarget.value)}
                  />
                  <IconButton
                    label={`移除阶段 ${i + 1}`}
                    icon="minus"
                    disabled={!m.canRemove(i) || props.busy}
                    onClick={() => {
                      m.remove(i);
                      focus(Math.min(i, m.stages().length - 1));
                    }}
                  />
                </Show>
              </div>
            )}
          </Index>
        </div>
        <div class="work-form-line">
          <span>{m.stages().length} / 12</span>
          <Button
            icon="plus"
            variant="ghost"
            size="sm"
            disabled={!m.canAdd() || props.busy}
            onClick={() => {
              m.add();
              focus(m.stages().length - 1);
            }}
          >
            添加阶段
          </Button>
        </div>
      </Show>
      <Show when={m.stageError()}>
        <span role="alert" class="work-form-alert">
          {m.stageError()}
        </span>
      </Show>
    </section>
  );
}

export default function WorkDialog(props: {
  draft: WorkDraft;
  libraries: Library[];
  busy: boolean;
  error: string;
  onClose: () => void;
  onSubmit: (data: WorkFormValues) => void;
}) {
  const m = createWorkForm(
    props.draft,
    () => props.libraries,
    (library_id) => execute<LibraryFolders>('library.folders', { library_id }),
  );
  const id = createUniqueId();
  const options = createMemo(m.quickFolders);
  const folderName = () => m.folder() || '整个图片库';
  const scope = () =>
    m.imported
      ? `导入 · ${batchLabel(m.imported)}`
      : m.existing?.import_batch_id
        ? '导入批次不可用'
        : folderName();
  const fixedSource = () =>
    `${m.library()?.name ?? m.existing?.library_name ?? '图片库不可用'}  /  ${scope()}`;
  const title = () => (m.searching() ? '搜索目录' : m.existing ? '编辑工作' : '新建工作');
  let folderSelect!: HTMLButtonElement;
  function finishSearch(path?: string) {
    if (path !== undefined) m.chooseFolder(path);
    else m.toggleSearch(false);
    queueMicrotask(() => folderSelect?.focus());
  }
  return (
    <Dialog
      title={title()}
      width={496}
      busy={props.busy}
      onClose={() => (m.searching() ? finishSearch() : props.onClose())}
      footer={
        <Show when={!m.searching()} fallback={<Button onClick={() => finishSearch()}>返回</Button>}>
          <Show when={props.error}>
            <span class="work-form-alert" role="alert">
              {props.error}
            </span>
          </Show>
          <Button variant="ghost" disabled={props.busy} onClick={props.onClose}>
            取消
          </Button>
          <Button
            variant="primary"
            type="submit"
            form={id}
            busy={props.busy}
            disabled={!m.values()}
          >
            {m.existing ? '保存' : '创建工作'}
          </Button>
        </Show>
      }
    >
      <Show when={m.searching()}>
        <WorkFolderSearch model={m} done={finishSearch} />
      </Show>
      <form
        id={id}
        class="work-form"
        hidden={m.searching()}
        onSubmit={(event) => {
          event.preventDefault();
          const data = m.values();
          if (data && !props.busy) props.onSubmit(data);
        }}
        onKeyDown={(event) => {
          if (event.isComposing) event.stopPropagation();
        }}
      >
        <Field label="工作名称" error={workTextError(m.name())}>
          {(field, help) => (
            <TextInput
              id={field}
              aria-describedby={help}
              invalid={!!workTextError(m.name())}
              disabled={props.busy}
              value={m.name()}
              placeholder="给这项工作起个名字"
              onFocus={(event) => m.suggested() && event.currentTarget.select()}
              onInput={(event) => m.rename(event.currentTarget.value)}
            />
          )}
        </Field>
        <div class="work-form-source">
          <Show
            when={!m.fixed}
            fallback={
              <>
                <span>照片来源</span>
                <div class="work-form-path" title={fixedSource()}>
                  {fixedSource()}
                </div>
              </>
            }
          >
            <div class="work-form-selects">
              <Field label="图片库">
                {(field) => (
                  <Select
                    id={field}
                    value={m.libraryId()}
                    title={m.library()?.name}
                    disabled={props.busy}
                    placeholder="选择图片库"
                    onChange={m.chooseLibrary}
                    options={m.visible().map(({ id: value, name: label }) => ({ value, label }))}
                  />
                )}
              </Field>
              <Field label="目录">
                {(field) => (
                  <div class="work-form-directory">
                    <Select
                      id={field}
                      ref={folderSelect}
                      value={'/' + m.folder()}
                      options={options()}
                      title={folderName()}
                      placeholder={folderName()}
                      disabled={props.busy || m.loading() || !!m.failure() || m.missing()}
                      onChange={(key) =>
                        key === '__search' ? m.toggleSearch(true) : m.chooseFolder(key.slice(1))
                      }
                    />
                    <IconButton
                      label="搜索目录"
                      icon="search"
                      disabled={options().length < 2 || props.busy || m.missing()}
                      onClick={() => m.toggleSearch(true)}
                    />
                  </div>
                )}
              </Field>
            </div>
          </Show>
          <Show
            when={m.sourceError()}
            fallback={
              <Show when={!m.fixed}>
                <span role="status">
                  {m.loading() ? '正在读取目录…' : '包含子目录。新增照片会自动纳入这项工作。'}
                </span>
              </Show>
            }
          >
            <div class="work-form-line">
              <span class="work-form-alert" role="alert">
                {m.sourceError()}
              </span>
              <Show when={m.failure() && !m.missing()}>
                <Button size="sm" disabled={props.busy} onClick={() => void m.retry()}>
                  重试
                </Button>
              </Show>
            </div>
          </Show>
        </div>
        <StageFields model={m} busy={props.busy} />
        <div class="work-form-hint">
          {m.existing
            ? '照片来源和已完成阶段已锁定。'
            : '照片标记与图片库同步，工作阶段由你逐项确认。'}
        </div>
      </form>
    </Dialog>
  );
}
