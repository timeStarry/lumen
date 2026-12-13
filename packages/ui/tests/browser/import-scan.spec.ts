import { test, expect, type Page } from '@playwright/test';
import { fixture, local, nav } from './manager-fixture';
import { openCard, plan, run, scan } from './import-fixture';

const queue = (page: Page) => page.getByRole('button', { name: '扫描后导入新文件' });
const stop = (page: Page) => page.getByRole('button', { name: '停止扫描' });
const state = (page: Page) => page.getByRole('region', { name: '扫描进度' });

function gate() {
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { pending, release };
}

const files = ['snow.NEF', 'snow.JPG', 'snow.xmp', 'old.JPG'];
function progress(id: unknown) {
  return {
    status: 'running',
    scan_id: id,
    progress: {
      stage: 'dates',
      source_files: 800,
      source_bytes: 16000000000,
      done: 200,
      total: 800,
      current_file: 'newest.NEF',
      sample_files: files,
      formats: { jpeg: { count: 400, bytes: 4000000000 }, nef: { count: 400, bytes: 12000000000 } },
    },
  };
}

function clean() {
  const p = plan('first', 'E:\\', files);
  p.items[3].status = 'duplicate';
  return { ...p, duplicate_count: 1, deduplicate: true };
}

test('a card reports the real scan stage before the plan and can import once while browsing', async ({
  page,
}) => {
  const read = gate();
  const copy = gate();
  let indexing = false;
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'import.plan') {
      await read.pending;
      return clean();
    }
    if (command === 'import.plan.status') return progress(params.scan_id);
    if (command === 'import.execute') {
      await copy.pending;
      return {
        id: 'done',
        plan_id: 'first',
        status: 'completed',
        copied: 3,
        failed: 0,
        duplicates: 1,
        items: [],
        originals_retained: true,
        indexing: { errors: [] },
      };
    }
    if (command === 'import.status')
      return {
        active: true,
        plan_id: 'first',
        progress: {
          plan_id: 'first',
          status: indexing ? 'completed' : 'running',
          current_file: 'snow.NEF',
          total_items: 4,
          done_items: indexing ? 4 : 0,
          processed_bytes: indexing ? 40 : 0,
          total_bytes: 40,
          copied_bytes: indexing ? 30 : 0,
          staged: indexing ? undefined : { written_bytes: 5, total_bytes: 10 },
        },
        indexing: indexing ? { done: 1, total: 3 } : null,
      };
  });
  try {
    await openCard(page);
    await expect(state(page)).toContainText('已发现 800 个文件');
    await expect(state(page).getByRole('progressbar')).toHaveAttribute('aria-valuenow', '25');
    await expect(state(page)).toContainText('newest.NEF');
    const groups = state(page).getByRole('listitem');
    await expect(groups).toHaveCount(2);
    await expect(groups.first()).toContainText(/JPEG\s*400 个/);
    await expect(groups.last()).toContainText(/NEF\s*400 个/);
    await expect(page.locator('.card-identity')).toHaveCount(0);
    const scanId = calls.find((c) => c.command === 'import.plan')!.params.scan_id;
    expect(scanId).toMatch(/^[a-f0-9]{32}$/);
    expect(calls.find((c) => c.command === 'import.plan.status')!.params.scan_id).toBe(scanId);
    expect(calls.some((c) => c.command === 'import.history')).toBe(false);
    await queue(page).click();
    await expect(page.getByRole('button', { name: '取消自动导入' })).toBeVisible();
    expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
    await nav(page, '图片库').click();
    await expect(state(page)).toBeHidden();
    await expect(nav(page, '导入')).toHaveAttribute('data-tooltip', /已发现 800 项/);
    read.release();
    await expect.poll(() => calls.filter((c) => c.command === 'import.execute').length).toBe(1);
    expect(calls.find((c) => c.command === 'import.execute')!.params).toEqual({
      plan_id: 'first',
      library_id: local.id,
    });
    await nav(page, '导入').click();
    await expect(page.getByRole('button', { name: '取消导入' })).toBeVisible();
    const transfer = page.getByRole('region', { name: '导入进度详情' });
    await expect(transfer).toContainText('本文件');
    await expect(transfer.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '13');
    indexing = true;
    await expect(transfer).toContainText('正在更新图库 · 1 / 3 项');
    await expect(transfer.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '33');
    await expect(page.getByRole('button', { name: '取消导入' })).toHaveCount(0);
    await expect(page.getByRole('switch', { name: '包含视频文件' })).toHaveCount(0);
    await page.getByRole('button', { name: '返回图片库' }).click();
    await expect(transfer).toBeHidden();
    copy.release();
    await page.getByRole('button', { name: '查看导入' }).click();
    await expect(page.getByText(/已导入 3 个文件到/)).toBeVisible();
    expect(calls.filter((c) => c.command === 'import.execute')).toHaveLength(1);
  } finally {
    read.release();
    copy.release();
  }
});

test('stop invalidates queued intent and old progress even if the backend finishes late', async ({
  page,
}) => {
  const old = gate();
  const polls = gate();
  let scans = 0;
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'import.plan') {
      if (++scans > 1) return plan('second', 'E:\\', ['now.jpg']);
      await old.pending;
      return clean();
    }
    if (command === 'import.plan.status') {
      await polls.pending;
      return progress(params.scan_id);
    }
    if (command === 'import.plan.cancel') return { scan_id: params.scan_id, status: 'stopping' };
  });
  try {
    await openCard(page);
    await expect(queue(page)).toBeEnabled();
    await page.keyboard.press('Control+Enter');
    await expect(page.getByRole('button', { name: '取消自动导入' })).toBeVisible();
    await expect.poll(() => calls.filter((c) => c.command === 'import.plan.status').length).toBe(1);
    await stop(page).click();
    await expect(state(page)).toHaveCount(0);
    await expect(scan(page)).toBeEnabled();
    const id = calls.find((c) => c.command === 'import.plan')!.params.scan_id;
    await expect
      .poll(() => calls.filter((c) => c.command === 'import.plan.cancel').map((c) => c.params))
      .toEqual([{ scan_id: id }]);
    await scan(page).click();
    await expect(page.locator('.import-item-name')).toHaveText('now.jpg');
    old.release();
    polls.release();
    await page.waitForLoadState('networkidle');
    await expect(page.locator('.import-item-name')).toHaveText('now.jpg');
    expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
    expect(calls.filter((c) => c.command === 'import.plan').at(-1)!.params.scan_id).not.toBe(id);
  } finally {
    old.release();
    polls.release();
  }
});

test('changing options disarms the previous request, cancels its I/O and never widens intent', async ({
  page,
}) => {
  const read = gate();
  let scans = 0;
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'import.plan.status') return progress(params.scan_id);
    if (command === 'import.plan.cancel') return { status: 'stopping' };
    if (command !== 'import.plan') return;
    if (++scans === 1) {
      await read.pending;
      return clean();
    }
    return plan('second', 'E:\\', ['changed.jpg']);
  });
  try {
    await openCard(page);
    await queue(page).click();
    await page.getByRole('switch', { name: '包含视频文件' }).click();
    await expect(page.locator('.import-item-name')).toHaveText('changed.jpg');
    read.release();
    await page.waitForLoadState('networkidle');
    expect(calls.filter((c) => c.command === 'import.plan.cancel')).toHaveLength(1);
    expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
    await expect(run(page)).toBeEnabled();
    await expect(page.locator('.import-item-name')).toHaveText('changed.jpg');
  } finally {
    read.release();
  }
});

for (const useBackup of [false, true]) {
  test(
    'a saved UNC ' + (useBackup ? 'backup' : 'library') + ' needs a scan action',
    async ({ page }) => {
      const share = '\\\\nas\\photos';
      await page.addInitScript(
        ({ id, share, useBackup }) =>
          localStorage.setItem(
            'nebulume.import.prefs',
            JSON.stringify({ targetId: id, backupEnabled: useBackup, backupPath: share }),
          ),
        { id: local.id, share, useBackup },
      );
      const calls = await fixture(page, ({ command }) => {
        if (command === 'library.list') return [useBackup ? local : { ...local, root: share }];
        if (command === 'import.plan') return clean();
      });
      await openCard(page);
      await expect(
        page.getByText(useBackup ? /将核对目标图片库和网络备份目录/ : /扫描将核对网络目标/),
      ).toBeVisible();
      expect(calls.some((c) => c.command === 'import.plan')).toBe(false);
      await scan(page).click();
      await expect.poll(() => calls.filter((c) => c.command === 'import.plan').length).toBe(1);
      const params = calls.find((c) => c.command === 'import.plan')!.params;
      expect(params[useBackup ? 'backup_destination' : 'destination']).toBe(share);
      expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
    },
  );
}

for (const mode of ['warning', 'unqueue', 'unknown'] as const) {
  test('quick import returns to review on ' + mode, async ({ page }) => {
    const read = gate();
    const calls = await fixture(page, async ({ command, params }) => {
      if (command === 'import.plan.status') {
        const response = progress(params.scan_id);
        return { ...response, progress: { ...response.progress, stage: 'source', total: null } };
      }
      if (command !== 'import.plan') return;
      await read.pending;
      const p = clean();
      if (mode === 'unknown') p.items[2].status = 'likely_duplicate';
      return { ...p, warnings: mode === 'warning' ? ['有一个文件无法读取'] : [] };
    });
    try {
      await openCard(page);
      await expect(state(page)).toContainText('已发现 800 个文件');
      await expect(state(page).getByRole('progressbar')).not.toHaveAttribute('aria-valuenow');
      await queue(page).click();
      if (mode === 'unqueue') {
        await page.getByRole('button', { name: '取消自动导入' }).click();
        await expect(queue(page)).toBeEnabled();
      }
      read.release();
      await expect(run(page)).toBeEnabled();
      if (mode !== 'unqueue') await expect(page.getByText(/自动导入已暂停/)).toBeVisible();
      expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
    } finally {
      read.release();
    }
  });
}
