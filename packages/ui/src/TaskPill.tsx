import { For, Show, createEffect, createMemo, createSignal, onCleanup } from 'solid-js';
import { Portal } from 'solid-js/web';
import Icon from './Icon';
import { Button, IconButton, Progress, Spinner } from './ui';
import { estimateTaskEta, type BackgroundTask, type TaskCenter } from './tasks';
import './TaskPill.css';

const VIEWPORT_GAP = 8;
const POPOVER_WIDTH = 300;
const POPOVER_MAX_HEIGHT = 360;

/**
 * Compact header status pill and popover for non-blocking background jobs
 * (scans, preview pre-generation, exports) so users can keep culling uninterrupted.
 */
export default function TaskPill(props: { tasks: TaskCenter }) {
  let trigger!: HTMLButtonElement;
  let popoverEl: HTMLDivElement | undefined;
  const [open, setOpen] = createSignal(false);
  const [coords, setCoords] = createSignal({ left: VIEWPORT_GAP, top: VIEWPORT_GAP });
  const [now, setNow] = createSignal(Date.now());
  const all = () => props.tasks.tasks();
  const rows = createMemo(() => new Map(all().map((item) => [item.id, item])));
  const active = () => props.tasks.running();
  const failed = () => props.tasks.failedCount();

  createEffect(() => {
    if (!open() || active().length === 0) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });

  function taskDetailLine(task: BackgroundTask): string {
    if (task.error) return task.error;
    if (task.cancelling) return '正在停止…';
    const eta = task.status === 'running' ? estimateTaskEta(task, now()) : undefined;
    if (task.detail && eta) return `${task.detail} · 剩余${eta}`;
    if (eta) return `剩余${eta}`;
    return task.detail || '';
  }

  function updateCoords() {
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const vw = window.innerWidth || document.documentElement.clientWidth || 1024;
    const vh = window.innerHeight || document.documentElement.clientHeight || 768;
    const width = popoverEl?.offsetWidth || POPOVER_WIDTH;
    const height = Math.min(popoverEl?.offsetHeight || 220, POPOVER_MAX_HEIGHT);
    const left = Math.max(VIEWPORT_GAP, Math.min(rect.right - width, vw - width - VIEWPORT_GAP));
    const below = rect.bottom + VIEWPORT_GAP;
    const top =
      below + height <= vh - VIEWPORT_GAP
        ? below
        : Math.max(VIEWPORT_GAP, rect.top - height - VIEWPORT_GAP);
    setCoords({ left: Math.round(left), top: Math.round(top) });
  }

  createEffect(() => {
    if (!open()) return;
    updateCoords();
    requestAnimationFrame(() => updateCoords());
    const onResize = () => updateCoords();
    const onScroll = (event: Event) => {
      if (popoverEl && event.target instanceof Node && popoverEl.contains(event.target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setOpen(false);
        trigger?.focus({ preventScroll: true });
      }
    };
    window.addEventListener('resize', onResize);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('keydown', onKeyDown);
    onCleanup(() => {
      window.removeEventListener('resize', onResize);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('keydown', onKeyDown);
    });
  });

  createEffect(() => {
    if (!all().length && open()) setOpen(false);
  });

  function settledIcon(status?: BackgroundTask['status']) {
    if (status === 'failed') return 'alert-circle';
    if (status === 'cancelled') return 'close';
    if (status === 'skipped') return 'minus';
    return 'circle-check';
  }

  const lastStatus = () => {
    if (failed() > 0) return 'failed';
    return all().reduce<BackgroundTask | undefined>(
      (latest, item) => ((item.finishedAt ?? 0) > (latest?.finishedAt ?? 0) ? item : latest),
      undefined,
    )?.status;
  };

  const summary = () => {
    const running = active();
    if (running.length === 1) {
      const current = running[0];
      if (current.total && current.total > 0) {
        return `${current.title} ${current.processed ?? 0}/${current.total}`;
      }
      return current.title;
    }
    if (running.length > 1) return `${running.length} 项后台任务`;
    if (failed() > 0) return `${failed()} 项任务失败`;
    if (lastStatus() === 'cancelled') return '后台任务已取消';
    if (lastStatus() === 'skipped') return '后台任务已跳过';
    return '后台任务已完成';
  };

  function progressRatio(task?: BackgroundTask) {
    if (!task?.total || task.total <= 0) return undefined;
    return Math.max(0, Math.min(1, (task.processed ?? 0) / task.total));
  }
  const pillRatio = () => (active().length === 1 ? progressRatio(active()[0]) : undefined);

  return (
    <Show when={all().length > 0}>
      <div class="task-pill-anchor">
        <button
          ref={trigger}
          type="button"
          class={`task-pill-trigger${failed() > 0 && active().length === 0 ? ' is-failed' : ''}`}
          aria-label={summary().startsWith('后台任务') ? summary() : `后台任务：${summary()}`}
          aria-expanded={open()}
          aria-haspopup="dialog"
          onClick={() => {
            const next = !open();
            if (next) updateCoords();
            setOpen(next);
          }}
        >
          <Show
            when={active().length > 0}
            fallback={<Icon name={settledIcon(lastStatus())} size={14} />}
          >
            <Spinner size="sm" />
          </Show>
          <span class="task-pill-label" title={summary()}>
            {summary()}
          </span>
          <Show when={pillRatio() !== undefined}>
            <span class="task-pill-bar" aria-hidden="true">
              <span style={{ transform: `scaleX(${pillRatio()!})` }} />
            </span>
          </Show>
        </button>

        <Show when={open()}>
          <Portal>
            <button
              type="button"
              class="task-pill-scrim"
              tabIndex={-1}
              aria-label="关闭后台任务列表"
              onClick={() => setOpen(false)}
            />
            <div
              ref={popoverEl}
              class="task-pill-popover"
              role="dialog"
              aria-label="后台任务列表"
              style={{ left: `${coords().left}px`, top: `${coords().top}px` }}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  setOpen(false);
                  trigger?.focus();
                }
              }}
            >
              <div class="task-pill-head">
                <strong>后台任务</strong>
                <Show when={all().some((t) => t.status !== 'running')}>
                  <Button size="sm" variant="ghost" onClick={() => props.tasks.clearFinished()}>
                    清除已结束
                  </Button>
                </Show>
              </div>
              <ul class="task-pill-list">
                <For each={Array.from(rows().keys())}>
                  {(id) => {
                    // Keep the cancel button mounted (and focused) as progress arrives.
                    const initial = rows().get(id)!;
                    const task = () => rows().get(id) ?? initial;
                    return (
                      <li class={`task-pill-row is-${task().status}`}>
                        <div class="task-pill-row-top">
                          <span class="task-pill-row-icon">
                            <Show
                              when={task().status === 'running'}
                              fallback={<Icon name={settledIcon(task().status)} size={14} />}
                            >
                              <Spinner size="sm" />
                            </Show>
                          </span>
                          <span class="task-pill-row-title" title={task().title}>
                            {task().title}
                          </span>
                          <Show when={task().status === 'running' && task().onCancel}>
                            <IconButton
                              size="xs"
                              icon="close"
                              tipAlign="end"
                              disabled={task().cancelling}
                              label={task().cancelLabel || `停止 ${task().title}`}
                              onClick={() => task().onCancel?.()}
                            />
                          </Show>
                          <Show when={task().status !== 'running'}>
                            <IconButton
                              size="xs"
                              icon="close"
                              tipAlign="end"
                              label={`移除 ${task().title}`}
                              onClick={() => props.tasks.dismiss(task().id)}
                            />
                          </Show>
                        </div>
                        <Show when={task().status === 'running'}>
                          <Progress
                            value={progressRatio(task())}
                            label={task().progressLabel || task().title}
                          />
                        </Show>
                        <Show when={taskDetailLine(task())}>
                          <p class="task-pill-row-detail">{taskDetailLine(task())}</p>
                        </Show>
                      </li>
                    );
                  }}
                </For>
              </ul>
            </div>
          </Portal>
        </Show>
      </div>
    </Show>
  );
}
