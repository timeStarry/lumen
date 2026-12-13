import { Show, createMemo } from 'solid-js';
import { bytes, type ImportItem, type ImportPlan } from '../model';
import { EmptyState, Segmented } from '../ui';
import ImportReviewRows from './ImportReviewRows';
import { groupReviewDays } from './review-window';
import { ImportSelectionBar } from './ImportExtras';
import type { importSelection } from './review-state';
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

export default function ImportPlanView(props: {
  plan: ImportPlan;
  filter: ReviewFilter;
  includeLikely: boolean;
  selectedSources: Set<string>;
  disabled?: boolean;
  statusName: (status: string) => string;
  onFilterChange: (next: ReviewFilter) => void;
  onSelectedChange: (next: Set<string>) => void;
  choices: ReturnType<typeof importSelection>;
  stats: ImportPlanStats;
}) {
  const stats = () => props.stats;
  const required = createMemo(() => props.choices.required(props.selectedSources));
  function select(paths: string[], checked: boolean) {
    props.onSelectedChange(props.choices.select(props.selectedSources, paths, checked));
  }

  const tabs = createMemo((): { value: ReviewFilter; label: string }[] => {
    const s = stats();
    return [
      { value: 'all', label: `全部 ${s.totalCount}` },
      { value: 'pending', label: `待导入 ${s.pendingCount}` },
      { value: 'existing', label: `已在库中 ${s.existingCount}` },
      ...(s.likelyCount ? [{ value: 'likely' as const, label: `疑似 ${s.likelyCount}` }] : []),
    ];
  });

  const groupedByDay = createMemo(() =>
    groupReviewDays(props.plan.items, props.filter, props.includeLikely),
  );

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
    select(
      selectable.map((item) => item.source),
      !allChecked,
    );
  }

  return (
    <section class="import-review-main" aria-label="导入计划">
      <div class="import-plan-summary" aria-label="导入统计概览">
        <h2>核对文件</h2>
        <Show when={stats().dateRange !== '—'}>
          <span>归档日期 {stats().dateRange}</span>
        </Show>
        <span>{formatBreakdown()}</span>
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
        items={props.choices.selectable}
        stats={stats()}
        onToggleDay={toggleDaySelect}
        selected={props.selectedSources}
        disabled={props.disabled}
        onChange={props.onSelectedChange}
      />

      <Show
        when={groupedByDay().length > 0}
        fallback={<EmptyState icon="photo" title="没有符合条件的文件" />}
      >
        <ImportReviewRows
          days={groupedByDay()}
          selected={props.selectedSources}
          required={required()}
          includeLikely={props.includeLikely}
          disabled={props.disabled}
          statusName={props.statusName}
          onToggleDay={toggleDaySelect}
          onToggle={(item, checked) => select([item.source], checked)}
        />
      </Show>
    </section>
  );
}
