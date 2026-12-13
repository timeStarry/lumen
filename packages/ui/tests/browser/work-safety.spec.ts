import { test, expect } from '@playwright/test';
import { nav, remote } from './manager-fixture';
import { mountain, photoStats, portfolio, workFixture } from './work-fixture';

test('bounded window for ten thousand jobs with one selected photo query and keyboard search', async ({
  page,
}) => {
  const jobs = Array.from({ length: 10000 }, (_, n) => ({
    ...mountain,
    id: 'job-' + n,
    name: '旅行项目 ' + n,
  }));
  const { calls } = await workFixture(page, jobs);
  await page.keyboard.press('Control+4');
  const list = page.getByRole('listbox', { name: '选择工作' });
  const details = page.getByRole('article', { name: '工作详情' });
  await expect(list).toBeVisible({ timeout: 15000 });
  await expect(details.getByRole('button', { name: '留用 3 张' })).toBeVisible();
  expect(await list.getByRole('option').count()).toBeLessThan(20);
  expect(calls.filter((c) => c.command === 'asset.stats')).toHaveLength(1);
  await list.focus();
  await page.keyboard.press('End');
  await expect(details.getByRole('heading', { name: '旅行项目 9999' })).toBeVisible();
  await expect(list.getByRole('option', { selected: true })).toBeInViewport();
  await page.keyboard.press('Home');
  await page.keyboard.press('ArrowDown');
  await expect(details.getByRole('heading', { name: '旅行项目 1', exact: true })).toBeVisible();
  await page.keyboard.press('Control+f');
  const search = page.getByRole('searchbox', { name: '搜索工作' });
  await expect(search).toBeFocused();
  await search.fill('目 3456');
  await expect(list.getByRole('option')).toHaveCount(1);
  await expect(details.getByRole('heading', { name: '旅行项目 3456' })).toBeVisible();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(list).toBeFocused();
  expect(calls.filter((c) => c.command === 'asset.stats').length).toBeLessThan(10);
  for (const call of calls.filter((c) => c.command === 'asset.list' && c.params.workflow_id))
    expect(call.params.limit).toBe(12);
});

test('write failure rolls back, a separate viewer updates shared counters, stages stay manual', async ({
  page,
}) => {
  let fail = true;
  let marked = false;
  const { calls, jobs } = await workFixture(page, [mountain, portfolio], (call) => {
    if (call.command === 'workflow.update' && fail) {
      fail = false;
      throw Error('E_CONFLICT: modified by another client');
    }
    if (call.command === 'asset.stats' && marked)
      return { ...photoStats, unprocessed: 0, picks: 12 };
  });
  await nav(page, '工作流').click();
  await page.getByRole('button', { name: '完成「精修」' }).click();
  await expect(page.getByText(/核对最新进度/)).toBeVisible();
  await expect(page.getByRole('button', { name: '完成「精修」' })).toBeVisible();
  marked = true;
  await page.evaluate(() => {
    const channel = new BroadcastChannel('lumen.catalog.flags');
    for (let n = 0; n < 10; n++) channel.postMessage([{ id: 'frame-' + n, flag: 'pick' }]);
    channel.close();
  });
  await expect(page.getByRole('button', { name: '留用 12 张' })).toBeVisible();
  await page.getByRole('option', { name: /个人作品集/ }).click();
  await expect(page.getByRole('button', { name: '留用 12 张' })).toBeVisible();
  expect(jobs.get(mountain.id)?.completed).toBe(1);
  expect(jobs.get(portfolio.id)?.completed).toBe(0);
  expect(calls.filter((c) => c.command === 'workflow.update')).toHaveLength(1);
  expect(calls.filter((c) => c.command === 'asset.stats').length).toBeLessThan(6);
});

test('an offline source only requests cached thumbnails and a rebind never falls back to another folder', async ({
  page,
}) => {
  const linked = { ...mountain, library_id: remote.id, library_name: remote.name };
  const requests: string[] = [];
  page.on('request', (req) => {
    const url = new URL(req.url());
    if (
      url.hostname === 'neb.localhost' &&
      decodeURIComponent(url.pathname).includes('remote-frame')
    )
      requests.push(decodeURIComponent(url.pathname));
  });
  const { calls, jobs } = await workFixture(page, [linked]);
  await nav(page, '工作流').click();
  await expect(page.getByRole('button', { name: '留用 3 张' })).toBeVisible();
  await expect(page.locator('.wf-contact img:visible')).toHaveCount(5);
  expect(requests.length).toBeGreaterThan(0);
  expect(requests.every((path) => path.endsWith('/cached'))).toBe(true);
  expect(
    calls.some(
      ({ command, params }) =>
        params.library_id === remote.id &&
        /library\.scan|storage\.check|asset\.preview/.test(command),
    ),
  ).toBe(false);
  const boundary = calls.length;
  jobs.set(linked.id, { ...linked, source_unavailable: true, revision: linked.revision + 1 });
  await page.getByRole('button', { name: '查看留用' }).click();
  await expect(page.getByText(/原图片库或导入批次已失效/)).toBeVisible();
  expect(
    calls
      .slice(boundary)
      .some((c) => ['asset.stats', 'asset.list', '$native/open_viewer'].includes(c.command)),
  ).toBe(false);
  await expect(page.getByRole('button', { name: '完成「精修」' })).toHaveCount(0);
  await page.getByRole('button', { name: '归档', exact: true }).click();
  await expect(page.getByRole('button', { name: '恢复工作' })).toBeVisible();
});

test('edit keeps the confirmed prefix and archive can be undone without touching files', async ({
  page,
}) => {
  const { calls, jobs } = await workFixture(page, [mountain]);
  await nav(page, '工作流').click();
  await page.getByRole('button', { name: '编辑工作' }).click();
  const dialog = page.getByRole('dialog', { name: '编辑工作' });
  await dialog.getByLabel('工作名称').fill('夏季画册');
  await dialog.getByRole('button', { name: '调整阶段' }).click();
  await expect(dialog.getByLabel('阶段 1', { exact: true })).toHaveCount(0);
  await dialog.getByLabel('阶段 2', { exact: true }).fill('修图后复核');
  await dialog.getByRole('button', { name: '保存' }).click();
  await expect(page.getByRole('heading', { name: '夏季画册' })).toBeVisible();
  await page.getByRole('button', { name: '归档', exact: true }).click();
  await expect.poll(() => jobs.get(mountain.id)?.archived).toBe(true);
  await page.keyboard.press('Control+z');
  await expect.poll(() => jobs.get(mountain.id)?.archived).toBe(false);
  expect(jobs.get(mountain.id)?.stages).toEqual(['选片', '修图后复核', '交付']);
  expect(calls.some((c) => /asset\.(mark|trash|delete)|import\.execute/.test(c.command))).toBe(
    false,
  );
});

test('reopening from task is deliberate and previews carry the exact folder into a separate viewer', async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem('nebulume.viewer.separate-window', '1'));
  const { calls } = await workFixture(page, [mountain]);
  await nav(page, '工作流').click();
  await page.locator('.wf-contact button').last().click();
  await expect
    .poll(() => calls.find((c) => c.command === '$native/open_viewer')?.params)
    .toMatchObject({
      assetId: 'frame-11',
      queue: {
        options: {
          workflow_id: mountain.id,
          folder: mountain.folder,
        },
      },
    });
  await expect(page.getByRole('button', { name: '返回工作流' })).toBeVisible();
});
