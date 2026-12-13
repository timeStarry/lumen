import { createSignal, For, Show } from 'solid-js';
import Icon from '../Icon';
import { Banner, Button, Drawer, EmptyState, Spinner, StatusDot } from '../ui';
import type { ImportBatch, ImportResult, Library } from '../model';
import { receiptBatch } from '../library/batch-navigation';
import { displayDate } from '../workspace';
import { createFailurePage, type createImportHistory } from './history';
import { importOutcome } from './result-state';

function FailureRows(props: { job: ImportResult }) {
  const page = createFailurePage(props.job);
  return (
    <>
      <Show when={page.paged}>
        <div class="history-pages" role="group" aria-label="失败记录分页">
          <Button size="sm" disabled={page.first()} onClick={page.previous}>
            上一页
          </Button>
          <span role="status">{page.range()}</span>
          <Button size="sm" disabled={page.last()} onClick={page.next}>
            下一页
          </Button>
        </div>
      </Show>
      <For each={page.rows()}>
        {(item) => (
          <p class="history-failure">
            {item.source}：{item.error}
          </p>
        )}
      </For>
    </>
  );
}

export default function ImportHistory(props: {
  history: ReturnType<typeof createImportHistory>;
  currentId?: string;
  libraries: Library[];
  onBatch: (library: Library, batch: ImportBatch, route: 'overview') => void;
  onCreateWork: (batch: ImportBatch) => void;
  statusName: (status: string) => string;
}) {
  const history = props.history;
  const jobs = () => history.jobs().filter((job) => job.id !== props.currentId);
  return (
    <Drawer title="导入历史" onClose={history.close}>
      <Show when={history.problem()}>
        <div class="import-history-problem" role="alert">
          <Banner tone="warn" message={history.problem()} />
          <Show when={jobs().length}>
            <span>下方显示上次读取的记录。</span>
          </Show>
          <Button size="sm" onClick={() => void history.refresh()}>
            重试读取
          </Button>
        </div>
      </Show>
      <Show when={history.busy()}>
        <div class="import-history-pending" role="status">
          <Spinner size="sm" />
          {history.jobs().length ? '正在更新导入历史…' : '正在读取导入历史…'}
        </div>
      </Show>
      <For
        each={jobs()}
        fallback={
          <Show when={!history.busy() && !history.problem()}>
            <EmptyState
              icon="history"
              title={props.currentId ? '暂无其他导入记录' : '暂无导入记录'}
            />
          </Show>
        }
      >
        {(job) => {
          const [expanded, setExpanded] = createSignal(false);
          const state = importOutcome(job);
          const title = state.title ?? props.statusName(job.status);
          return (
            <details
              class={`import-history-item ${job.status}`}
              onToggle={(event) => setExpanded(event.currentTarget.open)}
            >
              <summary>
                <StatusDot
                  state={job.status === 'failed' ? 'bad' : state.warning ? 'warn' : 'ok'}
                  label={title}
                />
                <span class="import-history-text">
                  <b>{title}</b>
                  <small>{displayDate(job.started_at)}</small>
                </span>
                <span class="import-history-count">
                  {job.failed ? `失败 ${job.failed} 项` : `复制 ${job.copied} 项`}
                </span>
                <Icon name="right" size={14} />
              </summary>
              <p>
                复制 {job.copied} 项{state.skipped ? ` · ${state.skipped}` : ''} · 失败 {job.failed}{' '}
                项
              </p>
              <Show when={state.note}>
                <p>{state.note}</p>
              </Show>
              <Show when={state.backup}>
                <p>{state.backup?.message}</p>
              </Show>
              <p class="history-destination">{job.destination}</p>
              <Show when={receiptBatch(job, props.libraries)}>
                {(target) => (
                  <div class="history-links">
                    <Button
                      size="sm"
                      onClick={() => {
                        const { library, item } = target();
                        history.close();
                        props.onBatch(library, item, 'overview');
                      }}
                    >
                      查看本次导入
                    </Button>
                    <Button
                      size="sm"
                      icon="list-check"
                      onClick={() => {
                        props.onCreateWork(target().item);
                      }}
                    >
                      新建工作
                    </Button>
                  </div>
                )}
              </Show>
              <Show when={expanded()}>
                <FailureRows job={job} />
              </Show>
            </details>
          );
        }}
      </For>
    </Drawer>
  );
}
