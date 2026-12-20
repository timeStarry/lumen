import { expect, test } from '@playwright/test';
import { fixture, photo } from './manager-fixture';

for (const mode of ['auto', 'manual']) {
  test(`${mode} scan refreshes the open grid when only an external deletion is reported`, async ({
    page,
  }) => {
    let finish!: () => void;
    const scan = new Promise<void>((resolve) => (finish = resolve));
    const files = [
      photo,
      { ...photo, id: 'photo-b', filename: 'Hill.png', path: 'D:\\Photos\\Hill.png' },
    ];
    const calls = await fixture(page, async ({ command }) => {
      if (command === 'asset.list')
        return { items: files, total: files.length, file_total: files.length };
      if (command === 'library.scan_quick' && mode === 'manual')
        return { indexed: 0, skipped: 2, errors: [] };
      if (command === (mode === 'auto' ? 'library.scan_quick' : 'library.scan')) {
        await scan;
        files.shift();
        return { indexed: 0, moved: 0, skipped: 1, missing: 1, errors: [] };
      }
    });
    await page.getByRole('button', { name: '打开图片库 本地摄影' }).click();
    const tiles = page.locator('.photo-grid .thumbnail');
    await expect(tiles).toHaveCount(2);
    if (mode === 'manual') await page.getByRole('button', { name: '扫描更新' }).click();
    finish();
    await expect(page.locator('.nl-toast').filter({ hasText: '1 个原文件缺失' })).toBeVisible();
    await expect(tiles).toHaveCount(1);
    await expect(tiles).toHaveAccessibleName(/Hill.png/);
    expect(calls.some((call) => call.command === '$native/pregenerate_previews')).toBe(false);
  });
}
