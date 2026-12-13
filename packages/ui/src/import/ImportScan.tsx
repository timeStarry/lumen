import { createMemo, For, Show } from 'solid-js';
import { bytes } from '../model';
import { Button, Progress } from '../ui';
import type { ScanStatus } from './scan-session';
import { describeScan } from './scan-presentation';
import './import-scan.css';

export function ImportScan(props: {
  identifying: boolean;
  resolvingDefault: boolean;
  status?: ScanStatus;
  target?: string;
  queued: boolean;
  onStop: () => void;
}) {
  const progress = () => props.status?.progress;
  const formats = () => Object.entries(progress()?.formats ?? {});
  const count = () => progress()?.source_files ?? 0;
  const summary = createMemo(() => describeScan(progress()));
  const title = () => {
    if (props.identifying) return '正在识别来源';
    if (props.resolvingDefault) return '正在读取默认方案';
    if (props.status?.status === 'queued') return '正在等待上一项任务结束';
    return summary().title;
  };
  return (
    <section class="import-scan" aria-label="扫描进度">
      <div class="import-scan-head">
        <div>
          <h2 role="status">{title()}</h2>
          <Show when={count() > 0}>
            <span class="import-scan-count">
              已发现 {count()} 个文件 · {bytes(progress()!.source_bytes)}
            </span>
          </Show>
        </div>
        <Button onClick={props.onStop}>停止扫描</Button>
      </div>
      <div class="import-scan-meter">
        <Progress label={title()} value={summary().fraction} />
        <Show when={summary().label}>
          <span>{summary().label}</span>
        </Show>
      </div>
      <div class="import-scan-detail">
        <Show when={summary().catalog || progress()?.current_file}>
          <span title={progress()?.current_file || undefined}>
            {[summary().catalog, progress()?.current_file].filter(Boolean).join(' · ')}
          </span>
        </Show>
        <p>
          {props.queued
            ? `核对完成后将新文件导入「${props.target}」。遇到异常会先请你确认。`
            : '核对完成后再选择要导入的文件。'}
        </p>
      </div>
      <div class="import-scan-away">
        <strong>可以离开此页</strong>
        <span>扫描会在后台继续，完成后会在应用内提醒你。请保持存储设备连接。</span>
      </div>
      <Show when={formats().length}>
        <div class="import-scan-files">
          <span>来源中的文件</span>
          <ul aria-label="各格式文件数和容量">
            <For each={formats()}>
              {([format, group]) => (
                <li>
                  <strong>{format.toUpperCase()}</strong>
                  <span>
                    {group.count} 个 · {bytes(group.bytes)}
                  </span>
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
    </section>
  );
}
