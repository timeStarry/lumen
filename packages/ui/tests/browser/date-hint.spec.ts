import { expect, test } from '@playwright/test';
import { fixture } from './manager-fixture';

test('empty date fields explain the range and preserve the native calendar and keyboard', async ({
  page,
}) => {
  const calls = await fixture(page);
  const start = page.getByLabel('拍摄日期起');
  const hint = page.locator('.nl-date-hint').filter({ hasText: '起始日期' });
  await expect(start).toHaveAttribute('type', 'date');
  await expect(hint).toBeVisible();
  await expect(page.locator('.nl-date-hint').filter({ hasText: '结束日期' })).toBeVisible();
  await start.focus();
  await expect(hint).not.toBeVisible();
  await start.fill('2026-10-15');
  await start.press('Tab');
  await expect(start).toHaveValue('2026-10-15');
  await expect(hint).toHaveCount(0);
  await expect
    .poll(() => calls.filter((row) => row.command === 'asset.list').at(-1)?.params)
    .toMatchObject({ captured_from: '2026-10-15' });
  await page
    .getByRole('group', { name: '筛选条件' })
    .getByRole('button', { name: '清除全部' })
    .click();
  await expect(start).toHaveValue('');
  await expect(hint).toBeVisible();
});
