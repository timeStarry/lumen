import { expect, test, type Page } from '@playwright/test';
import { fixture } from './manager-fixture';
import { pregenerateResult } from './pregenerate-fixture';

async function startManually(page: Page) {
  await page.getByRole('button', { name: '本地摄影 更多操作' }).click();
  await page.getByRole('menuitem', { name: '预生成缩略图' }).click();
}

test('manual generation still works with automatic rendering off and cancels the correct job', async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem('nebulume.pregenerate-previews', 'false'));
  let stop!: () => void;
  const stopped = new Promise<void>((resolve) => (stop = resolve));
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === '$native/pregenerate_previews') {
      await stopped;
      return pregenerateResult(params, {
        status: 'cancelled',
        cancelled: true,
        total: 8,
        processed: 3,
        cached: 2,
      });
    }
    if (command === '$native/cancel_pregeneration') {
      stop();
      return true;
    }
  });
  await startManually(page);
  const pill = page.getByRole('button', { name: /后台任务：生成缩略图 · 本地摄影/ });
  await pill.click();
  const dialog = page.getByRole('dialog', { name: '后台任务列表' });
  const cancelButton = dialog.getByRole('button', { name: '停止生成缩略图 · 本地摄影' });
  await cancelButton.focus();
  await expect
    .poll(() => calls.some((call) => call.command === '$native/pregenerate_previews'))
    .toBe(true);
  const start = calls.find((call) => call.command === '$native/pregenerate_previews')!;
  await page.evaluate(
    (payload) => {
      const bridge = window as unknown as {
        __emitTauriEvent: (event: string, value: unknown) => void;
      };
      bridge.__emitTauriEvent('pregenerate-progress', payload);
    },
    pregenerateResult(start.params, { status: 'running', total: 8, processed: 2, cached: 1 }),
  );
  await expect(dialog.getByText('新生成 1 张 · 已有缓存 1 张')).toBeVisible();
  await expect(cancelButton).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(dialog.getByText('已取消（3 / 8） · 新生成 1 张 · 已有缓存 2 张')).toBeVisible();
  await expect(dialog.getByRole('progressbar')).toHaveCount(0);
  await expect(page.getByRole('button', { name: '后台任务已取消' })).toBeVisible();
  const cancel = calls.find((call) => call.command === '$native/cancel_pregeneration')!;
  expect(start.params.jobId).toMatch(/^[0-9a-f-]{36}$/);
  expect(cancel.params).toEqual({ jobId: start.params.jobId });
});

test('the task list retains partial failure counts without any progress event', async ({
  page,
}) => {
  await fixture(page, ({ command, params }) => {
    if (command === '$native/pregenerate_previews') {
      return pregenerateResult(params, {
        status: 'failed',
        total: 7,
        processed: 7,
        rendered: 3,
        cached: 2,
        failed: 1,
        skipped: 1,
      });
    }
  });
  await startManually(page);
  await page.getByRole('button', { name: '后台任务：1 项任务失败' }).click();
  await expect(page.getByText('新生成 3 张 · 已有缓存 2 张 · 失败 1 张 · 跳过 1 张')).toBeVisible();
  await page.getByRole('button', { name: '移除 生成缩略图 · 本地摄影' }).click();
  await expect(page.getByRole('dialog', { name: '后台任务列表' })).toHaveCount(0);
});
