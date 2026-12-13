import { test, expect } from '@playwright/test';
import { selectChoice } from './fixtures';
import { fixture, nav, local } from './manager-fixture';
import { plan } from './import-fixture';

const completed = {
  id: 'earlier',
  plan_id: 'old',
  source: 'E:\\',
  destination: local.root,
  status: 'completed',
  started_at: '2026-12-03T12:00:00Z',
  total: 3,
  copied: 1,
  duplicates: 2,
  failed: 0,
  items: [],
  originals_retained: true,
  receipt_counts: { total: 3, copied: 1, duplicate: 2, likely_duplicate: 0, failed: 0 },
};

test('ten thousand failed receipts stay collapsed and only page visible details on demand', async ({
  page,
}) => {
  const total = 10_000;
  const calls = await fixture(page, (call) => {
    if (call.command !== 'import.history') return;
    return [
      {
        ...completed,
        status: 'failed',
        total,
        copied: 0,
        failed: total,
        duplicates: 0,
        receipt_counts: { total, failed: total, copied: 0, duplicate: 0, likely_duplicate: 0 },
        items: Array.from({ length: total }, (_, i) => ({
          status: 'failed',
          source: 'file-' + i + '.NEF',
          error: '写入失败',
        })),
      },
    ];
  });
  await nav(page, '导入').click();
  await page.getByRole('button', { name: '历史', exact: true }).click();
  const job = page.locator('.import-history-item');
  const entries = job.locator('.history-failure');
  await expect(job.locator('summary')).toContainText('失败 10000 项');
  await expect(entries).toHaveCount(0);
  await job.locator('summary').click();
  await expect(entries).toHaveCount(20);
  await expect(entries.first()).toContainText('file-0.NEF');
  await job.getByRole('button', { name: '下一页' }).click();
  await expect(entries.first()).toContainText('file-20.NEF');
  await expect(entries).toHaveCount(20);
  await job.getByRole('button', { name: '上一页' }).click();
  await expect(entries.first()).toContainText('file-0.NEF');
  await job.locator('summary').click();
  await expect(entries).toHaveCount(0);
  expect(calls.filter((call) => call.command === 'import.history')).toHaveLength(1);
});

test('UNC content checks, history and background navigation are independent', async ({ page }) => {
  let finish!: () => void;
  const blocked = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const share = '\\\\server\\Photos';
  let reads = 0;
  const calls = await fixture(page, async (call) => {
    if (call.command === 'library.list') return [{ ...local, root: share }];
    if (call.command === 'import.plan') {
      await blocked;
      return { ...plan('first', 'E:\\'), destination: share };
    }
    if (call.command === 'import.plan.status')
      return {
        scan_id: call.params.scan_id,
        status: 'running',
        progress: {
          stage: 'verify',
          source_files: 166,
          source_bytes: 3_000_000_000,
          total: 166,
          done: 83,
          current_file: 'frame.NEF',
          targets_done: 85,
          targets_total: 180,
        },
      };
    if (call.command === 'import.history') {
      if (++reads === 1) throw new Error('暂时读不到收据');
      return [completed];
    }
  });
  try {
    await nav(page, '导入').click();
    await selectChoice(page.getByLabel('目标图片库'), local.id);
    await expect(page.getByText(/网络图库读取大文件可能较慢/)).toBeVisible();
    await page.getByRole('button', { name: /CAMERA CARD/ }).click();
    const state = page.getByRole('region', { name: '扫描进度' });
    await expect(state).toContainText('来源文件 83 / 166');
    await expect(state).toContainText('已核对图库候选 85 / 180');
    await expect(state.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '50');
    await expect(state).toContainText('可以离开此页');
    await page.getByRole('button', { name: '历史', exact: true }).click();
    const drawer = page.getByRole('dialog', { name: '导入历史' });
    await expect(drawer).toContainText('暂时读不到收据');
    await drawer.getByRole('button', { name: '重试读取' }).click();
    await drawer.locator('summary').click();
    await expect(drawer).toContainText('重复跳过 2 项');
    await expect(drawer).not.toContainText('不完整');
    await expect(drawer).not.toContainText('暂时读不到收据');
    expect(calls.filter((c) => c.command === 'import.history').every((c) => c.params.summary)).toBe(
      true,
    );
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: '返回图片库' }).click();
    await expect(nav(page, '导入')).toHaveAttribute('data-tooltip', /83 \/ 166/);
    finish();
    await page.getByRole('button', { name: '查看导入' }).click();
    await expect(page.locator('.import-item-name').first()).toBeVisible();
    expect(calls.filter((c) => c.command === 'import.plan')).toHaveLength(1);
    expect(calls.some((c) => ['import.execute', 'import.plan.cancel'].includes(c.command))).toBe(
      false,
    );
  } finally {
    finish();
  }
});

test('an earlier batch in another library does not retarget or restart a live card review', async ({
  page,
}) => {
  const archive = { ...local, id: 'archive', name: '去年的照片', root: 'D:\\Archive' };
  const batch = { ...completed, library_id: archive.id, destination: archive.root, asset_count: 1 };
  let finish!: () => void;
  const pending = new Promise<void>((done) => {
    finish = done;
  });
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'library.list') return [local, archive];
    if (command === 'import.batches') return params.library_id === archive.id ? [batch] : [];
    if (command === 'import.history') return [{ ...batch, batch }];
    if (command === 'import.plan') {
      await pending;
      return plan('current', 'E:\\', ['new.JPG', 'next.JPG']);
    }
    if (command === 'import.plan.status')
      return {
        scan_id: params.scan_id,
        status: 'running',
        progress: {
          stage: 'verify',
          source_files: 2,
          source_bytes: 20,
          total: 2,
          done: 1,
          current_file: 'new.JPG',
          targets_done: 1,
          targets_total: 2,
        },
      };
    if (command === 'asset.stats')
      return {
        photos: 1,
        files: 1,
        bytes: 12000,
        unprocessed: 1,
        picks: 0,
        rejects: 0,
        rated: 0,
        days: [],
        undated: 1,
        cameras: [],
        lenses: [],
        focal: [],
        iso: [],
      };
  });
  try {
    await nav(page, '导入').click();
    const target = page.getByLabel('目标图片库', { exact: true });
    await selectChoice(target, local.id);
    await page.getByRole('button', { name: /CAMERA CARD/ }).click();
    const state = page.getByRole('region', { name: '扫描进度' });
    await expect(state).toContainText('来源文件 1 / 2');
    await page.getByRole('button', { name: '历史', exact: true }).click();
    const history = page.getByRole('dialog', { name: '导入历史' });
    await history.locator('summary').click();
    await history.getByRole('button', { name: '查看本次导入' }).click();
    await expect(page.getByRole('region', { name: '图片库概览' })).toContainText('1 张未标记');
    expect(calls.filter((c) => c.command === 'asset.stats').at(-1)?.params).toMatchObject({
      library_id: archive.id,
      import_batch_id: batch.id,
    });
    await expect(nav(page, '导入')).toHaveAttribute('data-tooltip', /1 \/ 2/);
    await nav(page, '导入').click();
    await expect(state).toContainText('来源文件 1 / 2');
    await expect(target).toHaveAttribute('data-value', local.id);
    finish();
    await expect(
      page.locator('.import-item-name').filter({ hasText: 'new.JPG' }).first(),
    ).toBeVisible();
    await expect(target).toHaveAttribute('data-value', local.id);
    const scans = calls.filter((c) => c.command === 'import.plan');
    expect(scans).toHaveLength(1);
    expect(scans[0].params.destination).toBe(local.root);
    expect(calls.some((c) => ['import.execute', 'import.plan.cancel'].includes(c.command))).toBe(
      false,
    );
  } finally {
    finish();
  }
});
