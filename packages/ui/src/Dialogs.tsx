import { For, Show, createSignal, createUniqueId, onCleanup, onMount, type JSX } from 'solid-js';
import { chooseDirectory, desktop, execute, listVolumes } from './api';
import {
  errorMessage,
  type Library,
  type StorageCheck,
  type StorageConfig,
  type Volume,
} from './model';
import { checkedConnection, removableSourceForPath } from './workspace';
import {
  readLastPairRawJpeg,
  readLibrarySyncPolicy,
  writeLastPairRawJpeg,
  writeLibrarySyncPolicy,
  type LibrarySyncPolicy,
} from './preferences';
import Icon from './Icon';
import TlsCertificatePanel from './TlsCertificatePanel';
import StorageError from './StorageError';
import { safeStorageMessage } from './storage-error';
import { sameStorageLocation } from './storage-location';
import FingerprintControl from './FingerprintControl';
import type { FingerprintJob } from './library/index-job';
import { Banner, Button, Dialog, FieldHint, Select } from './ui';

export function Modal(props: {
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: JSX.Element;
  wide?: boolean;
  busy?: boolean;
}) {
  let dialog!: HTMLDivElement;
  let previous: HTMLElement | null;
  onMount(() => {
    previous = document.activeElement as HTMLElement;
    dialog
      .querySelector<HTMLElement>(
        'input:not(:disabled), select:not(:disabled), button:not(:disabled)',
      )
      ?.focus();
  });
  onCleanup(() => previous?.focus());
  function keydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.stopPropagation();
      if (!props.busy) props.onClose();
    }
    if (event.key === 'Tab') {
      const nodes = [
        ...dialog.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex="0"]',
        ),
      ].filter((el) => el.offsetParent !== null);
      const first = nodes[0],
        last = nodes[nodes.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
      }
    }
  }
  return (
    <div
      class="modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !props.busy) props.onClose();
      }}
    >
      <div
        class={`modal ${props.wide ? 'wide' : ''}`}
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label={props.title}
        aria-busy={props.busy || undefined}
        onKeyDown={keydown}
      >
        <header class="modal-header">
          <div>
            <h2>{props.title}</h2>
            <Show when={props.subtitle}>
              <p>{props.subtitle}</p>
            </Show>
          </div>
          <button
            class="icon-button"
            onClick={props.onClose}
            disabled={props.busy}
            aria-label="关闭对话框"
          >
            <Icon name="close" />
          </button>
        </header>
        {props.children}
      </div>
    </div>
  );
}

export function LibraryDialog(props: {
  sources: StorageConfig[];
  initialSource?: StorageConfig;
  initialPrefix?: string;
  /** A local folder chosen outside the dialog, e.g. dropped on the window. */
  initialRoot?: string;
  existing?: Library;
  onClose: () => void;
  onAdded: (library: Library, bindingChanged?: boolean) => void;
  fingerprint: FingerprintJob;
}) {
  const [name, setName] = createSignal(
    props.existing?.name ||
      props.initialRoot
        ?.replace(/[\\/]+$/, '')
        .split(/[\\/]/)
        .pop() ||
      props.initialPrefix?.replace(/\/$/, '').split('/').pop() ||
      props.initialSource?.name ||
      '',
  );
  const remoteSources = () => props.sources.filter((source) => source.kind !== 'local');
  const existingSource = props.sources.find((source) => source.id === props.existing?.storage_id);
  const existingIsLocal = props.existing?.source_kind
    ? props.existing.source_kind === 'local'
    : !existingSource || existingSource.kind === 'local';
  const initialIsRemote = props.existing
    ? !existingIsLocal
    : !!props.initialSource && props.initialSource.kind !== 'local';
  const [sourceType, setSourceType] = createSignal<'local' | 'remote'>(
    initialIsRemote ? 'remote' : 'local',
  );
  const [localRoot, setLocalRoot] = createSignal(
    props.existing && existingIsLocal
      ? props.existing.root
      : props.initialRoot
        ? props.initialRoot
        : props.initialSource?.kind === 'local'
          ? props.initialSource.endpoint
          : '',
  );
  const [sourceId, setSourceId] = createSignal(
    initialIsRemote
      ? props.existing?.storage_id || props.initialSource?.id || ''
      : remoteSources()[0]?.id || '',
  );
  const [prefix, setPrefix] = createSignal(
    initialIsRemote ? props.existing?.source_prefix || props.initialPrefix || '' : '',
  );
  const [pair, setPair] = createSignal(
    props.existing ? !!props.existing.pair_raw_jpeg : readLastPairRawJpeg(),
  );
  const policyByType: Record<'local' | 'remote', LibrarySyncPolicy> = {
    local: 'auto', remote: 'manual',
  };
  if (props.existing) {
    policyByType[sourceType()] = readLibrarySyncPolicy(props.existing.id, undefined, initialIsRemote);
  }
  const [syncPolicy, setSyncPolicy] = createSignal<LibrarySyncPolicy>(policyByType[sourceType()]);
  const [confirmBinding, setConfirmBinding] = createSignal(false);
  const bindingChanged = () =>
    !!props.existing &&
    desktop &&
    (sourceType() === 'local'
      ? !existingIsLocal ||
        localRoot()
          .trim()
          .replace(/[\\/]+$/, '') !== props.existing.root.replace(/[\\/]+$/, '')
      : existingIsLocal ||
        sourceId() !== (props.existing.storage_id || '') ||
        prefix().trim() !== (props.existing.source_prefix || ''));
  const locationMissing = () => (sourceType() === 'local' ? !localRoot().trim() : !sourceId());
  const [error, setError] = createSignal('');
  const [busy, setBusy] = createSignal(false);
  const [volumes, setVolumes] = createSignal<Volume[]>([]);
  onMount(() => {
    if (!desktop) return;
    void listVolumes()
      .then((list) => {
        if (Array.isArray(list)) setVolumes(list);
      })
      .catch(() => {});
  });
  const removableHint = () => {
    if (sourceType() !== 'local') return null;
    const root = localRoot().trim();
    if (!root) return null;
    const matchedPath = removableSourceForPath(volumes(), root);
    if (matchedPath) {
      const vol = volumes().find((v) => v.path === matchedPath);
      const label = vol?.name ? `${vol.name} (${matchedPath.replace(/[\\/]+$/, '')})` : matchedPath;
      return { label, path: root };
    }
    if (props.existing?.removable && root.replace(/[\\/]+$/, '') === props.existing.root.replace(/[\\/]+$/, '')) {
      return {
        label: props.existing.volume_label || props.existing.root,
        path: root,
      };
    }
    return null;
  };
  async function browseLocal() {
    try {
      const path = await chooseDirectory('选择图片库文件夹');
      if (!path) return;
      setLocalRoot(path);
      setConfirmBinding(false);
      setError('');
      if (!name()) setName(path.split(/[\\/]/).filter(Boolean).pop() || '本地图片库');
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if ((locationMissing() && desktop) || (!desktop && !props.existing)) return;
    if (bindingChanged() && !confirmBinding()) {
      setConfirmBinding(true);
      return;
    }
    const changed = bindingChanged();
    setBusy(true);
    setError('');
    try {
      const saved = await execute<Library>(props.existing ? 'library.update' : 'library.add', {
        ...(props.existing ? { id: props.existing.id } : {}),
        name: name().trim(),
        pair_raw_jpeg: pair(),
        ...(desktop
          ? props.existing
            ? bindingChanged()
              ? sourceType() === 'local'
                ? { root: localRoot().trim() }
                : { storage_id: sourceId(), source_prefix: prefix().trim() }
              : {}
            : sourceType() === 'local'
              ? { root: localRoot().trim() }
              : { storage_id: sourceId(), prefix: prefix().trim() }
          : {}),
      });
      if (!props.existing) writeLastPairRawJpeg(pair());
      writeLibrarySyncPolicy(saved.id, syncPolicy());
      props.onAdded(saved, changed);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Modal
      title={props.existing ? '图片库设置' : '建立图片库'}
      onClose={props.onClose}
      busy={busy()}
    >
      <form class="dialog-form" onSubmit={submit}>
        <label>
          图片库名称
          <input
            value={name()}
            onInput={(e) => setName(e.currentTarget.value)}
            placeholder="例如：旅行摄影"
            required
            maxLength={100}
            disabled={busy()}
          />
        </label>
        <Show when={desktop}>
          <label>
            来源类型
            <Select
              aria-label="来源类型"
              value={sourceType()}
              disabled={busy()}
              options={[
                { value: 'local', label: '本地目录' },
                { value: 'remote', label: '远端存储源' },
              ]}
              onChange={(value) => {
                setSourceType(value as 'local' | 'remote');
                setSyncPolicy(policyByType[sourceType()]);
                setConfirmBinding(false);
                setError('');
              }}
            />
          </label>
          <Show
            when={sourceType() === 'local'}
            fallback={
              <>
                <label>
                  存储源
                  <Select
                    value={sourceId()}
                    aria-label="存储源"
                    required
                    disabled={busy()}
                    options={[
                      { value: '', label: '选择已连接的存储位置', disabled: true },
                      ...(sourceId() &&
                      !remoteSources().some((source) => source.id === sourceId())
                        ? [
                            {
                              value: sourceId(),
                              label:
                                props.existing?.source_name ||
                                existingSource?.name ||
                                '当前远端存储源',
                            },
                          ]
                        : []),
                      ...remoteSources().map((source) => ({
                        value: source.id,
                        label: source.name,
                      })),
                    ]}
                    onChange={(value) => {
                      setSourceId(value);
                      setPrefix('');
                      setConfirmBinding(false);
                      setError('');
                    }}
                  />
                </label>
                <Show when={!remoteSources().length && !sourceId()}>
                  <p class="field-help">请先在存储源中添加 WebDAV 或 S3 连接。</p>
                </Show>
                <label class="library-prefix-field">
                  源内目录（可选）
                  <input
                    value={prefix()}
                    onInput={(e) => {
                      setPrefix(e.currentTarget.value);
                      setConfirmBinding(false);
                      setError('');
                    }}
                    placeholder="留空使用此存储源的根目录"
                    disabled={busy()}
                  />
                </label>
              </>
            }
          >
            <label>
              本地目录
              <div class="path-field">
                <input
                  aria-label="本地目录"
                  value={localRoot()}
                  readonly
                  placeholder="选择图片所在的文件夹"
                  disabled={busy()}
                />
                <button class="button" type="button" onClick={browseLocal} disabled={busy()}>
                  <Icon name="folder" size={16} />
                  选择本地文件夹…
                </button>
              </div>
            </label>
            <Show when={removableHint()}>
              {(hint) => (
                <Banner
                  tone="warn"
                  message={`此目录位于移动磁盘（${hint().label}）`}
                  detail={`路径：${hint().path}。移动磁盘不支持系统回收站，删除照片时将提示永久删除且无法恢复。`}
                />
              )}
            </Show>
          </Show>
        </Show>
        <Show when={!desktop && !props.existing}>
          <p class="field-help">建立本地或远端图片库需要桌面应用。</p>
        </Show>
        <label class="checkbox-row">
          <input
            type="checkbox"
            checked={pair()}
            disabled={busy()}
            onChange={(e) => setPair(e.currentTarget.checked)}
          />
          合并显示 RAW + JPEG
        </label>
        <p class="field-help">
          同目录、同名且来自同次导入的 RAW 与 JPEG 合为一张。直接扫描的文件也可互相配对。配对后同步标记和移到废纸篓，编辑分别保存。
        </p>
        <Show when={desktop}>
          <label>
            自动检测新文件
            <Select
              aria-label="自动检测新文件"
              value={syncPolicy()}
              disabled={busy()}
              options={[
                { value: 'auto', label: sourceType() === 'remote' ? '自动检测新文件' : '自动检测新文件（默认）' },
                { value: 'on_open', label: '仅在打开或切换图库时检查' },
                { value: 'manual', label: '仅手动点击扫描更新' },
              ]}
              onChange={(value) => {
                policyByType[sourceType()] = value as LibrarySyncPolicy;
                setSyncPolicy(policyByType[sourceType()]);
              }}
            />
          </label>
          <p class="field-help">
            {sourceType() === 'remote'
              ? syncPolicy() === 'manual'
                ? '远端图库默认手动更新。建立时会扫描一次，之后由你选择何时再次扫描。'
                : '启用后，Lumen 会按所选方式访问远端目录，检查新增或变动的文件。'
              : '通过目录修改时间检测新增或外部改动的照片。'}
          </p>
        </Show>
        <Show when={desktop && props.existing && !bindingChanged()}>
          <FingerprintControl library={props.existing!} job={props.fingerprint} />
        </Show>
        <Show when={bindingChanged()}>
          <Banner
            tone="warn"
            role="alert"
            message="更改存储位置将清空此库的旧索引、评级和裁剪配方，再扫描新目录。"
            detail="原始文件不会移动或删除。"
          />
        </Show>
        <Show when={confirmBinding() && bindingChanged()}>
          <FieldHint tone="info">
            请确认将“{props.existing?.name}”改为{' '}
            {sourceType() === 'local'
              ? localRoot()
              : `${remoteSources().find((source) => source.id === sourceId())?.name || props.existing?.source_name || '远端存储源'} / ${prefix() || '根目录'}`}
            。
          </FieldHint>
        </Show>
        <Show when={error()}>
          <StorageError error={error()} />
        </Show>
        <footer class="modal-footer">
          <button class="button" type="button" onClick={props.onClose} disabled={busy()}>
            取消
          </button>
          <button
            class={`button ${bindingChanged() && confirmBinding() ? 'danger' : 'primary'}`}
            disabled={busy() || (desktop ? locationMissing() : !props.existing)}
          >
            {busy()
              ? '正在保存…'
              : bindingChanged()
                ? confirmBinding()
                  ? '确认更改位置并清空索引'
                  : '检查位置更改'
                : props.existing
                  ? '保存设置'
                  : '建立并扫描'}
          </button>
        </footer>
      </form>
    </Modal>
  );
}

export function ConfirmDialog(props: {
  title: string;
  children: JSX.Element;
  onClose: () => void;
  onConfirm: () => Promise<void>;
  blocked?: boolean;
  confirmLabel?: string;
  busyLabel?: string;
}) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');
  async function confirm() {
    setBusy(true);
    setError('');
    try {
      await props.onConfirm();
      props.onClose();
    } catch (e) {
      const message = errorMessage(e);
      setError(
        message.includes('E_IN_USE')
          ? `存储源仍有关联图片库，请先更改这些库的存储位置或移除这些库。关联图片库：${message.replace(/^.*?E_IN_USE:\s*(?:Storage (?:source is referenced|is used) by libraries:\s*)?/i, '')}`
          : message,
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <Modal title={props.title} onClose={props.onClose} busy={busy()}>
      <div class="dialog-form">
        <div class="confirmation-copy">{props.children}</div>
        <Show when={error()}>
          <div class="form-error" role="alert">
            {error()}
          </div>
        </Show>
        <footer class="modal-footer">
          <button class="button" disabled={busy()} onClick={props.onClose}>
            取消
          </button>
          <button class="button danger" disabled={busy() || props.blocked} onClick={confirm}>
            {busy() ? props.busyLabel || '正在移除…' : props.confirmLabel || '确认移除'}
          </button>
        </footer>
      </div>
    </Modal>
  );
}

interface StorageDialogProps {
  onClose: () => void;
  onAdded: (storage: StorageConfig, verified?: boolean) => void;
  existing?: StorageConfig;
  sources?: StorageConfig[];
}

export function StorageDialog(props: StorageDialogProps) {
  const [profile, setProfile] = createSignal({ existing: props.existing });
  return (
    <Show when={profile()} keyed>
      {(current) => (
        <StorageConnectionForm
          {...props}
          existing={current.existing}
          onEditExisting={(source) => setProfile({ existing: source })}
        />
      )}
    </Show>
  );
}

function StorageConnectionForm(props: StorageDialogProps & {
  onEditExisting: (source: StorageConfig) => void;
}) {
  const formId = createUniqueId();
  const [kind, setKind] = createSignal<'local' | 'webdav' | 's3'>(props.existing?.kind || 'webdav');
  const [name, setName] = createSignal(props.existing?.name || '');
  const [endpoint, setEndpoint] = createSignal(props.existing?.endpoint || '');
  const [root, setRoot] = createSignal(props.existing?.root || '');
  const [bucket, setBucket] = createSignal(props.existing?.bucket || '');
  const [region, setRegion] = createSignal(props.existing?.region || 'us-east-1');
  const [username, setUsername] = createSignal('');
  const [password, setPassword] = createSignal('');
  const [accessKey, setAccessKey] = createSignal('');
  const [secretKey, setSecretKey] = createSignal('');
  const [remember, setRemember] = createSignal(props.existing?.remember_credentials ?? true);
  const [busy, setBusy] = createSignal(false);
  const [probing, setProbing] = createSignal(false);
  const [probeSuccess, setProbeSuccess] = createSignal('');
  const [accountCheck, setAccountCheck] = createSignal<'none' | 'required' | 'confirmed'>('none');
  const [error, setError] = createSignal('');
  const [trustPin, setTrustPin] = createSignal<string | null | undefined>(
    props.existing?.tls_certificate_sha256 ? undefined : null,
  );
  const working = () => busy() || probing();
  let disposed = false;
  onCleanup(() => {
    disposed = true;
    clearCredentials();
  });
  function clearProbe() {
    setAccountCheck('none');
    setProbeSuccess('');
    setError('');
  }
  function clearCredentials() {
    setUsername('');
    setPassword('');
    setAccessKey('');
    setSecretKey('');
  }
  function changeKind(next: 'webdav' | 's3') {
    if (next === kind()) return;
    clearCredentials();
    setKind(next);
    clearProbe();
  }
  function diagnostic(error: unknown) {
    return safeStorageMessage(error, [password(), secretKey(), accessKey(), username()]);
  }
  function validateLocation() {
    if (!endpoint().trim()) return kind() === 'local' ? '请选择文件夹路径。' : '请输入服务端地址。';
    if (kind() === 'local') return;
    try {
      const url = new URL(endpoint().trim());
      if (!['https:', 'http:'].includes(url.protocol)) return '请选择 HTTP 或 HTTPS 地址。';
      if (url.username || url.password || url.search || url.hash)
        return '地址中不能包含用户名、密码、查询参数或片段。请在凭据字段填写登录信息。';
    } catch {
      return '请输入完整的 HTTP 或 HTTPS 服务端地址。';
    }
    if (kind() === 's3' && !bucket().trim()) return '请输入存储桶名称。';
    if (duplicate()) return '该位置已存在。请打开已有连接的设置。';
    if (trustPin() === undefined) return '请先读取当前地址的设备证书，核对指纹并确认信任。';
  }
  const location = () => ({ kind: kind(), endpoint: endpoint(), root: root(), bucket: bucket() });
  const locationChanged = () => !!props.existing && !sameStorageLocation(location(), props.existing);
  const duplicate = () => props.sources?.find(
    (source) => source.id !== props.existing?.id && sameStorageLocation(location(), source),
  );

  function buildPayload(fallbackName?: string) {
    return {
      ...(props.existing && !locationChanged()
        ? {
            expected_id: props.existing.id,
            expected_revision: props.existing.revision,
            confirm_same_account: accountCheck() === 'confirmed' || undefined,
          }
        : { create_only: true }),
      name: name().trim() || fallbackName || '',
      kind: kind(),
      endpoint: endpoint().trim(),
      root: root().trim(),
      ...(kind() === 's3' ? {
        bucket: bucket().trim(), region: region().trim(),
        access_key: accessKey() || undefined, secret_key: secretKey() || undefined,
      } : kind() === 'webdav' ? {
        // Older WebDAV profiles may have stored a blank bucket as part of their identity.
        bucket: props.existing?.kind === 'webdav' ? props.existing.bucket : undefined,
        username: username() || undefined, password: password() || undefined,
      } : {}),
      remember_credentials: kind() !== 'local' && remember(),
      tls_certificate_sha256: kind() === 'local' ? null : trustPin(),
    };
  }

  async function testConnection() {
    if (working()) return;
    if (!desktop) {
      setError('连接远程存储与读取设备证书需要 Lumen 桌面版。');
      return;
    }
    const issue = validateLocation();
    if (issue) return setError(issue);
    setProbing(true);
    setError('');
    setProbeSuccess('');
    try {
      const check = await execute<StorageCheck>('storage.probe', {
        ...buildPayload('连接测试'), remember_credentials: false,
      });
      if (disposed) return;
      const status = checkedConnection(check);
      if (status.ok) setProbeSuccess(status.message);
      else setError(diagnostic(status.message));
    } catch (e) {
      if (!disposed) setError(diagnostic(e));
    } finally {
      if (!disposed) setProbing(false);
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (working()) return;
    if (!desktop) {
      setError('连接远程存储与读取设备证书需要 Lumen 桌面版。');
      return;
    }
    const issue = validateLocation();
    if (issue) return setError(issue);
    if (accountCheck() === 'required') return;
    const wasVerified = !!probeSuccess();
    setBusy(true);
    setError('');
    try {
      const storage = await execute<StorageConfig>('storage.add', buildPayload());
      if (disposed) return;
      clearCredentials();
      props.onAdded(storage, wasVerified);
    } catch (e) {
      if (!disposed) {
        if (errorMessage(e).includes('E_CONFIRM_ACCOUNT')) setAccountCheck('required');
        setError(diagnostic(e));
      }
    } finally {
      if (!disposed) setBusy(false);
    }
  }
  return (
    <Dialog
      title={props.existing ? '连接设置' : '添加网络位置'}
      class="storage-settings"
      width={560}
      subtitle={
        desktop && kind() !== 'local'
          ? '测试连接只读取目录，不保存凭据。保存设置不会验证写入权限。'
          : undefined
      }
      onClose={props.onClose}
      busy={busy()}
      footer={
        <>
          <Show when={kind() !== 'local'}>
            <Button
              class="modal-footer-leading"
              busy={probing()}
              onClick={() => void testConnection()}
              disabled={
                working() ||
                !desktop ||
                !!duplicate() ||
                !endpoint().trim() ||
                (kind() === 's3' && !bucket().trim()) ||
                trustPin() === undefined
              }
            >
              {probing() ? '正在测试…' : '测试连接'}
            </Button>
          </Show>
          <Button onClick={props.onClose} disabled={busy()}>
            取消
          </Button>
          <Button
            type="submit"
            form={formId}
            variant="primary"
            busy={busy()}
            disabled={working() || !desktop || !!duplicate() || accountCheck() === 'required' || (kind() !== 'local' && trustPin() === undefined)}
          >
            {busy()
              ? '正在保存…'
              : locationChanged()
                ? '保存为新连接'
                : props.existing
                  ? '保存设置'
                  : '添加连接'}
          </Button>
        </>
      }
    >
      <form id={formId} class="dialog-form storage-connection-form" onSubmit={submit} autocomplete="off">
        <Show when={!desktop}>
          <Banner
            tone="info"
            role="status"
            message="连接远程存储与读取设备证书需要 Lumen 桌面版。"
            detail="浏览器演示不访问局域网设备。"
          />
        </Show>
        <div class="segmented storage-type">
          <button
            classList={{ active: kind() === 'webdav' }}
            aria-pressed={kind() === 'webdav'}
            onClick={() => changeKind('webdav')}
            type="button"
            disabled={working()}
          >
            WebDAV
          </button>
          <button
            classList={{ active: kind() === 's3' }}
            aria-pressed={kind() === 's3'}
            onClick={() => changeKind('s3')}
            type="button"
            disabled={working()}
          >
            S3 兼容存储
          </button>
        </div>
        <label>
          显示名称
          <input
            value={name()}
            onInput={(e) => setName(e.currentTarget.value)}
            placeholder="例如：家庭 NAS"
            required
            disabled={working()}
          />
        </label>
        <label>
          {kind() === 'local' ? '文件夹路径' : '服务端地址'}
          <input
            type={kind() === 'local' ? 'text' : 'url'}
            value={endpoint()}
            onInput={(e) => {
              if (endpoint().trim() !== e.currentTarget.value.trim()) clearCredentials();
              setEndpoint(e.currentTarget.value);
              clearProbe();
            }}
            placeholder={
              kind() === 'local'
                ? '选择本机文件夹'
                : kind() === 'webdav'
                  ? 'https://nas.example.com/dav/'
                  : 'https://s3.example.com'
            }
            required
            disabled={working()}
          />
        </label>
        <Show when={duplicate()}>
          {(other) => (
            <div class="storage-duplicate" role="alert">
              <p>此位置已保存为「{other().name}」。打开已有连接后会清除本次输入的内容。</p>
              <Button size="sm" onClick={() => props.onEditExisting(other())} disabled={working()}>
                打开已有连接设置
              </Button>
            </div>
          )}
        </Show>
        <Show when={kind() === 'local'}>
          <button
            class="button local-source-picker"
            type="button"
            disabled={working() || !desktop}
            onClick={async () => {
              try {
                const path = await chooseDirectory('选择存储源文件夹');
                if (path) {
                  setEndpoint(path);
                  clearProbe();
                }
              } catch (e) {
                setError(errorMessage(e));
              }
            }}
          >
            选择文件夹…
          </button>
        </Show>
        <Show when={kind() !== 'local'}>
          <TlsCertificatePanel
            endpoint={endpoint()}
            savedFingerprint={props.existing?.tls_certificate_sha256}
            savedEndpoint={props.existing?.endpoint}
            disabled={working()}
            onTrustChange={(pin) => {
              setTrustPin(pin);
              clearProbe();
            }}
          />
          <Show
            when={kind() === 'webdav'}
            fallback={
              <>
                <div class="form-row">
                  <label>
                    存储桶
                    <input
                      value={bucket()}
                      onInput={(e) => {
                        setBucket(e.currentTarget.value);
                        clearProbe();
                      }}
                      required
                      disabled={working()}
                    />
                  </label>
                  <label>
                    区域
                    <input
                      value={region()}
                      onInput={(e) => {
                        setRegion(e.currentTarget.value);
                        clearProbe();
                      }}
                      required
                      disabled={working()}
                    />
                  </label>
                </div>
                <label>
                  Access key
                  <input
                    type="password"
                    autocomplete="new-password"
                    value={accessKey()}
                    onInput={(e) => {
                      setAccessKey(e.currentTarget.value);
                      clearProbe();
                    }}
                    disabled={working()}
                  />
                </label>
                <label>
                  Secret key
                  <input
                    type="password"
                    value={secretKey()}
                    onInput={(e) => {
                      setSecretKey(e.currentTarget.value);
                      clearProbe();
                    }}
                    autocomplete="new-password"
                    disabled={working()}
                  />
                </label>
              </>
            }
          >
            <div class="form-row">
              <label>
                用户名
                <input
                  value={username()}
                  onInput={(e) => {
                    setUsername(e.currentTarget.value);
                    clearProbe();
                  }}
                  autocomplete="off"
                  disabled={working()}
                />
              </label>
              <label>
                密码
                <input
                  type="password"
                  value={password()}
                  onInput={(e) => {
                    setPassword(e.currentTarget.value);
                    clearProbe();
                  }}
                  autocomplete="new-password"
                  disabled={working()}
                />
              </label>
            </div>
          </Show>
          <label class="checkbox-label">
            <input
              type="checkbox"
              checked={remember()}
              onChange={(e) => {
                setRemember(e.currentTarget.checked);
                setError('');
              }}
              disabled={working()}
            />
            将凭据保存到系统安全存储
          </label>
          <Show when={!remember() || (props.existing && !locationChanged())}>
            <p class="credential-explanation">
              {!remember() ? '关闭应用后需重新输入凭据。' : ''}
              {props.existing?.remember_credentials && !locationChanged() && !remember()
                ? ' 保存设置时将移除此位置已有的系统凭据。'
                : ''}
              {props.existing && !locationChanged() ? ' 账号和密码或密钥均留空时沿用现有登录信息。' : ''}
            </p>
          </Show>
        </Show>
        <label>
          {kind() === 'webdav' ? '根目录' : '对象前缀'}（可选）
          <input
            value={root()}
            onInput={(e) => {
              setRoot(e.currentTarget.value);
              clearProbe();
            }}
            placeholder="photos/"
            disabled={working()}
          />
        </label>
        <Show when={locationChanged() && !duplicate()}>
          <FieldHint tone="info">
            地址、类型、根目录或存储桶已改变，将保存为新连接；原连接仍保留。
          </FieldHint>
        </Show>
        <Show when={probeSuccess() || error() || accountCheck() !== 'none'}>
          <div
            ref={(element) =>
              queueMicrotask(() => {
                if (element.isConnected) element.scrollIntoView({ block: 'nearest' });
              })
            }
          >
            <Show when={probeSuccess()}>
              <Banner tone="pick" role="status" message={probeSuccess()} />
            </Show>
            <Show when={error()}>
              <StorageError error={error()} />
            </Show>
            <Show when={accountCheck() !== 'none'}>
              <label class="checkbox-label">
                <input
                  type="checkbox"
                  checked={accountCheck() === 'confirmed'}
                  onChange={(e) => setAccountCheck(e.currentTarget.checked ? 'confirmed' : 'required')}
                  disabled={working()}
                />
                我确认这是原图片库使用的同一账号。
              </label>
            </Show>
          </div>
        </Show>
      </form>
    </Dialog>
  );
}
