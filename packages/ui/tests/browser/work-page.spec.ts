import { expect, test } from '@playwright/test';
import { nav, local } from './manager-fixture';
import { mountain, portfolio, receipt, workFixture } from './work-fixture';

test('two jobs on one folder share photo counts but advance independently and persist', async ({
  page,
}) => {
  const { jobs, calls } = await workFixture(page);
  await nav(page, '工作流').click();
  const detail = page.getByRole('article', { name: '工作详情' });
  await expect(detail.getByRole('heading', { name: mountain.name })).toBeVisible();
  await expect(detail.getByRole('button', { name: '留用 3 张' })).toBeVisible();
  await expect(detail.locator('.wf-contact button')).toHaveCount(5);
  expect(calls.filter((c) => c.command === 'asset.stats')).toHaveLength(1);
  await detail.getByRole('button', { name: '完成「精修」' }).click();
  await expect.poll(() => jobs.get(mountain.id)?.completed).toBe(2);
  await page.getByRole('option', { name: /个人作品集/ }).click();
  await expect(detail.getByRole('button', { name: '完成「选片」' })).toBeVisible();
  expect(jobs.get(portfolio.id)?.completed).toBe(0);
  await page.keyboard.press('Control+z');
  await expect.poll(() => jobs.get(mountain.id)?.completed).toBe(1);
  await expect(detail.getByRole('button', { name: '完成「精修」' })).toBeVisible();
  await detail.getByRole('button', { name: '完成「精修」' }).click();
  await expect.poll(() => jobs.get(mountain.id)?.completed).toBe(2);
  await page.reload();
  await nav(page, '工作流').click();
  await expect(detail.getByRole('button', { name: '完成「交付」' })).toBeVisible();
  await detail.getByRole('button', { name: '完成「交付」' }).click();
  await expect(page.getByRole('tab', { name: /已完成 1/ })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await detail.getByRole('button', { name: '重新打开工作' }).click();
  await expect(page.getByRole('tab', { name: /待办 3/ })).toHaveAttribute('aria-selected', 'true');
});

test('resizing a long work list keeps the active job in view and the stage panel independently scrollable', async ({
  page,
}) => {
  const stages = Array.from(
    { length: 12 },
    (_, i) => '阶段 ' + (i + 1) + ' · ' + '核对照片'.repeat(5),
  );
  const rows = Array.from({ length: 48 }, (_, i) => ({
    ...mountain,
    id: 'long-' + i,
    name: '旅行中的山麓与云海'.repeat(10) + ' ' + i,
    stages,
    completed: 11,
  }));
  await workFixture(page, rows);
  await nav(page, '工作流').click();
  const list = page.getByRole('listbox', { name: '选择工作' });
  const detail = page.getByRole('article', { name: '工作详情' });
  await list.press('End');
  const title = rows[47].name;
  await expect(detail.getByRole('heading', { name: title })).toHaveAttribute('title', title);
  await expect(detail.getByRole('button', { name: '留用 3 张' })).toBeVisible();
  const confirm = detail.getByRole('button', { name: '完成「' + stages[11] + '」' });
  for (const [width, height] of [
    [1440, 900],
    [960, 600],
    [1024, 700],
  ]) {
    await page.setViewportSize({ width, height });
    await expect(list.getByRole('option', { selected: true })).toBeInViewport();
    await confirm.focus();
    await expect(confirm).toBeInViewport();
    const layout = await page.locator('.wf-page').evaluate((root) => {
      const panels = [root, ...root.querySelectorAll('*')].filter(
        (el) =>
          el.clientHeight &&
          el.scrollHeight > el.clientHeight + 1 &&
          ['auto', 'scroll'].includes(getComputedStyle(el).overflowY),
      );
      return {
        overflow:
          document.documentElement.scrollWidth > innerWidth ||
          document.documentElement.scrollHeight > innerHeight,
        nested: panels.some((a) => panels.some((b) => a !== b && a.contains(b))),
        clipped: [
          ...root.querySelectorAll('.wf-columns, .wf-detail, .wf-info, .wf-head, .wf-rows'),
        ].some((el) => el.scrollWidth > el.clientWidth + 1),
      };
    });
    expect(layout).toEqual({ overflow: false, nested: false, clipped: false });
  }
  await page.keyboard.press('Enter');
  await expect(page.getByRole('tab', { name: /已完成 1/ })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await expect(detail.getByRole('heading', { name: title })).toBeVisible();
});

test('folder action creates a specific job without changing the saved library location', async ({
  page,
}) => {
  const { calls } = await workFixture(page, []);
  await page.getByRole('button', { name: '山麓 32' }).hover();
  await page.getByRole('button', { name: '山麓 的操作' }).click();
  await page.getByRole('menuitem', { name: /新建工作/ }).click();
  const dialog = page.getByRole('dialog', { name: '新建工作' });
  await expect(dialog.getByLabel('工作名称')).toHaveValue('山麓');
  await dialog.getByLabel('工作名称').fill('第二次审片');
  await dialog.getByRole('button', { name: '调整阶段' }).click();
  await dialog.getByLabel('阶段 1', { exact: true }).fill('初筛');
  await dialog.getByRole('button', { name: '创建工作' }).click();
  await expect(page.getByRole('button', { name: '完成「初筛」' })).toBeVisible();
  expect(calls.find((c) => c.command === 'workflow.create')?.params).toMatchObject({
    library_id: local.id,
    folder: '秋日/山麓',
    stages: ['初筛', '精修', '交付'],
    expected_binding: { root: local.root, storage_id: local.storage_id },
  });
  await page.getByRole('button', { name: '留用 3 张' }).click();
  await expect(page.getByRole('button', { name: '返回工作流' })).toBeVisible();
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.list').at(-1)?.params)
    .toMatchObject({ workflow_id: 'work-0', folder: '秋日/山麓', review_state: 'pick' });
  await page.getByRole('button', { name: '返回工作流' }).click();
  await expect(page.getByRole('heading', { name: '第二次审片' })).toBeVisible();
  expect(
    await page.evaluate(() => localStorage.getItem('nebulume.library.last-place.v1') ?? ''),
  ).not.toContain('山麓');
});

test('history offers the exact batch even outside the recent list and keeps the full culling queue', async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem('nebulume.viewer.separate-window', '1'));
  const { calls } = await workFixture(page, []);
  await nav(page, '导入').click();
  await page.getByRole('button', { name: '历史', exact: true }).click();
  const history = page.getByRole('dialog', { name: '导入历史' });
  await history.locator('summary').first().click();
  await history.getByRole('button', { name: '新建工作' }).click();
  const dialog = page.getByRole('dialog', { name: '新建工作' });
  await dialog.getByRole('button', { name: '创建工作' }).click();
  await page.getByRole('button', { name: '继续选片' }).click();
  await expect
    .poll(() => calls.find((c) => c.command === '$native/open_viewer')?.params)
    .toMatchObject({
      mode: 'cull',
      queue: {
        options: {
          library_id: local.id,
          workflow_id: 'work-0',
          import_batch_id: receipt.id,
          review_state: 'unmarked',
        },
      },
    });
  expect(calls.some((c) => c.command === 'workflow.update')).toBe(false);
});
