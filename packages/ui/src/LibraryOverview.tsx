import { createMemo, createResource, For, Show } from 'solid-js';
import { execute } from './api';
import Icon from './Icon';
import { Button, EmptyState } from './ui';
import EmptyPhotos from './library/EmptyPhotos';
import {
  errorMessage,
  type Asset,
  type AssetListOptions,
  type ImportBatch,
  type LibraryStats,
} from './model';
import { formatStorageBytes, type OverviewPick } from './overview-model';
import { batchLabel } from './library/batch-navigation';
import {
  contactSheet,
  overviewAction,
  overviewBatches,
  overviewDays,
  overviewQuery,
} from './library/overview-actions';
import OverviewDetails from './library/OverviewDetails';
import OverviewPhoto from './library/OverviewPhoto';
import MarkBreakdown from './library/MarkBreakdown';
import './library/overview.css';

export type { OverviewPick };

export default function LibraryOverview(props: {
  options: AssetListOptions;
  items: Asset[];
  cachedOnly: boolean;
  batches: ImportBatch[];
  batch?: ImportBatch;
  refreshToken: string;
  scanning?: boolean;
  onPick: (pick: OverviewPick) => void;
  onCull: (pick: OverviewPick) => void;
  onOpen: (item: Asset) => void;
  onGrid: () => void;
  onClear?: () => void;
  onReturn?: () => void;
  onWork?: () => void;
  onBatch: (batch: ImportBatch) => void;
  onCollect: (batch: ImportBatch) => void;
  onCreateWork: (batch: ImportBatch) => void;
}) {
  const query = createMemo(() => overviewQuery(props.options));
  const revision = createMemo(() => JSON.stringify([query(), props.refreshToken]));
  const [stats, { refetch }] = createResource(revision, async (key) => {
    const [scope] = JSON.parse(key);
    try {
      const data = await execute<LibraryStats>('asset.stats', JSON.parse(scope));
      if (!data || !Number.isFinite(data.photos)) throw new Error('暂时无法读取这个范围的统计。');
      return { data, scope };
    } catch (error) {
      throw new Error(errorMessage(error));
    }
  });
  const data = () => {
    if (stats.error) return;
    const result = stats();
    return result?.scope === query() ? result.data : undefined;
  };
  const recent = createMemo(() => overviewBatches(props.options, props.batches));
  const sheet = createMemo(() => contactSheet(props.items));
  return (
    <div class="library-overview" role="region" aria-label="图片库概览" aria-busy={stats.loading}>
      <Show when={stats.loading && !data()}>
        <EmptyState icon="chart-bar" loading role="status" title="正在读取统计…" />
      </Show>
      <Show when={stats.error}>
        <div class="ov-error" role="alert">
          <p>{errorMessage(stats.error)}</p>
          <Button onClick={() => void refetch()}>重试读取统计</Button>
        </div>
      </Show>
      <Show when={data()}>
        {(current) => {
          const selection = createMemo(() => overviewAction(current()));
          const dates = createMemo(() => overviewDays(current().days));
          return (
            <Show
              when={current().photos > 0}
              fallback={
                <EmptyPhotos
                  overview
                  batch={!!props.batch}
                  scanning={props.scanning}
                  onClear={props.onClear}
                  onReturn={props.onReturn}
                  onWork={props.onWork}
                  onDefault={props.onGrid}
                />
              }
            >
              <section class="ov-continue" aria-label="选片建议">
                <div class="ov-lead">
                  <div class="ov-scope">
                    <span>{current().photos.toLocaleString()} 张照片</span>
                    <span>{current().files.toLocaleString()} 个文件</span>
                    <span>{formatStorageBytes(current().bytes)}</span>
                  </div>
                  <Show when={selection().action}>
                    {(action) => (
                      <>
                        <h2>
                          {action().group.count.toLocaleString()} 张{action().title}
                        </h2>
                        <p>{action().note}</p>
                        <div class="ov-controls">
                          <Button
                            variant="primary"
                            icon="flag"
                            onClick={() => props.onCull(action().group.pick)}
                          >
                            {action().button}
                          </Button>
                          <Button variant="ghost" onClick={props.onGrid}>
                            查看照片
                          </Button>
                        </div>
                      </>
                    )}
                  </Show>
                </div>
                <Show when={sheet().length}>
                  <div class="ov-strip" role="group" aria-label="当前范围的照片">
                    <For each={sheet()}>
                      {(asset) => (
                        <OverviewPhoto
                          asset={asset}
                          cachedOnly={props.cachedOnly}
                          onOpen={props.onOpen}
                        />
                      )}
                    </For>
                  </div>
                </Show>
              </section>
              <div class="ov-work">
                <section class="ov-section" aria-label="按标记查看">
                  <h2>选片标记</h2>
                  <MarkBreakdown groups={selection().groups} onPick={props.onPick} />
                </section>
                <section class="ov-section ov-browse">
                  <Show when={props.batch}>
                    {(item) => (
                      <div class="ov-batch">
                        <div>
                          <h2>本次导入</h2>
                          <span>{batchLabel(item())}</span>
                        </div>
                        <Button
                          size="sm"
                          icon="list-check"
                          onClick={() => props.onCreateWork(item())}
                        >
                          用整批新建工作
                        </Button>
                        <Button size="sm" icon="bookmark" onClick={() => props.onCollect(item())}>
                          保存整批为精选集
                        </Button>
                      </div>
                    )}
                  </Show>
                  <Show
                    when={recent().length}
                    fallback={
                      <>
                        <h2>最近拍摄</h2>
                        <For each={dates()} fallback={<p class="ov-empty">没有可用的拍摄日期</p>}>
                          {(item) => (
                            <button
                              type="button"
                              class="ov-row"
                              onClick={() => props.onPick(item.pick)}
                            >
                              <span>{item.day}</span>
                              <b>{item.count.toLocaleString()} 张</b>
                              <Icon name="chevron-right" size={14} />
                            </button>
                          )}
                        </For>
                      </>
                    }
                  >
                    <h2>最近导入</h2>
                    <For each={recent()}>
                      {(item) => (
                        <button type="button" class="ov-row" onClick={() => props.onBatch(item)}>
                          <span>{batchLabel(item)}</span>
                          <b>{item.asset_count.toLocaleString()} 个文件</b>
                          <Icon name="chevron-right" size={14} />
                        </button>
                      )}
                    </For>
                  </Show>
                </section>
              </div>
              <OverviewDetails data={current()} onPick={props.onPick} />
            </Show>
          );
        }}
      </Show>
    </div>
  );
}
