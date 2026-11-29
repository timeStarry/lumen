import { For, Show, createMemo, createSignal } from 'solid-js';
import { bytes, type ImportItem, type ImportPlan } from '../model';
import { dateSourceName } from '../workspace';
import { Badge, Button, Checkbox, EmptyState, Segmented } from '../ui';
import { ImportSelectionBar, isSelectableImportItem } from './ImportExtras';
import {
  classifyImportItemKind,
  computeImportPlanStats,
  extractImportItemDay,
  type ImportMediaKind,
  type ImportPlanStats,
  type ReviewFilter,
} from './import-plan-stats';

export {
  classifyImportItemKind,
  computeImportPlanStats,
  extractImportItemDay,
  type ImportMediaKind,
  type ImportPlanStats,
  type ReviewFilter,
};

const INITIAL_DAY_LIMIT = 48;

function fileExtensionLabel(path: string): string {
  const dot = path.lastIndexOf('.');
  return dot >= 0 ? path.slice(dot + 1).toUpperCase().slice(0, 6) : 'FILE';
}

function splitRelativePath(path: string): [string, string] {
  const idx = path.lastIndexOf('/');
  return idx < 0 ? ['', path] : [path.slice(0, idx), path.slice(idx + 1)];
}

export default function ImportPlanView(props: {
  plan: ImportPlan;
  filter: ReviewFilter;
  includeLikely: boolean;
  selectedSources: Set<string>;
  disabled?: boolean;
  statusName: (status: string) => string;
  onFilterChange: (next: ReviewFilter) => void;
  onSelectedChange: (next: Set<string>) => void;
  onToggleItem: (sourcePath: string, checked: boolean) => void;
}) {
  const [expandedDays, setExpandedDays] = createSignal<Set<string>>(new Set());
  const [collapsedDays, setCollapsedDays] = createSignal<Set<string>>(new Set());

  const stats = createMemo(() =>
    computeImportPlanStats(props.plan.items || [], props.selectedSources, props.includeLikely),
  );

  const tabs = createMemo((): { value: ReviewFilter; label: string }[] => {
    const s = stats();
    return [
      { value: 'all', label: `全部 ${s.totalCount}` },
      { value: 'pending', label: `待导入 ${s.pendingCount}` },
      { value: 'existing', label: `已在库中 ${s.existingCount}` },
      ...(s.likelyCount ? [{ value: 'likely' as const, label: `疑似 ${s.likelyCount}` }] : []),
    ];
  });

  const visibleItems = createMemo(() =>
    (props.plan.items || []).filter(
      (item) =>
        props.filter === 'all' ||
        (props.filter === 'pending' && item.status === 'pending') ||
        (props.filter === 'existing' && item.status === 'duplicate') ||
        (props.filter === 'likely' && item.status === 'likely_duplicate'),
    ),
  );

  const groupedByDay = createMemo(() => {
    const map = new Map<string, { items: ImportItem[]; bytes: number; selectable: ImportItem[] }>();
    for (const item of visibleItems()) {
      const day = extractImportItemDay(item);
      let entry = map.get(day);
      if (!entry) {
        entry = { items: [], bytes: 0, selectable: [] };
        map.set(day, entry);
      }
      entry.items.push(item);
      entry.bytes += item.size;
      if (isSelectableImportItem(item, props.includeLikely)) {
        entry.selectable.push(item);
      }
    }
    return [...map.entries()].sort((a, b) => b[0].localeCompare(a[0]));
  });

  const formatBreakdown = createMemo(() => {
    const k = stats().byKind;
    const parts: string[] = [];
    if (k.raw.count) parts.push(`RAW ${k.raw.count} · ${bytes(k.raw.bytes)}`);
    if (k.jpeg.count) parts.push(`JPEG ${k.jpeg.count} · ${bytes(k.jpeg.bytes)}`);
    if (k.video.count) parts.push(`视频 ${k.video.count} · ${bytes(k.video.bytes)}`);
    if (k.other.count) parts.push(`其他 ${k.other.count}`);
    return parts.length ? parts.join(' / ') : '无待导入新文件';
  });

  function toggleDaySelect(selectable: ImportItem[]) {
    if (!selectable.length) return;
    const allChecked = selectable.every((item) => props.selectedSources.has(item.source));
    for (const item of selectable) {
      props.onToggleItem(item.source, !allChecked);
    }
  }

  function toggleDayCollapse(day: string) {
    setCollapsedDays((prev) => {
      const next = new Set(prev);
      if (next.has(day)) next.delete(day);
      else next.add(day);
      return next;
    });
  }

  function expandDayFully(day: string) {
    setExpandedDays((prev) => {
      const next = new Set(prev);
      next.add(day);
      return next;
    });
  }

  return (
    <section class="import-review-main" aria-label="导入计划">
      <div class="import-stats-grid" aria-label="导入统计概览">
        <div class="import-stat-card">
          <span class="import-stat-label">待导入新文件</span>
          <strong class="import-stat-value">
            {stats().selectedCount} 项 · {bytes(stats().selectedBytes)}
          </strong>
          <span class="import-stat-sub">
            共发现 {stats().totalCount} 项，其中新文件 {stats().pendingCount} 项
          </span>
        </div>
        <div class="import-stat-card">
          <span class="import-stat-label">类型分布</span>
          <strong class="import-stat-value">{formatBreakdown()}</strong>
          <span class="import-stat-sub">
            {stats().dateRange !== '—' ? `拍摄跨度 ${stats().dateRange}` : '按当前整理规则归档'}
          </span>
        </div>
        <div class="import-stat-card">
          <span class="import-stat-label">去重与跳过</span>
          <strong class="import-stat-value">
            {stats().existingCount} 项已在库中
            <Show when={stats().likelyCount > 0}> · {stats().likelyCount} 项疑似重复</Show>
          </strong>
          <span class="import-stat-sub">原卡文件只读不删，同名异内容自动避让</span>
        </div>
      </div>

      <div class="import-filter-row">
        <Segmented
          size="sm"
          label="按状态筛选"
          value={props.filter}
          onChange={props.onFilterChange}
          options={tabs()}
        />
      </div>

      <ImportSelectionBar
        items={props.plan.items}
        includeLikely={props.includeLikely}
        selected={props.selectedSources}
        disabled={props.disabled}
        onChange={props.onSelectedChange}
      />

      <Show
        when={groupedByDay().length > 0}
        fallback={<EmptyState icon="photo" title="没有符合条件的文件" />}
      >
        <div class="import-day-groups" role="list" aria-label="导入文件列表">
          <For each={groupedByDay()}>
            {([day, group]) => {
              const isCollapsed = () => collapsedDays().has(day);
              const isExpanded = () => expandedDays().has(day);
              const shownItems = () =>
                isExpanded() ? group.items : group.items.slice(0, INITIAL_DAY_LIMIT);
              const hiddenCount = () => Math.max(0, group.items.length - shownItems().length);
              const allDaySelected = () =>
                group.selectable.length > 0 &&
                group.selectable.every((item) => props.selectedSources.has(item.source));

              return (
                <div class="import-day-section" role="listitem">
                  <div class="import-day-header">
                    <div class="import-day-header-left">
                      <Show when={group.selectable.length > 0}>
                        <Checkbox
                          checked={allDaySelected()}
                          disabled={props.disabled}
                          onChange={() => toggleDaySelect(group.selectable)}
                        >
                          <span class="visually-hidden">选择 {day}</span>
                        </Checkbox>
                      </Show>
                      <button
                        type="button"
                        class="import-day-toggle"
                        aria-expanded={!isCollapsed()}
                        onClick={() => toggleDayCollapse(day)}
                      >
                        <b>{day}</b>
                        <span>
                          {group.items.length} 项 · {bytes(group.bytes)}
                        </span>
                      </button>
                    </div>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => toggleDayCollapse(day)}
                    >
                      {isCollapsed() ? '展开' : '收起'}
                    </Button>
                  </div>

                  <Show when={!isCollapsed()}>
                    <div class="import-item-grid">
                      <For each={shownItems()}>
                        {(item) => {
                          const selectable = () =>
                            isSelectableImportItem(item, props.includeLikely);
                          const checked = () => props.selectedSources.has(item.source);
                          const kind = () => classifyImportItemKind(item);
                          const parts = () => splitRelativePath(item.relative_path);
                          return (
                            <div
                              class="import-item-card"
                              classList={{
                                'is-selected': selectable() && checked(),
                                'is-muted': !selectable(),
                              }}
                              title={item.source}
                            >
                              <div class="import-item-card-top">
                                <Show
                                  when={selectable()}
                                  fallback={<span class="import-item-check-spacer" />}
                                >
                                  <Checkbox
                                    checked={checked()}
                                    disabled={props.disabled}
                                    onChange={(val) => props.onToggleItem(item.source, val)}
                                  >
                                    <span class="visually-hidden">{item.relative_path}</span>
                                  </Checkbox>
                                </Show>
                                <span class={`import-ext-tag kind-${kind()}`}>
                                  {fileExtensionLabel(item.relative_path)}
                                </span>
                                <span class="import-item-size">{bytes(item.size)}</span>
                              </div>
                              <div class="import-item-card-body">
                                <b class="import-item-name">{parts()[1]}</b>
                                <Show when={parts()[0]}>
                                  <small class="import-item-dir">{parts()[0]}</small>
                                </Show>
                              </div>
                              <div class="import-item-card-foot">
                                <Show
                                  when={
                                    item.date_source === 'modified_time' ||
                                    item.date_source === 'unknown'
                                  }
                                  fallback={<span />}
                                >
                                  <em class={`date-source ${item.date_source}`}>
                                    {dateSourceName(item.date_source)}
                                  </em>
                                </Show>
                                <Badge
                                  tone={
                                    item.status === 'pending'
                                      ? 'info'
                                      : item.status === 'likely_duplicate'
                                        ? 'warn'
                                        : item.status === 'failed'
                                          ? 'reject'
                                          : 'neutral'
                                  }
                                >
                                  {props.statusName(item.status)}
                                </Badge>
                              </div>
                            </div>
                          );
                        }}
                      </For>
                    </div>
                    <Show when={hiddenCount() > 0}>
                      <div class="import-day-more">
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => expandDayFully(day)}
                        >
                          展开 {day} 其余 {hiddenCount()} 项
                        </Button>
                      </div>
                    </Show>
                  </Show>
                </div>
              );
            }}
          </For>
        </div>
      </Show>
    </section>
  );
}
