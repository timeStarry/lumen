import { expect, test } from '@playwright/test';
import { nav } from './manager-fixture';
import { mountain, workFixture } from './work-fixture';

test('an empty catalog leads back to the library and never fabricates jobs or sources', async ({
  page,
}) => {
  const { calls } = await workFixture(page, [], ({ command }) => {
    if (command === 'library.list' || command === 'storage.list') return [];
  });
  await nav(page, '工作流').click();
  await expect(page.getByText('先添加一个图片库', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: '新建工作' })).toHaveCount(0);
  await page.getByRole('button', { name: '前往图片库' }).click();
  await expect(nav(page, '图片库')).toHaveAttribute('aria-current', 'page');
  expect(calls.some((c) => c.command.startsWith('asset.') || c.command === 'workflow.create')).toBe(
    false,
  );
});

test('an interrupted list read offers retry without pretending there are no jobs', async ({
  page,
}) => {
  let attempts = 0;
  const { calls } = await workFixture(page, [mountain], ({ command }) => {
    if (command === 'workflow.list' && !attempts++) throw Error('暂时无法读取目录');
  });
  await nav(page, '工作流').click();
  const error = page.getByRole('alert').filter({ hasText: '未能读取工作' });
  await expect(error).toContainText('暂时无法读取目录');
  await expect(page.getByRole('button', { name: '创建第一项工作' })).toHaveCount(0);
  expect(calls.some((c) => c.params.workflow_id)).toBe(false);
  await error.getByRole('button', { name: '重新读取' }).click();
  await expect(page.getByRole('heading', { name: mountain.name })).toBeVisible();
  await expect(page.getByRole('button', { name: '留用 3 张' })).toBeVisible();
  expect(attempts).toBe(2);
});

test('the first job can be created, undone and restored without changing any photos', async ({
  page,
}) => {
  const { calls, jobs } = await workFixture(page, []);
  await nav(page, '工作流').click();
  await page.getByRole('button', { name: '创建第一项工作' }).click();
  const form = page.getByRole('dialog', { name: '新建工作' });
  await form.getByLabel('工作名称').fill('第一次冲印');
  await form.getByRole('button', { name: '创建工作' }).click();
  await expect(page.getByRole('heading', { name: '第一次冲印' })).toBeVisible();
  const changes = () => calls.filter((c) => c.command === 'workflow.update').length;
  expect(jobs.size).toBe(1);
  await page.keyboard.press('Control+z');
  await expect.poll(changes).toBe(1);
  await expect(page.getByRole('tab', { name: '已归档 1' })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await page.getByRole('button', { name: '恢复工作' }).click();
  await expect.poll(changes).toBe(2);
  await expect(page.getByRole('tab', { name: '待办 1' })).toHaveAttribute('aria-selected', 'true');
  expect([...jobs.values()][0]).toMatchObject({
    archived: false,
    completed: 0,
    name: '第一次冲印',
  });
  expect(
    calls.every(
      (c) =>
        !c.command.startsWith('asset.') ||
        [
          'asset.list',
          'asset.ids',
          'asset.stats',
          'asset.facets',
          'asset.get',
          'asset.histogram',
          'asset.focus',
        ].includes(c.command),
    ),
  ).toBe(true);
});

test('a native settings request waits until the current work form is dismissed', async ({
  page,
}) => {
  const { calls } = await workFixture(page);
  await nav(page, '工作流').click();
  await expect(page.getByRole('heading', { name: mountain.name })).toBeVisible();
  await page.keyboard.press('Control+n');
  const form = page.getByRole('dialog', { name: '新建工作' });
  const name = form.getByLabel('工作名称');
  await expect(name).toBeFocused();
  await name.press('ControlOrMeta+a');
  await name.press('Backspace');
  await expect(name).toHaveAccessibleDescription('请填写工作名称。');
  await expect(name).toBeFocused();
  await name.pressSequentially('Album');
  await expect(name).toHaveAccessibleDescription('');
  await expect(name).toHaveValue('Album');
  await expect(name).toBeFocused();
  await name.fill('尚未确认的工作');
  await page.evaluate(() => {
    const host = window as unknown as {
      __emitTauriEvent: (event: string, payload: unknown) => void;
    };
    host.__emitTauriEvent('lumen-open-ai-settings', { hash: '#settings-ai' });
  });
  await expect(form.getByLabel('工作名称')).toHaveValue('尚未确认的工作');
  await expect(name).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(form).toBeHidden();
  await expect(nav(page, '设置')).toHaveAttribute('aria-current', 'page');
  expect(calls.some((c) => c.command === 'workflow.create')).toBe(false);
});
