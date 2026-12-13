import { For, Show } from 'solid-js';
import Icon from './Icon';
import { bytes, type StorageConfig } from './model';
import { parentPrefix } from './workspace';
import { Button, IconButton } from './ui';
import type { createStorageOperations } from './storage-operations';

export default function StorageDirectory(props: {
  operations: ReturnType<typeof createStorageOperations>;
  onCreateLibrary: (source: StorageConfig, prefix: string) => void;
}) {
  const { source, busy, prefix, entries, cursor, listed, browse, download, closeDirectory } =
    props.operations;
  return (
    <Show when={source()}>
      {(current) => (
        <section class="source-directory">
          <div class="directory-heading">
            <div>
              <h2>{current().name}</h2>
              <span>
                {current().kind === 'local'
                  ? '本地目录'
                  : current().endpoint.startsWith('http:')
                    ? 'HTTP · 未加密'
                    : current().tls_certificate_sha256
                      ? 'HTTPS · 已信任设备证书'
                      : 'HTTPS · 标准校验'}
              </span>
            </div>
            <div>
              <Button
                variant="primary"
                size="sm"
                icon="plus"
                disabled={!!busy() || !listed()}
                onClick={() => props.onCreateLibrary(current(), prefix())}
              >
                从此目录建立图片库
              </Button>
              <IconButton icon="close" size="sm" label="关闭目录浏览" onClick={closeDirectory} />
            </div>
          </div>
          <div class="directory-path">
            <Button
              size="sm"
              disabled={!prefix() || !!busy()}
              onClick={() => browse(current(), parentPrefix(prefix()))}
            >
              上一级
            </Button>
            <button
              type="button"
              class="path-root"
              onClick={() => browse(current(), '')}
              disabled={!!busy()}
            >
              根目录
            </button>
            <Show when={prefix()}>
              <span>/</span>
              <code>{prefix()}</code>
            </Show>
            <IconButton
              icon="refresh"
              size="sm"
              label="刷新目录"
              disabled={!!busy()}
              onClick={() => browse(current(), prefix())}
            />
          </div>
          <div class="directory-table">
            <div class="directory-table-head">
              <span>名称</span>
              <span>大小</span>
              <span>操作</span>
            </div>
            <For
              each={entries()}
              fallback={
                <div class="table-empty">
                  {busy() === 'browse'
                    ? '正在读取目录…'
                    : !listed()
                      ? '目录读取未完成，请重试或调整连接设置。'
                      : '此目录为空。'}
                </div>
              }
            >
              {(entry) => (
                <div class="directory-entry">
                  <button
                    type="button"
                    class="directory-entry-name"
                    disabled={!entry.is_dir || !!busy()}
                    onClick={() => browse(current(), entry.key)}
                  >
                    <Icon name={entry.is_dir ? 'folder' : 'photo'} size={17} />
                    <span title={entry.key}>
                      {entry.key.replace(/\/$/, '').split('/').pop() || entry.key}
                    </span>
                  </button>
                  <span>
                    {entry.is_dir ? '文件夹' : entry.size ? bytes(entry.size) : '大小未知'}
                  </span>
                  <Button
                    size="sm"
                    disabled={!!busy()}
                    onClick={() => (entry.is_dir ? browse(current(), entry.key) : download(entry))}
                  >
                    {entry.is_dir ? '打开' : '下载副本'}
                  </Button>
                </div>
              )}
            </For>
          </div>
          <Show when={cursor()}>
            <div class="load-more">
              <Button
                size="sm"
                disabled={!!busy()}
                onClick={() => browse(current(), prefix(), true)}
              >
                载入更多
              </Button>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
}
