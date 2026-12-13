import { Show } from 'solid-js';
import BrandMark from '../BrandMark';
import { Button, Kbd, ListRow } from '../ui';
import { KEYS } from '../keymap';
import './library-start.css';

export default function LibraryStart(props: {
  desktop: boolean;
  onCreate: () => void;
  onOpen: () => void;
  onImport: () => void;
  onConnect: () => void;
}) {
  return (
    <section class="library-empty" aria-label="图片库管理">
      <div class="library-start">
        <div class="library-start-brand">
          <BrandMark size={44} />
          <span>Lumen</span>
        </div>
        <h1>{props.desktop ? '建立第一个图片库' : '打开本地照片'}</h1>
        <p>
          {props.desktop
            ? '选择或拖入照片文件夹。Lumen 在本机建立索引，原片留在原处。'
            : '浏览、选片和导出都在浏览器里完成。关闭页面后，本次会话中的照片和标记会被清除。'}
        </p>
        <div class="library-start-primary">
          <Button
            size="lg"
            variant="primary"
            icon={props.desktop ? 'folder-plus' : 'photo-plus'}
            onClick={props.onCreate}
          >
            {props.desktop ? '新建图片库' : '选择照片'}
          </Button>
        </div>
        <div class="library-start-actions">
          <Show when={props.desktop}>
            <ListRow
              nav
              leading="sd"
              title="从存储卡导入"
              aria-label="从存储卡导入"
              description="先核对文件，再复制到图片库。可以同时备份到另一块硬盘。"
              onClick={props.onImport}
            />
            <ListRow
              nav
              leading="server"
              title="连接网络位置"
              aria-label="连接网络位置"
              description="从 WebDAV 或 S3 兼容存储建立图片库。"
              onClick={props.onConnect}
            />
          </Show>
          <ListRow
            nav
            leading="photo"
            title="打开单张照片"
            aria-label="打开单张照片"
            description={
              props.desktop ? '直接查看文件，无需先建立图片库。' : '选择照片后直接进入查看器。'
            }
            control={<Kbd>{KEYS.open}</Kbd>}
            onClick={props.onOpen}
          />
        </div>
      </div>
    </section>
  );
}

export function LibraryReadError(props: { detail: string; busy: boolean; retry: () => void }) {
  return (
    <section class="library-empty" aria-label="图片库读取失败">
      <div class="library-start">
        <h1>无法读取图片库列表</h1>
        <p>暂时无法确认本机已有的图片库。请检查数据目录是否可用，然后重新读取。</p>
        <p class="library-read-error" role="alert">
          {props.detail}
        </p>
        <div class="library-start-primary">
          <Button icon="refresh" variant="primary" disabled={props.busy} onClick={props.retry}>
            {props.busy ? '正在重新读取…' : '重新读取图片库'}
          </Button>
        </div>
      </div>
    </section>
  );
}
