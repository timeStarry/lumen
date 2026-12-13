import { expect, test, type Page } from '@playwright/test';
import { fixture } from './viewer-fixture';

async function openViewer(page: Page) {
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  await page.goto('/?viewer=1');
  const status = page.locator('.cull-status');
  await status.waitFor({ state: 'attached', timeout: 25_000 });
  await expect(status).toContainText('1 / 3');
  return status;
}

test('immediate undo and a later key wait for the first receipt while navigation stays live', async ({
  page,
}) => {
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  const { assets, calls } = await fixture(page, {
    beforeMark: async (params) => {
      if (params.rating === 5) await delayed;
    },
  });
  const status = await openViewer(page);
  const writes = () => calls.filter((call) => call.command === 'asset.mark_batch');
  try {
    await page.keyboard.press('5');
    await expect(status.getByLabel('5 星')).toBeVisible();
    await expect.poll(() => writes().length).toBe(1);
    await page.keyboard.press('Control+z');
    await page.keyboard.press('ArrowRight');
    await expect(status).toContainText('2 / 3');
    await page.keyboard.press('p');
    await expect(status).toContainText('留用');
    expect(writes()).toHaveLength(1);
  } finally {
    release();
  }
  await expect.poll(() => assets.get('photo-2')!.flag).toBe('pick');
  expect(assets.get('photo-1')!.rating).toBe(0);
  expect(writes().map((call) => call.params)).toEqual([
    { ids: ['photo-1'], rating: 5, return_changes: true },
    { ids: ['photo-1'], restore: [{ id: 'photo-1', before: { rating: 0 }, after: { rating: 5 } }] },
    { ids: ['photo-2'], flag: 'pick', return_changes: true },
  ]);
  await expect(status).toContainText('2 / 3');
});

test('culling undo preserves another window’s flags and ordinary undo refuses a rating conflict', async ({
  page,
}) => {
  const { assets } = await fixture(page);
  const photo = assets.get('photo-1')!;
  photo.rating = 1;
  const status = await openViewer(page);
  await page.keyboard.press('5');
  await expect.poll(() => photo.rating).toBe(5);
  photo.flag = 'pick';
  photo.color_label = 'red';
  await page.keyboard.press('Control+z');
  await expect.poll(() => photo.rating).toBe(1);
  await expect(status).toContainText('留用');
  expect(photo.color_label).toBe('red');
  await page.keyboard.press('Shift+C');
  await expect(status).toHaveCount(0);
  await page.keyboard.press('4');
  await expect.poll(() => photo.rating).toBe(4);
  photo.rating = 3;
  await page.keyboard.press('Control+z');
  await expect(page.getByText(/撤销失败.*标记已更新/)).toBeVisible();
  expect(photo.rating).toBe(3);
  photo.rating = 4;
  await page.keyboard.press('Control+z');
  await expect.poll(() => photo.rating).toBe(1);
});

test('a failed ordinary mark leaves the last successful action on top of undo', async ({
  page,
}) => {
  const { assets } = await fixture(page, { failFlag: true });
  const status = await openViewer(page);
  await page.keyboard.press('Shift+C');
  await expect(status).toHaveCount(0);
  await page.keyboard.press('6');
  await expect.poll(() => assets.get('photo-1')!.color_label).toBe('red');
  await page.keyboard.press('x');
  await expect(page.getByText(/标记未保存/)).toBeVisible();
  await page.keyboard.press('Control+z');
  await expect.poll(() => assets.get('photo-1')!.color_label).toBe('none');
  expect(assets.get('photo-1')!.flag).toBe('none');
});

test('the viewer lets a user defer a conflicting undo without changing another photo', async ({ page }) => {
  const { assets } = await fixture(page);
  const first = assets.get('photo-1')!;
  const second = assets.get('photo-2')!;
  const status = await openViewer(page);
  await page.keyboard.press('4');
  await expect.poll(() => first.rating).toBe(4);
  await page.keyboard.press('ArrowRight');
  await expect(status).toContainText('2 / 3');
  await page.keyboard.press('5');
  await expect.poll(() => second.rating).toBe(5);
  second.rating = 2;
  await page.keyboard.press('ControlOrMeta+z');
  const error = page.getByRole('alert').filter({ hasText: '撤销失败' });
  await error.getByRole('button', { name: '暂时跳过' }).click();
  expect(first.rating).toBe(4);
  expect(second.rating).toBe(2);
  await page.keyboard.press('ControlOrMeta+z');
  await expect.poll(() => first.rating).toBe(0);
  expect(second.rating).toBe(2);
  second.rating = 5;
  await page.keyboard.press('ControlOrMeta+z');
  await expect.poll(() => second.rating).toBe(0);
  await expect(error).toHaveCount(0);
});
