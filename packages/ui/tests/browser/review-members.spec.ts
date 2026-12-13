import { expect, test } from '@playwright/test';
import { fixture } from './viewer-fixture';

test('review counts a paired RAW even when the JPEG is shown, and submits exactly these two files', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  const first = assets.get('photo-1')!;
  Object.assign(first, {
    filename: 'Pair.jpg',
    extension: 'jpg',
    size: 1_200_000,
    variants: [
      { id: 'raw-1', filename: 'Pair.nef', kind: 'raw', extension: 'nef', size: 23_400_000 },
      { id: first.id, filename: 'Pair.jpg', kind: 'raster', extension: 'jpg', size: 1_200_000 },
    ],
  });
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  await page.goto('/?viewer=1');
  const panel = page.getByRole('complementary', { name: '选片面板' });
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('x');
  await expect.poll(() => first.flag).toBe('reject');
  await panel.getByRole('button', { name: '完成选片' }).click();
  const review = page.getByRole('region', { name: '完成选片' });
  await expect(review).toContainText('淘汰 1 张');
  await expect(review).toContainText('2 个文件，24.6 MB');
  await expect(review).toContainText('配对的 RAW 与 JPEG 一起移动');
  await review.getByRole('button', { name: '移到废纸篓…' }).click();
  await review.getByRole('button', { name: '确认移走 2 个文件' }).click();
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.trash')?.params)
    .toEqual({
      ids: ['photo-1'],
      expected_flag: 'reject',
      expected_members: { 'photo-1': ['photo-1', 'raw-1'] },
    });
});

test('the ordinary viewer shortcut sends only the visible, available pair and no flag requirement', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  const first = assets.get('photo-1')!;
  Object.assign(first, {
    filename: 'Pair.jpg',
    extension: 'jpg',
    variants: [
      { id: 'raw-1', filename: 'Pair.nef', kind: 'raw', extension: 'nef' },
      { id: first.id, filename: 'Pair.jpg', kind: 'raster', extension: 'jpg' },
    ],
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('ControlOrMeta+Backspace');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.trash')?.params)
    .toEqual({
      ids: ['photo-1'],
      expected_members: { 'photo-1': ['photo-1', 'raw-1'] },
    });
});
