import { Show, createEffect, createSignal, onCleanup } from 'solid-js';
import { desktop, ejectVolume, execute } from '../api';
import {
  bytes,
  errorMessage,
  type ImportProgress,
  type ImportResult,
  type ImportStatus,
} from '../model';
import { formatEtaSeconds } from '../tasks';
import { handledBytes, transferFraction, transferMeter } from './transfer-meter';
import { Banner, Button, Progress } from '../ui';
import type { BackupMessage } from './result-state';

export function ImportLiveProgress(props: {
  running: boolean;
  label: string;
  planId?: string;
  onProgress?: (ratio: number | undefined) => void;
}) {
  const [progress, setProgress] = createSignal<ImportProgress>();
  const [indexing, setIndexing] = createSignal<ImportStatus['indexing']>();
  const [cancelling, setCancelling] = createSignal(false);
  const [active, setActive] = createSignal(false);
  const [cancelError, setCancelError] = createSignal('');
  const [speedBps, setSpeedBps] = createSignal<number>(0);
  createEffect(() => {
    if (!props.running) {
      setActive(false);
      setProgress(undefined);
      setIndexing(undefined);
      setCancelling(false);
      setCancelError('');
      setSpeedBps(0);
      return;
    }
    const planId = props.planId;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const sampleRate = transferMeter(performance.now());
    const poll = async () => {
      try {
        const status = await execute<ImportStatus>('import.status');
        if (stopped) return;
        const matched = !!status?.active && (status.plan_id ?? status.progress?.plan_id) === planId;
        setActive(
          matched && !status.indexing && (!status.progress || status.progress.status === 'running'),
        );
        setIndexing(matched ? status.indexing : undefined);
        if (matched && status.cancelling) setCancelling(true);
        if (matched && status.progress?.plan_id === planId && status.progress) {
          setSpeedBps(sampleRate(status.progress, performance.now()));
          setProgress(status.progress);
        }
      } catch {
        /* The import promise still owns the final result. */
      } finally {
        if (!stopped) timer = setTimeout(() => void poll(), 200);
      }
    };
    void poll();
    onCleanup(() => {
      stopped = true;
      clearTimeout(timer);
    });
  });
  const settling = () => !!indexing() || (!!progress() && progress()?.status !== 'running');
  const ratio = () => {
    const index = indexing();
    if (index?.total) return Math.min(1, index.done / index.total);
    return transferFraction(progress());
  };
  const label = () => {
    const index = indexing();
    if (index?.total) return `正在更新图库 · ${index.done} / ${index.total} 项`;
    if (settling()) return '正在更新图库和导入记录';
    if (cancelling()) return '正在安全停止当前组';
    const staging = progress()?.staged;
    if (staging && staging.written_bytes === staging.total_bytes) return '正在保存并校验文件';
    return props.label;
  };
  createEffect(() => props.onProgress?.(props.running ? transferFraction(progress()) : undefined));
  onCleanup(() => props.onProgress?.(undefined));

  const etaText = () => {
    const p = progress();
    const bps = speedBps();
    if (!p || bps <= 0) return '';
    const remaining = p.total_bytes - handledBytes(p);
    return remaining / bps >= 2 ? formatEtaSeconds(remaining / bps) : '';
  };
  return (
    <Show when={props.running}>
      <section class="import-scan import-live-progress" aria-label="导入进度详情">
        <div class="import-scan-head">
          <div>
            <h2 role="status">{label()}</h2>
            <Show when={progress()}>
              {(p) => (
                <span class="import-scan-count">
                  已处理 {p().done_items} / {p().total_items} 项 · 已复制 {bytes(p().copied_bytes)}
                  <Show when={p().backup_copied > 0}> · 副盘 {p().backup_copied} 项</Show>
                </span>
              )}
            </Show>
          </div>
          <Show when={!settling()}>
            <Button
              disabled={cancelling() || !active()}
              onClick={() => {
                setCancelling(true);
                setCancelError('');
                void execute<ImportStatus>('import.cancel', { plan_id: props.planId })
                  .then((status) => {
                    if (!status?.cancelling) {
                      setCancelling(false);
                      setActive(false);
                    }
                  })
                  .catch((e) => {
                    setCancelling(false);
                    setCancelError(`尚未停止导入，请重试。${errorMessage(e)}`);
                  });
              }}
            >
              {cancelling() ? '正在停止…' : '取消导入'}
            </Button>
          </Show>
        </div>
        <Progress value={ratio()} label={label()} />
        <Show when={!settling() && progress()}>
          {(p) => (
            <div class="import-live-meta">
              <Show when={p().current_file}>{(name) => <code title={name()}>{name()}</code>}</Show>
              <span>
                <Show when={p().staged}>
                  {(file) => (
                    <span>
                      本文件 {bytes(file().written_bytes)} / {bytes(file().total_bytes)}
                    </span>
                  )}
                </Show>
                <Show when={speedBps() > 0}>
                  <span>{bytes(Math.round(speedBps()))}/s</span>
                </Show>
                <Show when={etaText()}>
                  <span>约剩 {etaText()}</span>
                </Show>
              </span>
            </div>
          )}
        </Show>
        <p class="import-note">原片会保留在来源中。导入完成前请保持连接。</p>
        <Show when={cancelError()}>
          <Banner tone="error" message={cancelError()} />
        </Show>
      </section>
    </Show>
  );
}

export function ImportPostActions(props: {
  result: ImportResult;
  backup?: BackupMessage;
  removableSource?: string;
  onEjected?: () => void;
  disabled?: boolean;
}) {
  const [ejectBusy, setEjectBusy] = createSignal(false);
  const [ejected, setEjected] = createSignal(false);
  const [ejectErr, setEjectErr] = createSignal('');
  async function eject() {
    if (!props.removableSource || ejectBusy() || props.disabled) return;
    setEjectBusy(true);
    setEjectErr('');
    try {
      await ejectVolume(props.removableSource);
      setEjected(true);
      props.onEjected?.();
    } catch (e) {
      setEjectErr(errorMessage(e));
    } finally {
      setEjectBusy(false);
    }
  }
  return (
    <div class="import-post-actions">
      <Show when={props.backup}>
        {(backup) => (
          <Banner
            tone={backup().warning ? 'warn' : 'info'}
            message={backup().message}
            detail={props.result.backup_destination}
          />
        )}
      </Show>
      <Show when={props.result.backup_errors?.length}>
        <details class="review-path">
          <summary>查看副盘备份错误（{props.result.backup_errors!.length}）</summary>
          <code>{props.result.backup_errors!.join('\n')}</code>
        </details>
      </Show>
      <Show when={ejectErr()}>
        <Banner
          tone="error"
          message={`未能推出存储卡：${ejectErr()}`}
          onClose={() => setEjectErr('')}
        />
      </Show>
      <Show when={ejected()}>
        <Banner tone="info" message="存储卡已安全推出，可以拔出读卡器。" />
      </Show>
      <Show when={desktop && props.removableSource && !ejected()}>
        <Button
          icon="sd"
          disabled={ejectBusy() || props.disabled}
          busy={ejectBusy()}
          onClick={() => void eject()}
        >
          安全推出存储卡
        </Button>
      </Show>
    </div>
  );
}
