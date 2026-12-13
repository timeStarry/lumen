import { expect, test, type Page } from '@playwright/test';
import { fixture } from './manager-fixture';
import { openCard, plan, run } from './import-fixture';

async function withBackup(page: Page) {
  await page.addInitScript(() =>
    localStorage.setItem(
      'nebulume.import.prefs',
      JSON.stringify({ deduplicate: false, backupEnabled: true, backupPath: 'F:\\Copies' }),
    ),
  );
}

for (const repair of [false, true]) {
  test('a hidden unchecked video stays excluded from ' + (repair ? 'repair' : 'import'), async ({
    page,
  }) => {
    await withBackup(page);
    let generation = 0;
    const calls = await fixture(page, (call) => {
      if (call.command === 'import.execute') throw new Error('到达提交边界');
      if (call.command !== 'import.plan') return;
      const videos = (call.params.rules as { include_videos?: boolean }).include_videos !== false;
      const snapshot = plan('scan-' + ++generation, 'E:\\', videos ? ['A.NEF', 'B.mov'] : ['A.NEF']);
      if (call.params.deduplicate) {
        for (const item of snapshot.items)
          if (repair || item.source.endsWith('B.mov')) item.status = 'duplicate';
      }
      return {
        ...snapshot,
        duplicate_count: snapshot.items.filter((item) => item.status === 'duplicate').length,
        backup_destination: call.params.backup_destination,
      };
    });
    await openCard(page);
    const video = page.getByRole('checkbox', { name: /B\.mov/ });
    const include = page.getByRole('switch', { name: '包含视频文件' });
    await video.uncheck();
    await include.click();
    await expect.poll(() => generation).toBe(2);
    await expect(run(page)).toContainText('1 项');
    await expect(video).toHaveCount(0);
    await include.click();
    await expect(video).toBeVisible();
    await expect(video).not.toBeChecked();
    await page.getByRole('switch', { name: '跳过图片库里已有的照片' }).click();
    await expect(page.locator('.import-item-card').filter({ hasText: 'B.mov' })).toContainText(
      '重复跳过',
    );
    if (repair) {
      await expect(page.getByText(/核验 1 项已有文件/)).toBeVisible();
      await page.getByRole('button', { name: '核验并补齐备份' }).click();
    } else {
      await run(page).click();
    }
    await expect(page.getByText(/到达提交边界/)).toBeVisible();
    expect(calls.filter((call) => call.command === 'import.execute').map((c) => c.params))
      .toEqual([expect.objectContaining({ plan_id: 'scan-4', selected_sources: ['E:\\A.NEF'] })]);
  });
}

test('the likely-match switch never rechecks an individually excluded item', async ({ page }) => {
  const calls = await fixture(page, (call) => {
    if (call.command === 'import.execute') throw new Error('到达提交边界');
    if (call.command !== 'import.plan') return;
    const reviewed = plan('likely', 'E:\\', ['A.jpg', 'B.jpg', 'C.jpg']);
    for (const item of reviewed.items.slice(1)) item.status = 'likely_duplicate';
    return { ...reviewed, likely_duplicate_count: 2 };
  });
  await openCard(page);
  const include = page.getByRole('checkbox', { name: /仍然导入疑似重复项/ });
  const excluded = page.getByRole('checkbox', { name: /B\.jpg/ });
  await include.check();
  await excluded.uncheck();
  await include.uncheck();
  await include.check();
  await expect(excluded).not.toBeChecked();
  await expect(page.getByRole('checkbox', { name: /C\.jpg/ })).toBeChecked();
  await run(page).click();
  await expect(page.getByText(/到达提交边界/)).toBeVisible();
  expect(calls.find((call) => call.command === 'import.execute')?.params).toMatchObject({
    include_likely_duplicates: true,
    selected_sources: ['E:\\A.jpg', 'E:\\C.jpg'],
  });
});

test('results and history distinguish likely matches from verified backups', async ({ page }) => {
  await withBackup(page);
  const receipt = {
    id: 'job', plan_id: 'plan', source: 'E:\\', destination: 'Photos',
    started_at: '2026-10-01T10:00:00Z', status: 'completed', total: 2, copied: 1,
    duplicates: 1, failed: 0, backup_destination: 'F:\\Copies', backup_copied: 1, backup_failed: 0,
    items: [
      { source: 'E:\\A.jpg', destination: 'A.jpg', status: 'copied', size: 10 },
      { source: 'E:\\B.jpg', destination: 'B.jpg', status: 'likely_duplicate', size: 10 },
    ],
  };
  await fixture(page, (call) => {
    if (call.command === 'import.history') return [{ ...receipt, id: 'previous' }];
    if (call.command === 'import.execute') return receipt;
    if (call.command !== 'import.plan') return;
    const reviewed = plan('plan', 'E:\\', ['A.jpg', 'B.jpg']);
    reviewed.items[1].status = 'likely_duplicate';
    return { ...reviewed, likely_duplicate_count: 1, backup_destination: 'F:\\Copies' };
  });
  await openCard(page);
  await run(page).click();
  await expect(page.getByRole('heading', { name: '导入结束，有疑似重复项待核对' })).toBeVisible();
  await expect(page.getByText(/本次未复制到主库或副盘/)).toBeVisible();
  await expect(page.getByText(/副盘仅处理了 1 项/)).toBeVisible();
  await expect(page.getByRole('button', { name: '重新扫描此来源' })).toBeEnabled();
  await page.getByRole('button', { name: '历史', exact: true }).click();
  const history = page.locator('.import-history-item');
  await history.locator('summary').click();
  await expect(history).toContainText('疑似重复 1 项');
  await expect(history).toContainText('副盘仅处理了 1 项');
  await expect(page.getByText(/副盘已核验|跳过 1 个已有文件/)).toHaveCount(0);
});
