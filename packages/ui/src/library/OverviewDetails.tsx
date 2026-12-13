import { createMemo, createSignal, For, Show } from 'solid-js';
import { Button } from '../ui';
import {
  buildTimelineBuckets,
  formatSharePercent,
  statsBinItems,
  type OverviewPick,
} from '../overview-model';
import { equipmentPanels, shootingPeriods } from './overview-actions';
import type { LibraryStats } from '../model';
import './overview-details.css';

export default function OverviewDetails(props: {
  data: LibraryStats;
  onPick: (pick: OverviewPick) => void;
}) {
  const data = () => props.data;
  const timeline = createMemo(() => buildTimelineBuckets(data().days, data().timeline_overlaps));
  const equipment = createMemo(() => equipmentPanels(data()));
  const focalItems = createMemo(() => statsBinItems(data().focal, 'focal'));
  const isoItems = createMemo(() => statsBinItems(data().iso, 'iso'));
  const [back, setBack] = createSignal(0);
  const periods = createMemo(() => shootingPeriods(timeline(), back()));
  const Bars = (barProps: {
    label: string;
    compact?: boolean;
    items: { key: string; tick: string; count: number; title: string; pick?: OverviewPick }[];
  }) => {
    const max = createMemo(() => Math.max(1, ...barProps.items.map((item) => item.count)));
    return (
      <div
        class="ov-bars"
        classList={{
          'ov-bars--compact': barProps.compact,
          'ov-bars--few': barProps.items.length <= 6,
        }}
        role="group"
        aria-label={barProps.label}
      >
        <For each={barProps.items}>
          {(item) => (
            <button
              type="button"
              class="ov-bar"
              disabled={!item.count || !item.pick}
              aria-label={`${item.title}：${item.count} 张`}
              title={`${item.title}：${item.count.toLocaleString()} 张`}
              onClick={() => item.count && item.pick && props.onPick(item.pick)}
            >
              <span class="ov-bar-track">
                <span class="ov-bar-fill" style={{ height: `${(item.count / max()) * 100}%` }}>
                  <Show when={barProps.items.length <= 6 && item.count}>
                    <span class="ov-bar-value" aria-hidden="true">
                      {item.count.toLocaleString()}
                    </span>
                  </Show>
                </span>
              </span>
              <Show when={item.tick}>
                <span class="ov-bar-tick">{item.tick}</span>
              </Show>
            </button>
          )}
        </For>
      </div>
    );
  };

  const Ranked = (rankedProps: {
    rows: { name: string; count: number }[];
    total: number;
    filter: 'camera' | 'lens';
  }) => {
    const max = createMemo(() => Math.max(1, ...rankedProps.rows.map((row) => row.count)));
    return (
      <ul class="ov-ranked">
        <For each={rankedProps.rows}>
          {(row) => (
            <li>
              <button
                type="button"
                title={`${row.name} · ${row.count.toLocaleString()} 张`}
                onClick={() =>
                  props.onPick({ label: row.name, options: { [rankedProps.filter]: row.name } })
                }
              >
                <span class="ov-name">{row.name}</span>
                <span class="ov-meter" aria-hidden="true">
                  <span style={{ width: `${(row.count / max()) * 100}%` }} />
                </span>
                <span class="ov-share">{formatSharePercent(row.count, rankedProps.total)}</span>
                <span class="ov-num">{row.count.toLocaleString()}</span>
              </button>
            </li>
          )}
        </For>
      </ul>
    );
  };

  return (
    <>
      <Show when={periods().rows.length > 0}>
        <section class="ov-card ov-calendar">
          <div class="ov-card-head">
            <h2>拍摄时间</h2>
            <span class="ov-subtitle">{periods().description}</span>
            <Show when={data().undated > 0}>
              <span class="ov-subtitle">{data().undated.toLocaleString()} 张无拍摄时间</span>
            </Show>
            <Show when={periods().last > 0}>
              <div class="ov-calendar-pages">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={periods().page === periods().last}
                  onClick={() => setBack(periods().page + 1)}
                >
                  更早
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!periods().page}
                  onClick={() => setBack(periods().page - 1)}
                >
                  较近
                </Button>
              </div>
            </Show>
          </div>
          <Show
            when={timeline().buckets.length > 1}
            fallback={
              <Show when={periods().rows[0]} keyed>
                {(row) => (
                  <Button variant="ghost" size="sm" onClick={() => props.onPick(row.pick)}>
                    {row.title} · {row.count.toLocaleString()} 张
                  </Button>
                )}
              </Show>
            }
          >
            <Bars label="拍摄时间分布" items={periods().rows} />
          </Show>
        </section>
      </Show>
      <Show
        when={equipment().visible}
        fallback={
          <p class="ov-empty">
            当前照片没有机身、镜头、焦距或 ISO 记录。有拍摄参数时，这里会显示对应统计。
          </p>
        }
      >
        <div class="ov-two-grid">
          <Show when={equipment().camera}>
            <section class="ov-card">
              <div class="ov-card-head">
                <h2>常用机身</h2>
              </div>
              <Ranked rows={data().cameras} total={data().photos} filter="camera" />
            </section>
          </Show>
          <Show when={equipment().lens}>
            <section class="ov-card">
              <div class="ov-card-head">
                <h2>常用镜头</h2>
              </div>
              <Ranked rows={data().lenses} total={data().photos} filter="lens" />
            </section>
          </Show>
          <Show when={equipment().focal}>
            <section class="ov-card">
              <div class="ov-card-head">
                <h2>焦段分布</h2>
                <span class="ov-subtitle">mm</span>
              </div>
              <Bars label="焦段分布" compact items={focalItems()} />
            </section>
          </Show>
          <Show when={equipment().iso}>
            <section class="ov-card">
              <div class="ov-card-head">
                <h2>感光度 ISO</h2>
              </div>
              <Bars label="感光度 ISO" compact items={isoItems()} />
            </section>
          </Show>
        </div>
      </Show>
    </>
  );
}
