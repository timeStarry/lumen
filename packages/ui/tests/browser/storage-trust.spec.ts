import { expect, test, type Page } from '@playwright/test';
import type { StorageConfig, TlsCertificate } from '../../src/model';

const endpointA = 'https://nas-a.local:5006/dav/';
const endpointB = 'https://nas-b.local:5006/dav/';
const fingerprintA = 'a1'.repeat(32);
const fingerprintB = 'b2'.repeat(32);
const confirmLabel = '我已核对该设备的 SHA-256 指纹，信任此连接使用这张证书。';
function certificate(endpoint: string, sha256 = fingerprintA): TlsCertificate {
  return {
    endpoint,
    sha256,
    subject: 'CN=Family NAS',
    issuer: 'CN=Home Certificate Authority',
    not_before: '2026-01-01T00:00:00Z',
    not_after: '2027-01-01T00:00:00Z',
    subject_alt_names: ['nas.local', '192.168.1.10'],
  };
}
type Request = { command: string; params: Record<string, unknown> };

// A test-only IPC fixture exercises UI policy; backend TLS is verified by Rust tests.
async function nativeFixture(
  page: Page,
  inspect: (endpoint: string) => Promise<TlsCertificate> = async (endpoint) =>
    certificate(endpoint),
  beforeProbe?: () => Promise<void>,
) {
  const requests: Request[] = [];
  const sources: StorageConfig[] = [];
  await page.route('**/__storage_test_rpc', async (route) => {
    const request = route.request().postDataJSON() as Request;
    requests.push(request);
    try {
      let result: unknown;
      switch (request.command) {
        case 'library.list':
          result = [];
          break;
        case 'storage.list':
          result = sources;
          break;
        case 'asset.list':
          result = { items: [], total: 0 };
          break;
        case 'system.info':
          result = {};
          break;
        case 'storage.inspect_tls':
          result = await inspect(String(request.params.endpoint));
          break;
        case 'storage.add': {
          const previous = sources.find((source) => source.endpoint === request.params.endpoint);
          const source: StorageConfig = {
            id: previous?.id || `source-${sources.length + 1}`,
            revision: `revision-${requests.length}`,
            name: String(request.params.name),
            kind: request.params.kind as 'webdav' | 's3',
            endpoint: String(request.params.endpoint),
            root: String(request.params.root || ''),
            connected: false,
            credential_status: 'session',
            remember_credentials: Boolean(request.params.remember_credentials),
            tls_certificate_sha256: request.params.tls_certificate_sha256 as string | null,
          };
          if (previous) sources.splice(sources.indexOf(previous), 1, source);
          else sources.push(source);
          result = source;
          break;
        }
        case 'storage.browse':
          result = { entries: [], next_cursor: null };
          break;
        case 'storage.check':
          result = {
            id: String(request.params.id),
            connected: true,
            availability: 'online',
            credential_status: 'session',
            checked_at: '2026-11-13T00:00:00Z',
            error: null,
          };
          break;
        case 'storage.probe':
          await beforeProbe?.();
          if (request.params.password === 'fixture-echo-secret')
            throw new Error(
              'HTTP 401 Unauthorized: user fixture-only-user, password=fixture-echo-secret\nAuthorization: Bearer fixture-url-token',
            );
          result = {
            id: 'probe',
            connected: request.params.password !== 'wrong-secret',
            availability: request.params.password === 'wrong-secret' ? 'auth_required' : 'online',
            credential_status: 'session',
            checked_at: '2026-11-13T00:00:00Z',
            error: request.params.password === 'wrong-secret' ? 'HTTP 401 Unauthorized' : null,
          };
          break;
        default:
          throw new Error(`Unexpected fixture command: ${request.command}`);
      }
      await route.fulfill({ json: { result } });
    } catch (error) {
      await route.fulfill({
        json: { error: { code: 'TLS_TEST', message: (error as Error).message } },
      });
    }
  });
  await page.addInitScript(() => {
    let nextCallback = 0;
    let nextListener = 0;
    const callbacks = new Map<number, (event: unknown) => void>();
    const listeners = new Map<number, { event: string; handler: number }>();
    const runtime = window as unknown as {
      isTauri: boolean;
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: string };
          currentWebview: { label: string };
        };
        transformCallback: (callback: (event: unknown) => void) => number;
        unregisterCallback: (id: number) => void;
        invoke: (command: string, params: Record<string, unknown>) => Promise<unknown>;
      };
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        unregisterListener: (event: string, id: number) => void;
      };
    };
    runtime.isTauri = true;
    runtime.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: (event, id) => {
        const listener = listeners.get(id);
        if (listener?.event === event) {
          callbacks.delete(listener.handler);
          listeners.delete(id);
        }
      },
    };
    runtime.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: 'storage-test' },
        currentWebview: { label: 'storage-test' },
      },
      transformCallback: (callback) => {
        callbacks.set(++nextCallback, callback);
        return nextCallback;
      },
      unregisterCallback: (id) => {
        callbacks.delete(id);
      },
      invoke: async (command, params) => {
        if (command === 'plugin:window|set_theme') return null;
        if (command === 'plugin:window|theme') return 'dark';
        if (command === 'plugin:event|listen') {
          const handler = Number(params.handler);
          if (!callbacks.has(handler)) throw new Error('Unregistered fixture event callback');
          listeners.set(++nextListener, { event: String(params.event), handler });
          return nextListener;
        }
        if (command === 'plugin:event|unlisten') {
          runtime.__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener(
            String(params.event),
            Number(params.eventId),
          );
          return null;
        }
        if (command !== 'execute') throw new Error(`Unexpected native command: ${command}`);
        const response = await fetch('/__storage_test_rpc', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(params),
        });
        const body = await response.json();
        if (body.error) throw body.error;
        return body.result;
      },
    };
  });
  await page.goto('/');
  return { requests, sources };
}

async function openConnection(page: Page, endpoint: string) {
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '位置', exact: true })
    .click();
  await page.getByRole('button', { name: '添加网络位置', exact: true }).click();
  await page.getByLabel('显示名称').fill('Home NAS');
  await page.getByLabel('服务端地址').fill(endpoint);
  await page.getByRole('checkbox', { name: '将凭据保存到系统安全存储' }).uncheck();
}

test('HTTPS defaults to standard validation and LAN HTTP is explicitly marked without extra confirmation', async ({
  page,
}) => {
  const fixture = await nativeFixture(page);
  await openConnection(page, endpointA);
  await expect(page.getByRole('radio', { name: '标准校验 默认' })).toBeChecked();
  await expect(page.getByRole('checkbox', { name: confirmLabel })).toHaveCount(0);
  await page.getByRole('button', { name: '添加连接', exact: true }).click();
  await page.getByRole('button', { name: '浏览目录', exact: true }).click();
  await expect(page.getByText('HTTPS · 标准校验')).toBeVisible();
  expect(
    fixture.requests.filter((request) => request.command === 'storage.inspect_tls'),
  ).toHaveLength(0);
  expect(
    fixture.requests.find((request) => request.command === 'storage.add')!.params
      .tls_certificate_sha256,
  ).toBeNull();
  await page.getByRole('button', { name: '关闭目录浏览' }).click();
  await openConnection(page, 'http://192.168.1.10:5005/dav/');
  await expect(page.getByText('HTTP · 未加密', { exact: true })).toBeVisible();
  await expect(page.getByRole('radio')).toHaveCount(0);
  await page.getByRole('button', { name: '添加连接', exact: true }).click();
  await page
    .locator('.source-row')
    .filter({ hasText: 'http://192.168.1.10:5005/dav/' })
    .getByRole('button', { name: '浏览目录', exact: true })
    .click();
  await expect(page.getByText('HTTP · 未加密', { exact: true })).toBeVisible();
  expect(
    fixture.requests.filter((request) => request.command === 'storage.add').at(-1)!.params
      .tls_certificate_sha256,
  ).toBeNull();
});

test('device trust requires fingerprint review, sends no credentials during inspection, and supports restoring standard validation', async ({
  page,
}) => {
  const fixture = await nativeFixture(page);
  await openConnection(page, endpointA);
  await page.getByLabel('用户名', { exact: true }).fill('camera-user');
  await page.getByLabel('密码', { exact: true }).fill('test-only-secret');
  await page.getByRole('radio', { name: '信任此设备证书' }).check();
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
  await page.getByRole('button', { name: '读取设备证书', exact: true }).click();
  await expect(page.getByText('CN=Family NAS', { exact: true })).toBeVisible();
  await expect(page.getByText('CN=Home Certificate Authority', { exact: true })).toBeVisible();
  await expect(page.getByText('192.168.1.10', { exact: true })).toBeVisible();
  await expect(page.getByRole('checkbox', { name: confirmLabel })).not.toBeChecked();
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
  expect(
    fixture.requests.find((request) => request.command === 'storage.inspect_tls')!.params,
  ).toEqual({ endpoint: endpointA });
  await page.getByRole('checkbox', { name: confirmLabel }).check();
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeEnabled();
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeInViewport({
    ratio: 1,
  });
  await expect(page.getByRole('button', { name: '测试连接', exact: true })).toBeInViewport({
    ratio: 1,
  });
  await page.screenshot({ path: test.info().outputPath('storage-certificate-review.png') });
  await page.getByRole('button', { name: '重新读取证书', exact: true }).click();
  await expect(page.getByRole('checkbox', { name: confirmLabel })).not.toBeChecked();
  await page.getByRole('checkbox', { name: confirmLabel }).check();
  await page.getByRole('button', { name: '添加连接', exact: true }).click();
  await page.getByRole('button', { name: '浏览目录', exact: true }).click();
  await expect(page.getByText('HTTPS · 已信任设备证书')).toBeVisible();
  expect(
    fixture.requests.find((request) => request.command === 'storage.add')!.params
      .tls_certificate_sha256,
  ).toBe(fingerprintA);
  await page
    .locator('.source-row')
    .getByRole('button', { name: /连接设置$/ })
    .click();
  await expect(page.getByLabel('服务端地址')).toHaveValue(endpointA);
  await expect(page.getByRole('radio', { name: '信任此设备证书' })).toBeChecked();
  await expect(page.getByRole('button', { name: '保存设置' })).toBeEnabled();
  await expect(page.getByLabel('密码', { exact: true })).toHaveValue('');
  await page.getByRole('button', { name: '保存设置' }).click();
  const retained = fixture.requests
    .filter((request) => request.command === 'storage.add')
    .at(-1)!.params;
  expect(retained.tls_certificate_sha256).toBe(fingerprintA);
  expect(retained.expected_id).toBe(fixture.sources[0].id);
  expect(retained).not.toHaveProperty('create_only');
  expect(retained).not.toHaveProperty('password');
  expect(retained).not.toHaveProperty('username');
  await page
    .locator('.source-row')
    .getByRole('button', { name: /连接设置$/ })
    .click();
  await page.getByRole('radio', { name: '标准校验 默认' }).check();
  await page.getByRole('button', { name: '保存设置' }).click();
  await page.getByRole('button', { name: '浏览目录', exact: true }).click();
  await expect(page.getByText('HTTPS · 标准校验')).toBeVisible();
  expect(
    fixture.requests.filter((request) => request.command === 'storage.add').at(-1)!.params
      .tls_certificate_sha256,
  ).toBeNull();
  expect(fixture.sources).toHaveLength(1);
});

test('editing the endpoint clears confirmation and late responses cannot replace the new certificate', async ({
  page,
}) => {
  let releaseFirst!: (certificate: TlsCertificate) => void;
  const first = new Promise<TlsCertificate>((resolve) => {
    releaseFirst = resolve;
  });
  const fixture = await nativeFixture(page, (endpoint) =>
    endpoint === endpointA ? first : Promise.resolve(certificate(endpoint, fingerprintB)),
  );
  await openConnection(page, endpointA);
  await page.getByRole('radio', { name: '信任此设备证书' }).check();
  await page.getByRole('button', { name: '读取设备证书', exact: true }).click();
  await expect
    .poll(
      () => fixture.requests.filter((request) => request.command === 'storage.inspect_tls').length,
    )
    .toBe(1);
  await page.getByLabel('服务端地址').fill(endpointB);
  await page.getByRole('button', { name: '读取设备证书', exact: true }).click();
  await page.getByRole('checkbox', { name: confirmLabel }).check();
  releaseFirst(certificate(endpointA));
  await expect(page.locator('.certificate-fingerprint')).toHaveText('B2:'.repeat(31) + 'B2');
  await expect(page.getByRole('checkbox', { name: confirmLabel })).toBeChecked();
  await page.getByLabel('服务端地址').fill(endpointA);
  await expect(page.getByRole('checkbox', { name: confirmLabel })).toHaveCount(0);
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
});

test('inspection failures remain visible and never enable device trust', async ({ page }) => {
  await nativeFixture(page, async () => {
    throw new Error('TLS handshake failed: connection refused');
  });
  await openConnection(page, endpointA);
  await page.getByRole('radio', { name: '信任此设备证书' }).check();
  await page.getByRole('button', { name: '读取设备证书', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('无法连接到设备');
  await expect(page.getByRole('alert').locator('pre')).not.toBeVisible();
  await page.getByText('查看错误详情', { exact: true }).click();
  await expect(page.getByRole('alert').locator('pre')).toHaveText(
    'TLS handshake failed: connection refused',
  );
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
  await expect(page.getByRole('checkbox', { name: confirmLabel })).toHaveCount(0);
});

test('browser demonstration shows native-required state instead of simulating certificate access', async ({
  page,
}) => {
  await page.goto('/');
  await openConnection(page, endpointA);
  await expect(page.getByRole('dialog').getByRole('status')).toContainText('需要 Lumen 桌面版');
  await page.getByRole('radio', { name: '信任此设备证书' }).check();
  await expect(page.getByRole('button', { name: '读取设备证书', exact: true })).toBeDisabled();
  await expect(page.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
});

test('connection dialog can test connection before saving and clears stale probe status when edited', async ({
  page,
}) => {
  const fixture = await nativeFixture(page);
  await openConnection(page, endpointA);
  await page.getByLabel('用户名', { exact: true }).fill('camera-user');
  await page.getByLabel('密码', { exact: true }).fill('wrong-secret');

  const testBtn = page.getByRole('dialog').getByRole('button', { name: '测试连接', exact: true });
  await expect(testBtn).toBeEnabled();
  await testBtn.click();
  await expect(page.getByRole('dialog').getByRole('alert')).toContainText('账号认证失败');
  expect(fixture.requests.filter((r) => r.command === 'storage.add')).toHaveLength(0);

  await page.getByLabel('密码', { exact: true }).fill('correct-secret');
  await testBtn.click();
  await expect(page.getByRole('dialog')).toContainText('连接成功，目录访问正常。');
  expect(fixture.requests.filter((r) => r.command === 'storage.add')).toHaveLength(0);

  // Editing the endpoint clears the stale green banner so unverified edits never look tested.
  await page.getByLabel('服务端地址').fill(endpointB);
  await expect(page.getByRole('dialog')).not.toContainText('连接成功，目录访问正常。');
  await expect(page.getByLabel('密码', { exact: true })).toHaveValue('');
  await expect(page.getByLabel('用户名', { exact: true })).toHaveValue('');
  await page.getByRole('button', { name: '添加连接', exact: true }).click();
  await expect(page.locator('.source-row .source-status')).toHaveText('未验证');
  expect(fixture.requests.find((r) => r.command === 'storage.add')!.params).not.toHaveProperty(
    'password',
  );
  expect(
    fixture.requests.filter(
      (r) => r.command === 'storage.check' || r.command === 'storage.write_check',
    ),
  ).toHaveLength(0);
});

test('connection tests never save credentials or write files, and a verified save does not reconnect', async ({
  page,
}) => {
  const { requests } = await nativeFixture(page);
  await openConnection(page, endpointA);
  await page.getByRole('checkbox', { name: '将凭据保存到系统安全存储' }).check();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: '测试连接', exact: true }).click();
  await expect(dialog).toContainText('连接成功，目录访问正常。');
  expect(requests.find((r) => r.command === 'storage.probe')!.params.remember_credentials).toBe(
    false,
  );
  expect(requests.find((r) => r.command === 'storage.probe')!.params.create_only).toBe(true);
  expect(requests.some((r) => r.command === 'storage.add')).toBe(false);
  await dialog.getByRole('button', { name: '添加连接', exact: true }).click();
  await expect(page.locator('.source-row .source-status')).toHaveText('已验证');
  await expect(page.locator('.source-row')).toContainText('写入未验证');
  expect(
    requests
      .filter((r) => r.command.startsWith('storage.') && r.command !== 'storage.list')
      .map((r) => r.command),
  ).toEqual(['storage.probe', 'storage.add']);
  expect(requests.find((r) => r.command === 'storage.add')!.params.remember_credentials).toBe(true);
  expect(requests.find((r) => r.command === 'storage.add')!.params.create_only).toBe(true);
});

test('duplicate locations cannot borrow or replace another connection’s credentials', async ({
  page,
}) => {
  const { requests, sources } = await nativeFixture(page);
  await openConnection(page, endpointA);
  await page.getByRole('checkbox', { name: '将凭据保存到系统安全存储' }).check();
  await page.getByRole('button', { name: '添加连接', exact: true }).click();
  await expect(page.locator('.source-row')).toHaveCount(1);
  await openConnection(page, 'https://NAS-A.local:5006/dav');
  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('alert')).toContainText('此位置已保存为「Home NAS」');
  await expect(dialog.getByRole('button', { name: '测试连接', exact: true })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: '添加连接', exact: true })).toBeDisabled();
  await page.getByLabel('密码', { exact: true }).fill('fixture-discard');
  await page.getByLabel('密码', { exact: true }).press('Enter');
  await dialog.getByRole('button', { name: '打开已有连接设置' }).click();
  await expect(dialog).toHaveAccessibleName('连接设置');
  await expect(page.getByLabel('密码', { exact: true })).toHaveValue('');
  const save = page.getByRole('checkbox', { name: '将凭据保存到系统安全存储' });
  await expect(save).toBeChecked();
  await page.getByLabel('服务端地址').fill('https://NAS-a.local:5006/dav');
  await page.getByLabel('根目录（可选）').fill('/');
  await save.uncheck();
  await expect(dialog).toContainText('保存设置时将移除此位置已有的系统凭据');
  await expect(dialog.getByRole('button', { name: '保存设置' })).toBeEnabled();
  expect(requests.filter((r) => ['storage.add', 'storage.probe'].includes(r.command))).toHaveLength(
    1,
  );
  await dialog.getByRole('button', { name: '测试连接', exact: true }).click();
  await expect(dialog).toContainText('连接成功');
  const probe = requests.find((r) => r.command === 'storage.probe')!.params;
  expect(probe.expected_id).toBe(sources[0].id);
  expect(probe.expected_revision).toBe(sources[0].revision);
  expect(probe).not.toHaveProperty('password');
  await page.getByLabel('服务端地址').fill(endpointB);
  await expect(dialog.getByRole('button', { name: '保存为新连接' })).toBeEnabled();
  await dialog.getByRole('button', { name: '保存为新连接' }).click();
  await expect(page.locator('.source-row')).toHaveCount(2);
  const added = requests.filter((r) => r.command === 'storage.add').at(-1)!.params;
  expect(added.create_only).toBe(true);
  expect(added).not.toHaveProperty('expected_id');
  expect(added).not.toHaveProperty('expected_revision');
  await page
    .locator('.source-row')
    .last()
    .getByRole('button', { name: /连接设置$/ })
    .click();
  await page.getByLabel('服务端地址').fill(endpointA);
  await expect(dialog.getByRole('button', { name: '保存为新连接' })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: '测试连接', exact: true })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: '打开已有连接设置' })).toBeVisible();
});

test('closing a pending connection test ignores late results and keeps actions visible on a short screen', async ({
  page,
}) => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const { requests } = await nativeFixture(page, undefined, () => held);
  await openConnection(page, endpointA);
  await page.getByLabel('密码', { exact: true }).fill('fixture-previous');
  await page.setViewportSize({ width: 700, height: 560 });
  const dialog = page.getByRole('dialog');
  const check = dialog.getByRole('button', { name: '测试连接', exact: true });
  await expect(check).toBeInViewport({ ratio: 1 });
  await expect(dialog.getByRole('button', { name: '添加连接' })).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: test.info().outputPath('storage-dialog-compact.png') });
  await check.click();
  await expect.poll(() => requests.filter((r) => r.command === 'storage.probe')).toHaveLength(1);
  await expect(dialog.getByRole('button', { name: '添加连接' })).toBeDisabled();
  await dialog.getByRole('button', { name: '取消', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await page.getByRole('button', { name: '添加网络位置', exact: true }).click();
  await page.getByLabel('服务端地址').fill(endpointB);
  const late = page.waitForResponse(
    (response) =>
      response.url().endsWith('/__storage_test_rpc') &&
      response.request().postDataJSON()?.command === 'storage.probe',
  );
  release();
  await (await late).finished();
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
  await expect(dialog).not.toContainText('连接成功');
  await expect(page.getByLabel('密码', { exact: true })).toHaveValue('');
  await expect(check).toBeEnabled();
  expect(
    requests.some((r) =>
      ['storage.add', 'storage.check', 'storage.write_check'].includes(r.command),
    ),
  ).toBe(false);
});

test('a storage dialog refuses credential URLs and does not echo secrets or send hidden protocol fields', async ({
  page,
}) => {
  const { requests } = await nativeFixture(page);
  await openConnection(page, 'https://user:embedded-secret@nas-a.local/dav/');
  const dialog = page.getByRole('dialog');
  const check = dialog.getByRole('button', { name: '测试连接', exact: true });
  await check.click();
  await expect(dialog.getByRole('alert')).toContainText('地址中不能包含用户名');
  await dialog.getByRole('button', { name: '添加连接', exact: true }).click();
  expect(requests.some((r) => ['storage.probe', 'storage.add'].includes(r.command))).toBe(false);
  await page.getByLabel('服务端地址').fill(endpointA);
  await page.getByLabel('用户名', { exact: true }).fill('fixture-only-user');
  await page.getByLabel('密码', { exact: true }).fill('fixture-echo-secret');
  await check.click();
  const alert = dialog.getByRole('alert');
  await expect(alert).toContainText('账号认证失败');
  await alert.getByText('查看错误详情').click();
  await expect(alert).not.toContainText(/fixture-(?:only-user|echo-secret|url-token)/);
  await dialog.getByRole('button', { name: 'S3 兼容存储' }).click();
  await expect(alert).toHaveCount(0);
  await dialog.getByLabel('存储桶').fill('sample-bucket');
  await dialog.getByLabel('Access key').fill('fixture-access');
  await dialog.getByLabel('Secret key').fill('fixture-secret');
  await check.click();
  await expect(dialog).toContainText('连接成功，目录访问正常。');
  const candidate = requests.filter((r) => r.command === 'storage.probe').at(-1)!.params;
  expect(candidate).toMatchObject({ kind: 's3', bucket: 'sample-bucket' });
  expect(candidate).not.toHaveProperty('password');
  expect(candidate).not.toHaveProperty('username');
  await dialog.getByRole('button', { name: 'WebDAV' }).click();
  await expect(page.getByLabel('密码', { exact: true })).toHaveValue('');
  await check.click();
  await expect(dialog).toContainText('连接成功，目录访问正常。');
  const webdav = requests.filter((r) => r.command === 'storage.probe').at(-1)!.params;
  expect(webdav).not.toHaveProperty('secret_key');
  expect(webdav).not.toHaveProperty('access_key');
  expect(webdav).not.toHaveProperty('bucket');
});
