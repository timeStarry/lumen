import { onMount, Show } from 'solid-js';
import { desktop, execute } from '../api';
import { Banner, Button, ListRow, Switch } from '../ui';
import { createXmpPolicy } from './xmp-policy';

export default function XmpPolicySettings() {
  const sync = createXmpPolicy({
    read: () => execute('xmp.policy.get'),
    save: (policy) => execute('xmp.policy.set', { ...policy }),
  });
  onMount(() => {
    void sync.load();
  });

  return (
    <>
      <ListRow
        data-setting-id="edit-xmp-sync"
        title="自动同步 .xmp 伴随文件"
        description={
          desktop
            ? '打标、编辑或交给外部编辑器时，将更改写入照片旁的 .xmp 文件。用默认应用查看时不写入。关闭后仍可手动同步。'
            : '浏览器演示只在当前会话中模拟同步，不会写入磁盘。实际读写 .xmp 请使用桌面版。'
        }
        control={
          <Switch
            label="自动同步 .xmp 伴随文件"
            checked={sync.policy()?.auto_write === true}
            disabled={sync.busy() || !sync.policy()}
            onChange={(value) => void sync.set('auto_write', value)}
          />
        }
      />
      <Show when={desktop}>
        <ListRow
          data-setting-id="edit-xmp-network"
          title="同步网络图片库的 .xmp"
          description="开启后，在 WebDAV 或 S3 图片库中打标或编辑时，会自动联网读取并写回伴随文件。关闭后，修改只保存在本机图库。"
          control={
            <Switch
              label="同步网络图片库的 .xmp"
              checked={!!sync.policy()?.auto_write && !!sync.policy()?.remote_auto_write}
              disabled={sync.busy() || !sync.policy()?.auto_write}
              onChange={(value) => void sync.set('remote_auto_write', value)}
            />
          }
        />
      </Show>
      <Show when={sync.error()}>
        <Banner
          tone="error"
          role="alert"
          message={sync.error()}
          action={
            <Button size="sm" disabled={sync.busy()} onClick={() => void sync.load()}>
              重新读取
            </Button>
          }
        />
      </Show>
    </>
  );
}
