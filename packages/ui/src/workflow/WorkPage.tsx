import { createMemo, Show } from 'solid-js';
import { Portal } from 'solid-js/web';
import { desktop, execute } from '../api';
import { KEYS } from '../keymap';
import { Button, EmptyState, IconButton, PageHeader, Segmented } from '../ui';
import { groups } from './model';
import { createWorkSession, type WorkPageProps } from './session';
import WorkList from './WorkList';
import WorkDialog from './WorkDialog';
import WorkDetail from './WorkDetail';
import './workspace.css';
import './detail.css';

export default function WorkPage(props: WorkPageProps) {
  if (!desktop)
    return (
      <EmptyState
        icon="list-check"
        title="请在桌面版中打开工作流"
        description="工作会保存在本机图库中。浏览器演示不会写入工作记录。"
      />
    );
  const session = createWorkSession(props, execute);
  const { store: s, bridge } = session;
  const tabs = createMemo(() =>
    groups.map(({ label, value }) => ({
      value,
      label: `${label} ${s.list().counts[value].toLocaleString()}`,
    })),
  );
  const hasItems = () => s.items().length > 0;
  const newButton = (empty = false) => (
    <Button
      variant="primary"
      shortcut={KEYS.newWork}
      icon="plus"
      disabled={session.busy()}
      aria-label={empty ? '创建第一项工作' : '新建工作'}
      onClick={bridge.newWork}
    >
      {empty ? '创建第一项工作' : '新建工作'}
    </Button>
  );
  return (
    <section class="wf-page" aria-label="工作流">
      <PageHeader
        title="工作流"
        center={() => (
          <Show when={hasItems()}>
            <Segmented label="工作状态" value={s.group()} options={tabs()} onChange={s.filter} />
          </Show>
        )}
        actions={
          <>
            <IconButton
              icon="refresh"
              label="刷新工作和照片标记"
              disabled={s.loading() || session.busy()}
              onClick={() => void s.reload()}
            />
            <Show when={props.libraries.length && hasItems()}>{newButton()}</Show>
          </>
        }
      />
      <Show
        when={!s.failure()}
        fallback={
          <EmptyState
            icon="alert-triangle"
            title="未能读取工作"
            description={s.failure()}
            role="alert"
            actions={<Button onClick={() => void s.reload()}>重新读取</Button>}
          />
        }
      >
        <Show
          when={s.ready()}
          fallback={<EmptyState role="status" title="正在读取工作…" loading icon="list-check" />}
        >
          <Show
            when={hasItems()}
            fallback={
              <EmptyState
                icon="list-check"
                title={props.libraries.length ? '从一组照片开始' : '先添加一个图片库'}
                description={
                  props.libraries.length
                    ? '选择图片库里的文件夹，或从导入历史新建工作。照片标记自动统计，阶段完成由你确认。'
                    : '添加照片后，就能按文件夹或导入批次安排选片、精修和交付。'
                }
                actions={
                  props.libraries.length ? (
                    newButton(true)
                  ) : (
                    <Button variant="primary" onClick={props.onLibrary}>
                      前往图片库
                    </Button>
                  )
                }
              />
            }
          >
            <div class="wf-columns">
              <WorkList store={s} searchIntent={bridge.searchIntent()} />
              <Show
                when={s.current()}
                fallback={
                  <EmptyState
                    icon={s.query() ? 'search' : s.group() === 'pending' ? 'checks' : 'list-check'}
                    title={
                      s.query()
                        ? '没有找到匹配的工作'
                        : s.group() === 'pending'
                          ? '待办已全部处理'
                          : s.group() === 'done'
                            ? '还没有完成的工作'
                            : '还没有归档的工作'
                    }
                    actions={
                      s.query() ? (
                        <Button onClick={() => s.setQuery('')}>清除搜索</Button>
                      ) : s.group() !== 'pending' ? (
                        <Button onClick={() => s.filter('pending')}>回到待办</Button>
                      ) : undefined
                    }
                  />
                }
              >
                {(item) => <WorkDetail work={item()} session={session} />}
              </Show>
            </div>
          </Show>
        </Show>
      </Show>
      <Show when={bridge.draft()} keyed>
        {(draft) => (
          <Portal>
            <WorkDialog
              draft={draft}
              libraries={props.libraries}
              busy={s.writing()}
              error={session.problem()}
              onClose={() => bridge.close()}
              onSubmit={session.save}
            />
          </Portal>
        )}
      </Show>
    </section>
  );
}
