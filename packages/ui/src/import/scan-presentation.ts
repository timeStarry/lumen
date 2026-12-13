import type { PlanProgress } from './scan-session';

const stages: Record<PlanProgress['stage'], string> = {
  source: '正在查找照片和视频',
  dates: '正在读取拍摄信息',
  destination: '正在查找图库中的已有文件',
  compare: '正在排查可能重复的文件',
  verify: '正在比对文件内容',
  confirm: '正在确认重复文件仍在原位置',
};

export function describeScan(progress?: PlanProgress | null) {
  const stage = progress?.stage;
  const total = progress?.total ?? 0;
  const done = progress?.done ?? 0;
  const title = (stage && stages[stage]) || '正在扫描来源';
  const fraction = total > 0 ? Math.min(1, done / total) : undefined;
  const files = total > 0 ? `${done.toLocaleString()} / ${total.toLocaleString()}` : '';
  const targets = progress?.targets_total ?? 0;
  const checked = progress?.targets_done ?? 0;
  const comparing = stage === 'verify';
  const catalog =
    comparing && targets > 0 && progress?.targets_done != null
      ? `已核对图库候选 ${checked.toLocaleString()} / ${targets.toLocaleString()}`
      : stage === 'destination' && done
        ? `已检查图库中的 ${done.toLocaleString()} 个文件`
        : '';
  const label = !files ? '' : comparing ? `来源文件 ${files}` : `${files} 个文件`;
  return { title, label, catalog, fraction };
}

export function duplicateHint(enabled: boolean, network: boolean, indexed: boolean) {
  if (!enabled) return '不检查内容是否重复，可能再次导入已存在的照片。';
  if (indexed) return '按图库索引查重。疑似重复的文件可在清单中核对。';
  return network
    ? '按内容比对，网络图库读取大文件可能较慢。同名但内容不同的文件会另存。'
    : '按内容比对，大文件较多时可能耗时。同名但内容不同的文件会另存。';
}
