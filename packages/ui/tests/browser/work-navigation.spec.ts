import { expect, test } from '@playwright/test';
import { openCard, plan, run } from './import-fixture';
import { local, nav, photo } from './manager-fixture';
import { mountain, photoStats, portfolio, receipt, receiptWork, workFixture } from './work-fixture';

test('canceling work creation does not dismiss or reset a completed import', async ({ page }) => {
  const { calls } = await workFixture(page, [], ({ command, params }) => {
    if (command === 'import.plan') return plan('create', String(params.source), ['PHOTO.NEF']);
    if (command === 'import.execute')
      return {
        ...receipt,
        copied: 1,
        total: 1,
        plan_id: 'create',
        destination: local.root,
        items: [],
        originals_retained: true,
        indexing: { indexed: 1, skipped: 0, errors: [] },
        batch: { ...receipt, asset_count: 1, copied: 1, duplicates: 0 },
      };
  });
  await openCard(page);
  await run(page).click();
  const show = page.getByRole('button', { name: '查看本次导入' });
  await expect(show).toBeVisible();
  await page.getByRole('button', { name: '新建工作' }).click();
  await expect(page.getByRole('dialog', { name: '新建工作' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(show).toBeVisible();
  expect(calls.filter((c) => c.command === 'import.execute')).toHaveLength(1);
  expect(calls.some((c) => c.command.startsWith('workflow.'))).toBe(false);
});

test('canceling from import history keeps the same receipt expanded without rereading', async ({
  page,
}) => {
  const { calls } = await workFixture(page);
  await nav(page, '导入').click();
  await page.getByRole('button', { name: '历史', exact: true }).click();
  const drawer = page.getByRole('dialog', { name: '导入历史' });
  await drawer.locator('summary').first().click();
  await drawer.getByRole('button', { name: '新建工作' }).click();
  await page
    .getByRole('dialog', { name: '新建工作' })
    .getByRole('button', { name: '取消' })
    .click();
  await expect(drawer.getByRole('button', { name: '查看本次导入' })).toBeVisible();
  expect(calls.filter((c) => c.command === 'import.history')).toHaveLength(1);
  expect(calls.some((c) => c.command.startsWith('workflow.'))).toBe(false);
});

test('return from photos targets the originating work even after a detour to another job', async ({
  page,
}) => {
  const { calls } = await workFixture(page);
  await nav(page, '工作流').click();
  await page.getByRole('button', { name: '查看留用' }).click();
  const back = page.getByRole('button', { name: '返回工作流' });
  await expect(back).toBeVisible();
  await page.keyboard.press('Control+k');
  await page.getByLabel('搜索命令或目标').fill('清除全部筛选条件');
  await page.keyboard.press('Enter');
  await expect
    .poll(() => calls.filter((call) => call.command === 'asset.list').at(-1)?.params)
    .toMatchObject({ folder: mountain.folder, workflow_id: mountain.id });
  await nav(page, '工作流').click();
  await page.getByRole('searchbox', { name: '搜索工作' }).fill('个人');
  await expect(page.getByRole('heading', { name: portfolio.name })).toBeVisible();
  await nav(page, '图片库').click();
  await back.click();
  await expect(page.getByRole('heading', { name: mountain.name })).toBeVisible();
});

test('clear filters keeps the linked batch until the user explicitly leaves it', async ({
  page,
}) => {
  const { calls } = await workFixture(page, [receiptWork]);
  await nav(page, '工作流').click();
  await page.getByRole('button', { name: '留用 3 张' }).click();
  await page.getByRole('button', { name: '清除全部', exact: true }).click();
  await expect(page.getByRole('button', { name: '清除全部', exact: true })).toHaveCount(0);
  const latest = () => calls.filter((c) => c.command === 'asset.list').at(-1)?.params;
  await expect.poll(() => latest()?.review_state).toBeUndefined();
  expect(latest()).toMatchObject({ workflow_id: receiptWork.id, import_batch_id: receipt.id });
  await page.getByRole('button', { name: /移除筛选：导入/ }).click();
  await expect(page.getByRole('button', { name: '返回工作流' })).toHaveCount(0);
  await expect.poll(() => latest()?.workflow_id).toBeUndefined();
  expect(latest()?.import_batch_id).toBeUndefined();
});

for (const work of [mountain, receiptWork]) {
  test(`focal length and ISO keep the original ${work.folder ? 'folder' : 'import'} work scope`, async ({
    page,
  }) => {
    const { calls } = await workFixture(page, [work], ({ command }) => {
      if (command === 'asset.stats')
        return {
          ...photoStats,
          focal: [{ label: '36–50', min: 36, max: 50.99, count: 3 }],
          iso: [{ label: '400', min: 201, max: 400, count: 2 }],
        };
    });
    const scope = {
      library_id: work.library_id,
      workflow_id: work.id,
      ...(work.folder ? { folder: work.folder } : { import_batch_id: receipt.id }),
    };
    const last = (command: string) => calls.filter((c) => c.command === command).at(-1)?.params;
    await nav(page, '工作流').click();
    await page.getByRole('button', { name: '查看全部照片', exact: true }).click();
    const tab = page.getByRole('tab', { name: '概览' });
    const overview = page.getByRole('region', { name: '图片库概览' });
    await tab.click();
    await overview.getByLabel('焦段分布').getByRole('button').click();
    const focal = { ...scope, focal_min: 36, focal_max: 50.99 };
    await expect.poll(() => last('asset.list')).toMatchObject(focal);
    await tab.click();
    await overview.getByLabel('感光度 ISO').getByRole('button').click();
    expect(last('asset.stats')).toMatchObject(focal);
    await expect
      .poll(() => last('asset.list'))
      .toMatchObject({ ...focal, iso_min: 201, iso_max: 400 });
    await page.getByRole('button', { name: '返回工作流' }).click();
    await expect(page.getByRole('heading', { name: work.name })).toBeVisible();
  });
}

test('an asset that became network-backed uses cached images even with a stale local library', async ({
  page,
}) => {
  const requests: string[] = [];
  page.on('request', (req) => {
    if (req.url().includes('moved-photo'))
      requests.push(decodeURIComponent(new URL(req.url()).pathname));
  });
  await workFixture(page, [mountain], ({ command, params }) => {
    if (command === 'asset.list' && params.workflow_id)
      return { items: [{ ...photo, id: 'moved-photo', network_path: true }], total: 1 };
  });
  await nav(page, '工作流').click();
  await expect(page.locator('.wf-contact img:visible')).toHaveCount(1);
  expect(requests.length).toBeGreaterThan(0);
  expect(requests.every((request) => request.endsWith('/cached'))).toBe(true);
});

test('focus checks work metadata without rereading photos, a burst of flags refreshes counts only', async ({
  page,
}) => {
  const { calls } = await workFixture(page);
  await nav(page, '工作流').click();
  await expect(page.locator('.wf-contact img:visible')).toHaveCount(5);
  const count = (command: string) => calls.filter((c) => c.command === command).length;
  const before = [count('workflow.list'), count('asset.stats'), count('asset.list')];
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect.poll(() => count('workflow.list')).toBe(before[0] + 1);
  await page.evaluate(() => {
    const channel = new BroadcastChannel('lumen.catalog.flags');
    for (let i = 0; i < 24; i++) channel.postMessage([{ id: 'frame-' + i, rating: 3 }]);
    channel.close();
  });
  await expect.poll(() => count('asset.stats')).toBe(before[1] + 1);
  expect(count('asset.list')).toBe(before[2]);
  expect(count('workflow.list')).toBe(before[0] + 1);
});
