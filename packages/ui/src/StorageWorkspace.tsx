import { For, Show, createEffect, createSignal } from 'solid-js';
import { desktop } from './api';
import type { Library, StorageConfig } from './model';
import { credentialLabel, sourceKind } from './workspace';
import { createStorageOperations } from './storage-operations';
import Icon from './Icon';
import {
  Badge,
  Banner,
  Button,
  Dialog,
  EmptyState,
  Group,
  IconButton,
  ListRow,
  PageHeader,
  StatusDot,
} from './ui';
import StorageError from './StorageError';
import StorageDirectory from './StorageDirectory';
import './StorageWorkspace.css';

function locationPath(item: StorageConfig) {
  const suffix = [item.kind === 's3' && item.bucket, item.root].filter(Boolean).join('/');
  return suffix ? item.endpoint.replace(/\/+$/, '') + '/' + suffix : item.endpoint;
}

export default function StorageWorkspace(props: {
  active?: boolean;
  sources: StorageConfig[];
  checkingIds?: ReadonlySet<string>;
  removableLibraries?: Library[];
  onRelocateLibrary?: (library: Library) => void;
  onAdd: () => void;
  onEdit: (source: StorageConfig) => void;
  onUpdated: (source: StorageConfig) => void;
  onCreateLibrary: (source: StorageConfig, prefix: string) => void;
  onRefresh: () => void;
  onRemove: (source: StorageConfig) => void;
}) {
  const operations = createStorageOperations(props);
  const { busy, pending, feedback, source } = operations;
  const [requested, setRequested] = createSignal<StorageConfig>();
  const remoteSources = () => props.sources.filter((item) => item.kind !== 'local');
  const review = () => remoteSources().find((item) => item === requested());
  createEffect(() => {
    if (props.active === false) setRequested(undefined);
  });
  const active = (item: StorageConfig) => pending()?.source === item;
  const blocked = (item: StorageConfig) => !!busy() || !!props.checkingIds?.has(item.id);
  return (
    <section class="storage-workspace" aria-label="位置工作区">
      <PageHeader
        title="位置"
        subtitle="测试连接只读取目录。验证写入会先请你确认测试位置。"
        actions={
          <>
            <IconButton icon="refresh" label="刷新" onClick={props.onRefresh} disabled={!!busy()} />
            <Button icon="plus" onClick={props.onAdd} disabled={!!busy()}>
              添加网络位置
            </Button>
          </>
        }
      />
      <div class="storage-page">
        <Show when={!desktop}>
          <Banner
            tone="info"
            role="note"
            message="浏览器演示不访问本机目录或远程设备。"
            detail="请使用桌面版管理真实位置。"
          />
        </Show>
        <Show when={feedback()}>
          {(result) => (
            <Show
              when={result().error}
              fallback={
                <Banner
                  tone="info"
                  role="status"
                  message={result().notice}
                  onClose={operations.dismiss}
                />
              }
            >
              <StorageError
                error={result().error}
                sourceName={result().source.name}
                disabled={!!busy()}
                onSettings={() => props.onEdit(result().source)}
              />
            </Show>
          )}
        </Show>
        <For each={operations.leftovers()}>
          {(item) => (
            <Banner
              tone="warn"
              role="alert"
              message={`「${item.name}」未能删除写入测试文件，请手动清理。`}
              detail={<code class="storage-leftover">{item.path}</code>}
              onClose={() => operations.dismissLeftover(item.path)}
            />
          )}
        </For>
        <Show when={props.removableLibraries?.length}>
          <Group title="外接移动硬盘与离线图库">
            <For each={props.removableLibraries}>
              {(lib) => {
                const offline = () => lib.availability === 'offline' || lib.connected === false;
                return (
                  <ListRow
                    leading="usb"
                    title={lib.name}
                    description={lib.volume_label ? `${lib.volume_label} · ${lib.root}` : lib.root}
                    control={
                      <>
                        <StatusDot
                          state={offline() ? 'off' : 'ok'}
                          label={offline() ? '未挂载' : '在线'}
                          showLabel
                        />
                        <Show when={offline() && props.onRelocateLibrary}>
                          <Button size="sm" onClick={() => props.onRelocateLibrary?.(lib)}>
                            重新定位…
                          </Button>
                        </Show>
                      </>
                    }
                  />
                );
              }}
            </For>
          </Group>
        </Show>
        <div class="source-list">
          <div class="source-list-head">
            <span>存储位置</span>
            <span>连接状态</span>
            <span>凭据</span>
            <span>操作</span>
          </div>
          <For
            each={remoteSources()}
            fallback={
              <EmptyState
                icon="server"
                title="还没有远端连接"
                description="连接 WebDAV 或 S3 后浏览远端图片。本地目录可直接建立图片库。"
                actions={
                  <Button variant="primary" onClick={props.onAdd}>
                    添加第一个网络位置
                  </Button>
                }
              />
            }
          >
            {(item) => (
              <article class={`source-row ${source() === item ? 'selected' : ''}`}>
                <div class="source-description">
                  <Icon name={item.kind === 'local' ? 'folder' : 'cloud'} size={22} />
                  <div>
                    <strong>
                      {item.name}
                      <small>{sourceKind(item.kind)}</small>
                      <Badge
                        tone={
                          item.write_capability === 'verified'
                            ? 'pick'
                            : item.write_capability === 'unsupported'
                              ? 'reject'
                              : 'neutral'
                        }
                      >
                        {active(item) && busy() === 'write'
                          ? '正在验证写入…'
                          : item.write_capability === 'verified'
                            ? '写入已验证'
                            : item.write_capability === 'unsupported'
                              ? '不支持安全写入'
                              : '写入未验证'}
                      </Badge>
                    </strong>
                    <p title={locationPath(item)}>{locationPath(item)}</p>
                  </div>
                </div>
                <span class={`source-status ${item.connected ? 'verified' : ''}`} role="status">
                  {(active(item) && busy() === 'check') || props.checkingIds?.has(item.id)
                    ? '正在验证…'
                    : item.connected
                      ? '已验证'
                      : {
                          offline: '离线',
                          auth_required: '需要认证',
                          trust_required: '需核对证书',
                          error: '连接失败',
                          unchecked: '未验证',
                          online: '未验证',
                        }[item.availability || 'unchecked']}
                </span>
                <span class="credential-status">{credentialLabel(item.credential_status)}</span>
                <div class="source-row-actions">
                  <Button
                    size="sm"
                    onClick={() => void operations.check(item)}
                    disabled={!desktop || blocked(item)}
                    busy={active(item) && busy() === 'check'}
                  >
                    测试连接
                  </Button>
                  <Button
                    size="sm"
                    onClick={() => setRequested(item)}
                    disabled={!desktop || blocked(item)}
                    busy={active(item) && busy() === 'write'}
                  >
                    验证写入
                  </Button>
                  <Button
                    size="sm"
                    onClick={() => void operations.browse(item)}
                    disabled={!desktop || blocked(item)}
                  >
                    浏览目录
                  </Button>
                  <IconButton
                    icon="settings"
                    size="sm"
                    label={`${item.name} 连接设置`}
                    title="连接设置"
                    onClick={() => props.onEdit(item)}
                    disabled={blocked(item)}
                  />
                  <Button
                    size="sm"
                    onClick={() => props.onRemove(item)}
                    disabled={blocked(item)}
                    aria-label={`移除位置 ${item.name}`}
                  >
                    移除
                  </Button>
                </div>
              </article>
            )}
          </For>
        </div>
        <StorageDirectory operations={operations} onCreateLibrary={props.onCreateLibrary} />
        <Show when={review()}>
          {(item) => (
            <Dialog
              title="验证根目录写入"
              subtitle={item().name}
              onClose={() => setRequested(undefined)}
              footer={
                <>
                  <Button onClick={() => setRequested(undefined)}>取消</Button>
                  <Button
                    variant="primary"
                    onClick={() => {
                      const target = item();
                      setRequested(undefined);
                      void operations.verifyWrite(target);
                    }}
                  >
                    开始写入验证
                  </Button>
                </>
              }
            >
              <div class="storage-write-review">
                <code>{locationPath(item())}</code>
                <p>将在此目录创建一个小型测试文件，再尝试写入同名文件，检查服务器是否阻止覆盖。</p>
                <p>测试后会尝试删除测试文件。如果清理失败，这里会列出需手动删除的文件名。</p>
              </div>
            </Dialog>
          )}
        </Show>
      </div>
    </section>
  );
}
