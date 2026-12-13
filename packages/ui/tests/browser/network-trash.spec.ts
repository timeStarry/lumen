import { expect, test } from '@playwright/test';
import { fixture as manager, local, photo } from './manager-fixture';
import { fixture as viewer } from './viewer-fixture';

// The fixtures never open an OS path. One looks like an ordinary local drive
// in the frontend and only the native network_path hint identifies it.
for (const [label, root, mapped] of [
  ['mapped drive', 'Z:\\Shoot', true],
  ['verbatim UNC', '\\\\?\\UNC\\example.invalid\\Shoot', false],
] as const) {
  test(
    label + ' cannot be optimistically trashed through grid shortcuts or menu',
    async ({ page }) => {
      await page.addInitScript((id) => localStorage.setItem('nebulume.last-library', id), local.id);
      const item = { ...photo, network_path: mapped, path: root + '\\Mountain.png' };
      const calls = await manager(page, ({ command }) => {
        if (command === 'library.list') return [{ ...local, root, network_path: mapped }];
        if (command === 'asset.list') return { items: [item], total: 1 };
        if (command === 'asset.get') return item;
      });
      const tile = page.locator('.thumbnail').first();
      await tile.click({ button: 'right' });
      await expect(page.getByRole('menu')).toBeVisible();
      await expect(page.getByRole('menuitem', { name: /移到废纸篓/ })).toHaveCount(0);
      await page.keyboard.press('Escape');
      await tile.click();
      await page.keyboard.press('Control+Delete');
      await expect(page.getByText(/网络位置的照片不能移到本机废纸篓/).first()).toBeVisible();
      await expect(tile).toBeVisible();
      expect(calls.some(({ command }) => command === 'asset.trash')).toBe(false);
    },
  );

  test(
    label + ' leaves rejected files in place in the standalone viewer and final review',
    async ({ page }) => {
      const { assets, calls } = await viewer(page);
      Object.assign(assets.get('photo-1')!, { path: root + '\\Frame-1.png', network_path: mapped });
      await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
      await page.goto('/?viewer=1');
      const panel = page.getByRole('complementary', { name: '选片面板' });
      await expect(panel).toContainText('已看 1 / 3');
      await page.keyboard.press('Control+Delete');
      await expect(page.getByText(/网络位置的照片不能移到本机废纸篓/).first()).toBeVisible();
      await page.keyboard.press('x');
      await expect.poll(() => assets.get('photo-1')?.flag).toBe('reject');
      await panel.getByRole('button', { name: '完成选片' }).click();
      const review = page.getByRole('region', { name: '完成选片' });
      await expect(review).toContainText('淘汰 1 张');
      await expect(review).toContainText('原片留在网络位置');
      await expect(review.getByRole('button', { name: /移到废纸篓/ })).toHaveCount(0);
      expect(calls.some(({ command }) => command === 'asset.trash')).toBe(false);
    },
  );
}
