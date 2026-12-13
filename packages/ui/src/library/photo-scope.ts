import type { AssetListOptions, CollectionKind, FlagFilter } from '../model';

export const FLAG_LABELS: Record<FlagFilter, string> = {
  any: '所有旗标',
  pick: '留用',
  none: '未打旗',
  reject: '淘汰',
  not_reject: '隐藏淘汰',
};
export const FLAG_OPTIONS = (Object.keys(FLAG_LABELS) as FlagFilter[]).map((value) => ({
  value,
  label: FLAG_LABELS[value],
}));

/** A display preference must never replace a more specific selection. */
export function rejectVisibility({ flag, review_state: state }: AssetListOptions) {
  if (state === 'reject' || flag === 'reject')
    return { hidden: false, locked: true, hint: '正在查看淘汰照片。可先移除淘汰筛选。' };
  if (state || flag === 'pick' || flag === 'none')
    return { hidden: true, locked: true, hint: '当前范围已排除淘汰照片。' };
  return { hidden: flag === 'not_reject', locked: false, hint: '网格中不显示已标记淘汰的照片' };
}

/** Matching ignores ordering and pagination both in the overview and when
 * deciding if "back to this import" has anything to restore. */
export function overviewQuery(options: AssetListOptions) {
  return JSON.stringify({
    ...options,
    limit: undefined,
    offset: undefined,
    sort_by: undefined,
    sort_direction: undefined,
  });
}

export function wholeLibrary(options: AssetListOptions) {
  const { library_id, format, workflow_id, ...conditions } = JSON.parse(overviewQuery(options));
  return !!library_id && (!format || format === 'all') && !Object.keys(conditions).length;
}

export function narrowedBatch(options: AssetListOptions) {
  const { import_batch_id, ...rest } = options;
  return !!import_batch_id && !wholeLibrary(rest);
}

const REVIEW_LABELS = {
  unmarked: '未标记',
  rated: '已评星且未打旗',
  pick: '留用',
  reject: '淘汰',
} as const;

export interface EmptyScope {
  overview?: boolean;
  desktop?: boolean;
  scanning?: boolean;
  collection?: CollectionKind;
  onExitCollection?: () => void;
  batch?: boolean;
  onReturn?: () => void;
  onClear?: () => void;
  onWork?: () => void;
  onDefault: () => void;
}

/** Empty grids and empty statistics have the same escape route. Never send
 * someone who finished a subset straight from the last frame to all libraries. */
export function emptyPhotos(scope: EmptyScope) {
  if (scope.onWork)
    return scope.onClear
      ? {
          title: '工作中没有符合当前条件的照片',
          description: '清除临时筛选后，可以查看这项工作的全部照片。',
          label: '清除筛选',
          run: scope.onClear,
        }
      : {
          title: '工作范围内暂无照片',
          description: '照片可能已移出目录或移到废纸篓。工作进度已保留。',
          label: '回到工作详情',
          run: scope.onWork,
        };
  if (scope.onReturn)
    return {
      title: '本次导入中没有符合当前条件的照片',
      description: '回到整批概览，查看已经留用、评星和淘汰的照片。',
      label: '回到本次导入',
      run: scope.onReturn,
    };
  if (scope.batch && scope.onClear)
    return {
      title: '这次导入暂时没有可见照片',
      description: '照片可能已经移出图片库或移到废纸篓。',
      label: '查看整库照片',
      run: scope.onClear,
    };
  if (scope.onClear)
    return {
      title: scope.overview ? '当前范围没有照片' : '没有匹配的照片',
      description: '调整搜索词或筛选条件，查看其他照片。',
      label: scope.overview ? '清除搜索和筛选' : '清除筛选',
      run: scope.onClear,
    };
  if (scope.overview)
    return {
      title: scope.scanning ? '正在扫描图片库…' : '当前范围没有照片',
      description: scope.scanning ? '发现照片后会更新这里的统计。' : '可以选择其他文件夹。',
      label: '回到照片',
      run: scope.onDefault,
      busy: scope.scanning,
    };
  if (scope.collection && scope.onExitCollection)
    return {
      title: '此精选集尚无照片',
      description:
        scope.collection === 'smart'
          ? '符合智能筛选规则的照片会自动归集到此处。'
          : '在照片网格中右键或使用批量操作坞即可将照片加入此精选集。',
      label: '返回全部照片',
      run: scope.onExitCollection,
    };
  if (scope.scanning)
    return {
      title: '正在扫描图片库…',
      description: '正在扫描目录并建立照片索引，照片在原位置保留，完成后将自动展示。',
      label: '正在扫描…',
      run: scope.onDefault,
      busy: true,
      disabled: true,
    };
  return {
    title: '图片库尚无照片',
    description: scope.desktop
      ? '扫描此目录建立索引，照片在原位置保留。'
      : '选择本地图片开始体验。',
    label: scope.desktop ? '扫描图片库' : '选择本地图片',
    run: scope.onDefault,
  };
}

export function reviewScope(count: number, options?: AssetListOptions) {
  const state = options?.review_state;
  const flag = options?.flag;
  const initial = state
    ? REVIEW_LABELS[state]
    : flag && flag !== 'any' && flag !== 'not_reject'
      ? FLAG_LABELS[flag]
      : undefined;
  return [
    options?.import_batch_id ? '本次导入' : undefined,
    `本轮 ${count.toLocaleString()} 张`,
    initial ? `开始时为“${initial}”` : undefined,
  ]
    .filter(Boolean)
    .join(' · ');
}
