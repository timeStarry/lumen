import { Show, createSignal, onMount } from 'solid-js';
import { bytes, type Library } from './model';
import { indexRunning, type FingerprintJob } from './library/index-job';
import { isRemoteLibrary } from './workspace';
import { Banner, Button, FieldHint } from './ui';

/** Explicit content-fingerprint task for one library, shown in library settings. */
export default function FingerprintControl(props: { library: Library; job: FingerprintJob }) {
  const [confirm, setConfirm] = createSignal(false);
  const snapshot = () => props.job.state(props.library.id);
  const busy = () => snapshot().busy;
  const state = () => snapshot().status;
  const running = () => indexRunning(state());
  const error = () => snapshot().error;
  function start() {
    if (busy() || running() || !state()?.pending) return;
    if ((state()?.remote || isRemoteLibrary(props.library)) && !confirm()) {
      setConfirm(true);
      return;
    }
    setConfirm(false);
    void props.job.start(props.library);
  }
  onMount(() => void props.job.probe(props.library));
  return (
    <section class="fingerprint-control" aria-label="内容指纹">
      <div class="fingerprint-head">
        <div>
          <strong>内容指纹</strong>
          <p>
            为照片计算 SHA-256，导入时就能按内容严格判重，不再依赖文件名。只读取原片，不改动文件。
          </p>
        </div>
        <Show
          when={running()}
          fallback={
            <Button size="sm" onClick={start} disabled={busy() || !state()?.pending || confirm()}>
              {!state()
                ? busy()
                  ? '正在读取…'
                  : '状态未知'
                : state()?.pending
                  ? '建立内容指纹'
                  : '已全部建立'}
            </Button>
          }
        >
          <Button
            size="sm"
            onClick={() => void props.job.cancel(props.library)}
            disabled={busy() || state()?.job?.status === 'stopping'}
          >
            {state()?.job?.status === 'stopping' ? '正在停止…' : '停止'}
          </Button>
        </Show>
      </div>
      <Show when={state()}>
        {(value) => (
          <p class="fingerprint-summary">
            已建立 {value().known} / {value().total}
            <Show when={value().pending}>
              {' · '}待处理 {value().pending}（{bytes(value().pending_bytes)}）
            </Show>
          </p>
        )}
      </Show>
      <Show when={running() && state()?.job}>
        {(job) => (
          <div class="fingerprint-progress" role="status">
            <progress value={job().processed} max={Math.max(1, job().total)} />
            <span>
              {job().processed} / {job().total} · 已读取 {bytes(job().bytes_read)}
            </span>
          </div>
        )}
      </Show>
      <Show when={confirm()}>
        <Banner
          tone="warn"
          role="alert"
          message={`这是网络图片库，需要完整下载 ${state()?.pending} 个文件（约 ${bytes(state()?.pending_bytes || 0)}）来计算指纹。`}
          detail="下载内容不进入缓存，可随时停止，已完成的结果会保留。"
          action={
            <div class="fingerprint-confirm-actions">
              <Button size="sm" variant="primary" onClick={start}>
                开始下载并建立
              </Button>
              <Button size="sm" onClick={() => setConfirm(false)}>
                取消
              </Button>
            </div>
          }
        />
      </Show>
      <Show when={state()?.job?.status === 'cancelled'}>
        <FieldHint>已停止，已完成的指纹已保留。</FieldHint>
      </Show>
      <Show when={error()}>
        <Banner
          tone="error"
          role="alert"
          message={error()!}
          action={
            <Button size="sm" disabled={busy()} onClick={() => void props.job.probe(props.library)}>
              重新检查
            </Button>
          }
        />
      </Show>
    </section>
  );
}
