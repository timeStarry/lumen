import { expect, test } from '@playwright/test';
import { fixture, local, remote } from './manager-fixture';
import { openCard, plan, run, scan } from './import-fixture';

test('a changed source immediately invalidates the review and ignores an older scan', async ({
  page,
}) => {
  let release!: () => void;
  const response = new Promise<void>((resolve) => {
    release = resolve;
  });
  let scanning = false;
  const calls = await fixture(page, async (call) => {
    if (call.command !== 'import.plan') return undefined;
    const source = String(call.params.source);
    if (source === 'F:\\') {
      scanning = true;
      await response;
      return plan('slow', source, ['late.jpg']);
    }
    return plan('new', source, [source === 'E:\\' ? 'first.jpg' : 'current.jpg']);
  });
  await openCard(page);
  await expect(run(page)).toBeEnabled();
  await page.getByRole('button', { name: '更换来源' }).click();
  const path = page.locator('#import-source-path');
  await path.fill('F:\\');
  await expect(run(page)).toHaveCount(0);
  await scan(page).click();
  await expect.poll(() => scanning).toBe(true);
  await path.fill('G:\\');
  await scan(page).click();
  await expect(page.locator('.import-item-name')).toHaveText('current.jpg');
  await expect(
    page.getByRole('complementary', { name: '导入设置与操作' }).getByText('current.jpg'),
  ).toBeVisible();
  release();
  await page.waitForLoadState('networkidle');
  await expect(page.getByText('late.jpg', { exact: true })).toHaveCount(0);
  expect(calls.filter((call) => call.command === 'import.execute')).toHaveLength(0);
});

test('subset survives replanning, includes XMP exactly once and cannot replay a failed execution', async ({
  page,
}) => {
  let generation = 0;
  const calls = await fixture(page, (call) => {
    if (call.command === 'import.plan')
      return plan('scan-' + ++generation, String(call.params.source));
    if (call.command === 'import.execute') throw new Error('读卡器已断开');
    return undefined;
  });
  await openCard(page);
  await expect(run(page)).toContainText('3 项');
  await expect(page.locator('.organize-example')).toHaveText('2026-10-22/IMG.NEF');
  await page.getByRole('checkbox', { name: /IMG\.NEF/ }).uncheck();
  await expect(page.locator('.organize-example')).toHaveText('2026-10-22/IMG.jpg');
  await expect(page.locator('.import-item-card').filter({ hasText: 'IMG.NEF' })).toContainText(
    '未勾选',
  );
  await expect(page.getByRole('checkbox', { name: /IMG\.jpg/ })).toBeChecked();
  await expect(page.getByRole('checkbox', { name: /IMG\.xmp/ })).toBeDisabled();
  await expect(run(page)).toContainText('2 项');
  await page.getByRole('button', { name: '高级整理规则' }).click();
  await page.getByLabel('子目录（可选）').fill('Trip');
  await expect(run(page)).toHaveCount(0);
  await expect.poll(() => generation).toBe(2);
  await expect(run(page)).toContainText('2 项');
  await run(page).click();
  await expect(page.getByText(/读卡器已断开/)).toBeVisible();
  await expect(run(page)).toHaveCount(0);
  expect(
    calls.filter((call) => call.command === 'import.execute').map((call) => call.params),
  ).toEqual([
    {
      plan_id: 'scan-2',
      library_id: local.id,
      selected_sources: ['E:\\IMG.jpg', 'E:\\IMG.xmp'],
    },
  ]);
  await scan(page).click();
  await expect.poll(() => generation).toBe(3);
  await expect(run(page)).toContainText('2 项');
  await expect(page.getByRole('checkbox', { name: /IMG\.NEF/ })).not.toBeChecked();
});

test('an invalid destination or backup cannot arm the last successful plan', async ({ page }) => {
  const calls = await fixture(page, (call) => {
    if (call.command === 'import.plan') return plan('stable', 'E:\\');
    return undefined;
  });
  await openCard(page);
  await expect(run(page)).toBeEnabled();
  await page.getByRole('button', { name: '高级整理规则' }).click();
  const input = page.getByLabel('子目录（可选）');
  await input.fill('../wrong');
  await expect(input).toHaveAttribute('aria-invalid', 'true');
  await expect(run(page)).toHaveCount(0);
  await expect(scan(page)).toBeDisabled();
  await input.fill('Trip');
  await expect(run(page)).toBeEnabled();
  await page.getByRole('switch', { name: '同时备份到副盘' }).click();
  await expect(run(page)).toHaveCount(0);
  await expect(scan(page)).toBeDisabled();
  expect(calls.filter((call) => call.command === 'import.execute')).toHaveLength(0);
});

test('cancellation is scoped to the reviewed plan and displays a retryable error', async ({
  page,
}) => {
  let release!: () => void;
  const finish = new Promise<void>((resolve) => {
    release = resolve;
  });
  let polled = 0;
  const calls = await fixture(page, async (call) => {
    if (call.command === 'import.plan') return plan('own', 'E:\\');
    if (call.command === 'import.execute') {
      await finish;
      return { id: 'done', status: 'cancelled', items: [], copied: 0, failed: 0, duplicates: 0 };
    }
    if (call.command === 'import.status')
      return { active: true, plan_id: polled++ < 2 ? 'other' : 'own' };
    if (call.command === 'import.cancel') throw new Error('正在重连');
    return undefined;
  });
  try {
    await openCard(page);
    await run(page).click();
    const stop = page.getByRole('button', { name: '取消导入' });
    await expect(stop).toBeDisabled();
    await expect(stop).toBeEnabled();
    await stop.click();
    await expect(page.getByText(/尚未停止导入/)).toBeVisible();
    await expect(stop).toBeEnabled();
    expect(calls.find((call) => call.command === 'import.cancel')?.params).toEqual({
      plan_id: 'own',
    });
  } finally {
    release();
  }
  await expect(page.getByRole('heading', { name: '已取消' })).toBeVisible();
});

test('a remembered network target does not run checks or a remote plan just by arriving', async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem('nebulume.import.prefs', JSON.stringify({ targetId: 'library-nas' })),
  );
  const calls = await fixture(page, (call) => {
    if (call.command === 'library.list') return [local, { ...remote, source_revision: 'first' }];
    if (call.command === 'import.plan') return plan('asked', String(call.params.source));
  });
  await openCard(page);
  await expect(page.getByLabel('目标图片库')).toHaveAttribute('data-value', 'library-nas');
  await expect(scan(page)).toBeEnabled();
  await page.waitForLoadState('networkidle');
  expect(
    calls.filter((call) => ['storage.write_check', 'import.plan'].includes(call.command)),
  ).toEqual([]);
  await scan(page).click();
  await expect
    .poll(() => calls.find((call) => call.command === 'import.plan')?.params.library_id)
    .toBe('library-nas');
  await expect(run(page)).toBeDisabled();
  expect(calls.filter((call) => call.command === 'storage.write_check')).toHaveLength(0);
  await page.getByRole('button', { name: '验证写入' }).click();
  await expect
    .poll(() => calls.filter((call) => call.command === 'storage.write_check'))
    .toHaveLength(1);
  for (const command of ['import.plan', 'storage.write_check'])
    expect(calls.find((call) => call.command === command)?.params).toMatchObject({
      ...(command === 'import.plan' ? { expected_storage_id: 'nas' } : { id: 'nas' }),
      expected_revision: 'first',
      expected_prefix: 'trips/',
    });
  await expect(run(page)).toBeEnabled();
});

test('rescan after a backup failure can verify existing primary copies and retry the secondary disk', async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem(
      'nebulume.import.prefs',
      JSON.stringify({
        backupEnabled: true,
        backupPath: 'F:\\Copies',
      }),
    ),
  );
  let executions = 0;
  const calls = await fixture(page, (call) => {
    if (call.command === 'import.plan') {
      const snapshot = plan('scan-' + executions, 'E:\\', ['Set-A.NEF']);
      if (executions) snapshot.items[0].status = 'duplicate';
      return {
        ...snapshot,
        duplicate_count: executions,
        backup_destination: call.params.backup_destination,
      };
    }
    if (call.command === 'import.execute') {
      const failed = ++executions === 1;
      return {
        id: 'job-' + executions,
        status: failed ? 'partial' : 'completed',
        total: 1,
        items: [{
          source: 'E:\\Set-A.NEF',
          destination: 'Set-A.NEF',
          size: 10,
          status: failed ? 'copied' : 'duplicate',
        }],
        copied: failed ? 1 : 0,
        failed: 0,
        duplicates: failed ? 0 : 1,
        backup_destination: 'F:\\Copies',
        backup_copied: failed ? 0 : 1,
        backup_failed: failed ? 1 : 0,
        backup_errors: failed ? ['Set-A.NEF: 磁盘已满'] : [],
        indexing: { indexed: 1, skipped: 0, errors: [] },
      };
    }
  });
  await openCard(page);
  await run(page).click();
  await expect(page.getByRole('heading', { name: '主库已完成，副盘备份不完整' })).toBeVisible();
  await page.getByText(/查看副盘备份错误/).click();
  await expect(page.getByText(/Set-A.NEF: 磁盘已满/)).toBeVisible();
  await page.getByRole('button', { name: '重新扫描此来源' }).click();
  await page.getByRole('button', { name: '核验并补齐备份' }).click();
  await expect(page.getByText('副盘已核验，新增 1 项')).toBeVisible();
  const submissions = calls.filter((call) => call.command === 'import.execute');
  expect(submissions.map((c) => c.params.plan_id)).toEqual(['scan-0', 'scan-1']);
  for (const submission of submissions) expect(submission.params).not.toHaveProperty('selected_sources');
});
