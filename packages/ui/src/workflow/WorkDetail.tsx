import { createEffect, For, Index, on, Show } from 'solid-js';
import Icon from '../Icon';
import { Button } from '../ui';
import OverviewPhoto from '../library/OverviewPhoto';
import MarkBreakdown from '../library/MarkBreakdown';
import { displayDate } from '../workspace';
import { sourceName } from './model';
import type { WorkSession } from './session';
import type { Workflow } from './types';

type Detail = { work: Workflow; session: WorkSession };

function Stages(props: Detail) {
  const { store, busy, photos } = props.session;
  const work = () => props.work;
  const step = () => work().completed;
  const disabled = () => busy() || !photos.library() || work().archived;
  const title = () => work().stages[step()];
  return (
    <section class="wf-stages" aria-label="工作阶段">
      <div class="wf-heading">
        <h3>工作阶段</h3>
        <span role="status" aria-live="polite">
          已完成 {step()} / {work().stages.length}
        </span>
      </div>
      <ol>
        <Index each={work().stages}>
          {(stage, i) => (
            <li aria-current={step() === i ? 'step' : undefined} classList={{ passed: step() > i }}>
              <span class="wf-marker" aria-hidden="true">
                <Show when={step() > i} fallback={i + 1}>
                  <Icon name="check" size={15} />
                </Show>
              </span>
              <span class="wf-stage-name" title={stage()}>
                {stage()}
              </span>
              <Show when={step() === i && !work().archived && photos.library()}>
                <Button
                  size="sm"
                  icon="check"
                  disabled={disabled()}
                  aria-label={`完成「${title()}」`}
                  onKeyDown={(event) => {
                    if (event.repeat) event.preventDefault();
                  }}
                  onClick={(event) => {
                    if (event.detail < 2 && !disabled())
                      void store.update(work(), { completed: step() + 1 });
                  }}
                >
                  确认完成
                </Button>
              </Show>
            </li>
          )}
        </Index>
      </ol>
      <Show when={step() > 0 && !work().archived && photos.library()}>
        <Button
          variant="ghost"
          size="sm"
          icon="arrow-back-up"
          disabled={disabled()}
          title={`重新打开「${work().stages[step() - 1]}」`}
          onClick={(e) => {
            if (e.detail < 2) void store.update(work(), { completed: step() - 1 });
          }}
        >
          {title() ? '退回上一阶段' : '重新打开工作'}
        </Button>
      </Show>
      <Show when={!step() && !work().archived && photos.library()}>
        <p>确认后进入下一阶段，只影响这项工作。</p>
      </Show>
    </section>
  );
}

function Photos(props: Detail) {
  const { photos, open, busy } = props.session;
  return (
    <section class="wf-marks" aria-label="照片标记">
      <div class="wf-heading">
        <h3>照片标记</h3>
        <Show when={photos.stats() && !photos.failure()}>
          <span>
            已标记 {(photos.stats()!.photos - photos.stats()!.unprocessed).toLocaleString()} /{' '}
            {photos.stats()!.photos.toLocaleString()} 张
          </span>
        </Show>
      </div>
      <Show
        when={photos.library()}
        fallback={
          <p role="status">
            {props.work.source_unavailable
              ? '原图片库或导入批次已失效。工作进度已保留，可以归档。'
              : '暂时找不到图片库，请检查它是否已隐藏。'}
          </p>
        }
      >
        <Show
          when={!photos.failure()}
          fallback={
            <div role="alert">
              <p class="wf-error">{photos.failure()}</p>
              <Button size="sm" onClick={photos.retry}>
                重试读取标记
              </Button>
            </div>
          }
        >
          <Show when={photos.stats()} fallback={<p role="status">正在读取照片标记…</p>}>
            {(stats) => (
              <Show
                when={stats().photos > 0}
                fallback={<p>当前范围没有可用照片，工作进度已保留。</p>}
              >
                <MarkBreakdown
                  groups={photos.review()!.groups}
                  disabled={busy()}
                  onPick={(pick) => open('photos', pick)}
                />
                <div class="wf-buttons">
                  <Show
                    when={
                      photos.action()?.route !== 'cull' &&
                      photos.review()?.action &&
                      !props.work.archived &&
                      props.work.completed < props.work.stages.length
                    }
                  >
                    <Button icon="flag" disabled={busy()} onClick={() => open('cull')}>
                      打开选片
                    </Button>
                  </Show>
                  <Show when={photos.action()?.pick}>
                    <Button variant="ghost" disabled={busy()} onClick={() => open('photos')}>
                      查看全部照片
                    </Button>
                  </Show>
                </div>
                <p>同一张照片的旗标和星级在各项工作间共享。</p>
              </Show>
            )}
          </Show>
        </Show>
      </Show>
    </section>
  );
}

export default function WorkDetail(props: Detail) {
  const { photos, bridge, store, busy, open } = props.session;
  const work = () => props.work;
  const path = () => `${work().library_name}  /  ${sourceName(work())}`;
  let panel!: HTMLElement;
  createEffect(
    on(
      () => work().id,
      () => {
        panel.scrollTop = 0;
      },
    ),
  );
  return (
    <article ref={panel} class="wf-detail" aria-label="工作详情">
      <div class="wf-inner">
        <header class="wf-head">
          <div>
            <h2 title={work().name}>{work().name}</h2>
            <div class="wf-source">
              <Icon name={work().import_batch_id ? 'download' : 'folder'} size={15} />
              <span title={path()}>{path()}</span>
            </div>
          </div>
          <div class="wf-buttons">
            <Show when={!work().archived && photos.library()}>
              <Button
                icon="pencil"
                variant="ghost"
                disabled={busy()}
                onClick={() => bridge.edit(work())}
              >
                编辑工作
              </Button>
            </Show>
            <Button
              icon={work().archived ? 'restore' : 'archive'}
              variant="ghost"
              disabled={busy()}
              onClick={() => void store.update(work(), { archived: !work().archived })}
            >
              {work().archived ? '恢复工作' : '归档'}
            </Button>
            <Show when={photos.action()}>
              {(action) => (
                <Button
                  variant="primary"
                  icon={action().route === 'cull' ? 'flag' : 'grid'}
                  disabled={busy()}
                  title={action().hint}
                  onClick={() => open(action().route, action().pick)}
                >
                  {action().label}
                </Button>
              )}
            </Show>
          </div>
        </header>
        <Show
          when={
            photos.library() &&
            !photos.failure() &&
            photos.photos().length > 0 &&
            photos.stats()?.photos
          }
        >
          <div class="ov-strip wf-contact" role="group" aria-label="工作中的照片">
            <For each={photos.photos()}>
              {(asset) => (
                <OverviewPhoto
                  asset={asset}
                  cachedOnly={photos.cachedOnly(asset)}
                  onOpen={(item) => open({ preview: item.id })}
                />
              )}
            </For>
          </div>
        </Show>
        <div class="wf-info">
          <Stages {...props} />
          <Photos {...props} />
        </div>
        <footer>
          <span>最近更新于 {displayDate(work().updated_at)}</span>
          <Show when={work().archived || work().completed === work().stages.length}>
            <Button icon="left" variant="ghost" size="sm" onClick={() => store.filter('pending')}>
              回到待办
            </Button>
          </Show>
        </footer>
      </div>
    </article>
  );
}
