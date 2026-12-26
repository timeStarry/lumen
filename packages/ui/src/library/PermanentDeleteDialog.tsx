import { Show, createSignal } from 'solid-js';
import { Button, Dialog } from '../ui';

export interface PermanentDeleteRequest {
  ids: string[];
  fileCount: number;
  paired?: boolean;
  locationHint?: string;
  confirm: () => Promise<void>;
}

/**
 * Windows-style confirmation dialog shown before permanently removing files
 * located on removable drives (USB / SD cards) that have no system Recycle Bin.
 */
export default function PermanentDeleteDialog(props: {
  request: PermanentDeleteRequest;
  onClose: () => void;
}) {
  const [busy, setBusy] = createSignal(false);

  async function handleConfirm() {
    if (busy()) return;
    setBusy(true);
    try {
      await props.request.confirm();
      props.onClose();
    } finally {
      setBusy(false);
    }
  }

  const title = () =>
    props.request.fileCount > 1
      ? `永久删除这 ${props.request.fileCount} 个文件？`
      : '永久删除这个文件？';

  return (
    <Dialog
      title={title()}
      subtitle={props.request.locationHint}
      width={440}
      busy={busy()}
      onClose={props.onClose}
      footer={
        <>
          <Button variant="ghost" disabled={busy()} onClick={props.onClose}>
            取消
          </Button>
          <Button
            variant="danger"
            icon="trash"
            disabled={busy()}
            onClick={() => void handleConfirm()}
          >
            {busy() ? '正在删除…' : '永久删除'}
          </Button>
        </>
      }
    >
      <div class="confirm-body">
        <p>
          移动磁盘不支持系统回收站。删除后原片将从磁盘永久移除，<strong>无法撤销或恢复</strong>。
        </p>
        <Show when={props.request.paired}>
          <p class="field-help">配对的 RAW 与 JPEG 文件将一并永久删除。</p>
        </Show>
      </div>
    </Dialog>
  );
}
