import { expect, test } from '@playwright/test';
import { fixture, local, nav, photo, remote } from './manager-fixture';
import { selectChoice } from './fixtures';

test('restoring a network library reads only cached thumbnails, including under the inspector', async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem('nebulume.last-library', 'library-nas');
    localStorage.setItem('nebulume.grid.info-open', '1');
  });
  const previews: string[] = [];
  page.on('request', (req) => {
    if (new URL(req.url()).hostname === 'neb.localhost')
      previews.push(decodeURIComponent(new URL(req.url()).pathname));
  });
  const item = {
    ...photo,
    source_key: 'trips/image.jpg',
    library_id: remote.id,
    availability: 'remote',
  };
  const calls = await fixture(page, (call) => {
    if (call.command === 'asset.list') return { items: [item], total: 1 };
    if (call.command === 'asset.get') return item;
  });
  await expect(page.getByText('当前仅显示本机缓存的缩略图。')).toBeVisible();
  await expect(page.locator('.thumbnail img')).toBeVisible();
  await expect(page.locator('.asset-inspector')).toBeVisible();
  await page.waitForLoadState('networkidle');
  expect(previews.length).toBeGreaterThan(0);
  expect(previews.every((path) => path.endsWith('/cached'))).toBe(true);
  const serverReads = () =>
    calls.filter((call) =>
      [
        'storage.check',
        'storage.write_check',
        'asset.preview',
        'asset.histogram',
        'library.scan_quick',
        'library.scan',
        'asset.focus',
      ].includes(call.command),
    );
  expect(serverReads()).toEqual([]);
  await page.getByRole('button', { name: '加载网络预览' }).click();
  await expect.poll(() => previews.some((path) => !path.endsWith('/cached'))).toBe(true);
  await expect.poll(() => calls.some((c) => c.command === 'asset.histogram')).toBe(true);
});

test('a write check cannot authorize another prefix or hide a leftover test file', async ({
  page,
}) => {
  let wrong = true;
  const calls = await fixture(page, (call) => {
    if (call.command === 'storage.write_check') {
      const result = {
        write_capability: 'verified',
        id: remote.storage_id,
        prefix: wrong ? 'other' : 'trips',
        leftover: wrong ? undefined : 'trips/.nebulume-write-test-sample.txt',
      };
      wrong = false;
      return result;
    }
  });
  await nav(page, '导入').click();
  await selectChoice(page.getByLabel('目标图片库'), remote.id);
  await page.getByRole('button', { name: '验证写入' }).click();
  await expect(page.getByRole('alert')).toContainText('与目标目录不一致');
  await page.getByRole('button', { name: '重新检测' }).click();
  await expect(page.getByRole('alert')).toContainText('trips/.nebulume-write-test-sample.txt');
  expect(
    calls.filter((call) => call.command === 'storage.write_check').map((call) => call.params),
  ).toEqual(
    Array(2).fill({
      id: remote.storage_id,
      library_id: remote.id,
      expected_prefix: remote.source_prefix,
    }),
  );
});

test('opening a local library loads no editor or background workspaces until they are used', async ({
  page,
}) => {
  const urls: string[] = [];
  page.on('request', (req) => urls.push(new URL(req.url()).pathname));
  await fixture(page, (call) => {
    if (call.command === 'library.list') return [local];
  });
  await expect(page.locator('.photo-grid .thumbnail img').first()).toBeVisible();
  await expect(page.locator('.import-workspace')).toHaveCount(0);
  expect(
    urls.filter((p) =>
      /\/(ImportWorkspace|StorageWorkspace|Viewer|EditPanel|SettingsWorkspace)\.tsx$/.test(p),
    ),
  ).toEqual([]);
  expect(urls.some((p) => p.endsWith('/demo.ts'))).toBe(false);
  await nav(page, '导入').click();
  await expect(page.locator('.import-workspace')).toBeVisible();
  await nav(page, '图片库').click();
  await expect(page.locator('.import-workspace')).toHaveCount(1);
  await expect(page.locator('.import-workspace')).toBeHidden();
});

test('startup read failure has a copyable detail and retry instead of the first-run prompt', async ({
  page,
}) => {
  let attempts = 0;
  await fixture(page, (call) => {
    if (call.command === 'library.list' && ++attempts === 1) throw new Error('catalog unavailable');
  });
  await expect(page.getByRole('heading', { name: '无法读取图片库列表' })).toBeVisible();
  await expect(page.getByRole('heading', { name: '建立第一个图片库' })).toHaveCount(0);
  const error = page.getByRole('alert').filter({ hasText: 'catalog unavailable' });
  await expect(error).toHaveCSS('user-select', 'text');
  await page.getByRole('button', { name: '重新读取图片库' }).click();
  await expect(page.locator('.photo-grid .thumbnail').first()).toBeVisible();
  await expect(error).toHaveCount(0);
  expect(attempts).toBe(2);
});

test('remote sidecar automation is a separate, failure-safe setting', async ({ page }) => {
  let fail = true;
  const calls = await fixture(page, (call) => {
    if (call.command === 'xmp.policy.get') return { auto_write: true, remote_auto_write: false };
    if (call.command === 'xmp.policy.set') {
      if (fail) throw new Error('catalog is read only');
      return call.params;
    }
  });
  await nav(page, '设置').click();
  await page
    .getByRole('navigation', { name: '设置导航' })
    .getByRole('button', { name: /编辑.*导出/ })
    .click();
  await expect(page.getByText(/交给外部编辑器.*用默认应用查看时不写入/)).toBeVisible();
  const remoteSwitch = page.getByRole('switch', { name: '同步网络图片库的 .xmp' });
  await expect(remoteSwitch).toBeEnabled();
  await expect(remoteSwitch).not.toBeChecked();
  expect(calls.filter((call) => call.command === 'xmp.policy.set')).toHaveLength(0);
  await remoteSwitch.press('Space');
  await expect(page.getByText(/catalog is read only/)).toBeVisible();
  await expect(remoteSwitch).not.toBeChecked();
  fail = false;
  await remoteSwitch.press('Space');
  await expect(remoteSwitch).toBeEnabled();
  await expect(remoteSwitch).toBeChecked();
  expect(calls.filter((call) => call.command === 'xmp.policy.set').at(-1)?.params).toEqual({
    auto_write: true,
    remote_auto_write: true,
  });
});
