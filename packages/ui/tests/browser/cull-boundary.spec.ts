import { expect, test, type Page } from '@playwright/test';
import { fixture } from './viewer-fixture';

test('a pending frame skipped with the arrow keys does not count as seen', async ({ page }) => {
  await fixture(page);
  let unblock!: () => void;
  const gate = new Promise<void>((done) => {
    unblock = done;
  });
  let pending = false;
  await page.route('http://neb.localhost/**', async (route) => {
    if (decodeURIComponent(route.request().url()).includes('photo-2')) {
      pending = true;
      await gate;
    }
    await route.fallback();
  });
  const seen = dock(page).locator('.cull-bar-seen');
  try {
    await page.goto('/?viewer=1');
    await expect(seen).toHaveText('已看 1 / 3');
    await page.keyboard.press('ArrowRight');
    await expect(page.getByLabel('第 2 张，共 3 张')).toBeVisible();
    await expect.poll(() => pending).toBe(true);
    await expect(seen).toHaveText('已看 1 / 3');
    await page.keyboard.press('ArrowRight');
    await expect(page.getByLabel('第 3 张，共 3 张')).toBeVisible();
    await expect(seen).toHaveText('已看 2 / 3');
  } finally {
    unblock();
  }
  await page.keyboard.press('ArrowLeft');
  await expect(seen).toHaveText('已看 3 / 3');
  await page.keyboard.press('ArrowRight');
  await expect(seen).toHaveText('已看 3 / 3');
});

const dock = (page: Page) => page.getByRole('complementary', { name: '选片面板' });
const review = (page: Page) => page.getByRole('region', { name: '完成选片' });

async function manualScope(page: Page, ids: string[]) {
  await page.route('**/__culling_rpc', async (route) => {
    if (route.request().postDataJSON().command !== '$native/viewer_context')
      return route.fallback();
    await route.fulfill({
      json: { result: { asset_id: ids[0], asset_ids: ids, mode: 'cull', queue: null } },
    });
  });
}

test('resuming unmarked photos limits the final review to this pass and describes the export', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  assets.get('photo-1')!.flag = 'pick';
  assets.get('photo-3')!.rating = 3;
  await page.route('**/__culling_rpc', async (route) => {
    const { command } = route.request().postDataJSON();
    if (command === '$native/viewer_context') {
      const queue = {
        library_id: 'library-local',
        options: { import_batch_id: 'batch-1', review_state: 'unmarked' },
      };
      return route.fulfill({
        json: { result: { asset_id: 'photo-2', asset_ids: ['photo-2'], mode: 'cull', queue } },
      });
    }
    if (command === 'asset.ids')
      return route.fulfill({ json: { result: { ids: ['photo-2'], total: 1 } } });
    await route.fallback();
  });
  await page.goto('/?viewer=1');
  await expect(dock(page)).toContainText('已看 1 / 1');
  await page.keyboard.press('p');
  await expect(dock(page).locator('.count-pick')).toHaveText('1 留用');
  await dock(page).getByRole('button', { name: '完成选片' }).click();
  await expect(review(page)).toContainText('本次导入 · 本轮 1 张 · 开始时为“未标记”');
  await expect(review(page)).toContainText('仅导出本轮留用的照片');
  await expect(review(page)).toContainText('留用 1 张');
  await expect(review(page).locator('[data-asset-id]')).toHaveAttribute('data-asset-id', 'photo-2');
  const pages = calls.filter((c) => c.command === 'asset.cull_marks');
  expect(pages.length).toBeGreaterThan(0);
  for (const { params } of pages) expect(params.ids).toEqual(['photo-2']);
});

test('an early mark explains the loading state and cannot apply to a different seed', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route('**/__culling_rpc', async (route) => {
    if (route.request().postDataJSON().command === 'asset.ids') await pending;
    await route.fallback();
  });
  try {
    await page.goto('/?viewer=1');
    await expect(page.locator('.cull-status')).toContainText('队列载入中');
    await expect(dock(page).getByRole('button', { name: '完成选片' })).toBeDisabled();
    await page.keyboard.press('4');
    await expect(page.getByTestId('hud')).toHaveText(/正在载入选片范围，请稍后再标记/);
    assets.get('photo-1')!.flag = 'reject';
  } finally {
    release();
  }
  await expect(page.locator('.cull-status')).toContainText('1 / 2');
  await expect(dock(page)).toContainText('已看 1 / 2');
  expect(calls.some((c) => c.command === 'asset.mark_batch')).toBe(false);
  await page.keyboard.press('4');
  await expect.poll(() => assets.get('photo-2')!.rating).toBe(4);
  expect(assets.get('photo-1')!.rating).toBe(0);
});

test('the opening seed is not added back when the filter changed before the snapshot', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  assets.get('photo-1')!.flag = 'reject';
  await page.goto('/?viewer=1');
  await expect(dock(page)).toContainText('已看 1 / 2');
  await expect(dock(page).locator('.count-reject')).toHaveText('0 淘汰');
  await expect(page.locator('.cull-status')).toContainText('1 / 2');
  await dock(page).getByRole('button', { name: '完成选片' }).click();
  await expect(review(page)).toContainText('淘汰 0 张');
  const pages = calls.filter((call) => call.command === 'asset.cull_marks');
  expect(pages.length).toBeGreaterThanOrEqual(2);
  for (const { params } of pages) expect(params.ids).toEqual(['photo-2', 'photo-3']);
});

test('an exhausted filter cannot revive the rejected seed or accept a shortcut', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  for (const asset of assets.values()) asset.flag = 'reject';
  await page.goto('/?viewer=1');
  await expect(page.getByText(/当前选片范围已没有照片/).first()).toBeVisible();
  await expect(dock(page)).toHaveCount(0);
  await page.keyboard.press('p');
  await page.keyboard.press('Control+Delete');
  await expect(page.locator('.filmstrip-item')).toHaveCount(0);
  expect(
    calls.some(({ command }) =>
      ['asset.flag', 'asset.mark_batch', 'asset.cull_marks', 'asset.trash'].includes(command),
    ),
  ).toBe(false);
});

test('a manual selection never expands to a library and a changed flag revokes the pending confirmation', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  assets.get('photo-2')!.flag = 'reject';
  assets.get('photo-3')!.flag = 'reject';
  await manualScope(page, ['photo-1', 'photo-3']);
  await page.goto('/?viewer=1');
  await expect(dock(page).locator('.count-reject')).toHaveText('1 淘汰');
  await dock(page).getByRole('button', { name: '完成选片' }).click();
  await review(page).getByRole('button', { name: '移到废纸篓…' }).click();
  const authorize = review(page).getByRole('button', { name: '确认移走 1 个文件' });
  await expect(authorize).toBeVisible();
  assets.get('photo-1')!.flag = 'reject';
  assets.get('photo-3')!.flag = 'none';
  await page.evaluate(() => {
    const updates = new BroadcastChannel('lumen.catalog.flags');
    updates.postMessage([
      { id: 'photo-1', flag: 'reject' },
      { id: 'photo-3', flag: 'none' },
    ]);
    updates.close();
  });
  await expect(review(page).locator('.thumbnail[data-asset-id="photo-1"]')).toHaveCount(1);
  await expect(review(page).locator('.thumbnail[data-asset-id="photo-3"]')).toHaveCount(0);
  await expect(authorize).toHaveCount(0);
  await expect(review(page).getByRole('button', { name: '移到废纸篓…' })).toBeVisible();
  expect(
    calls.some(({ command }) => ['asset.ids', 'asset.list', 'asset.trash'].includes(command)),
  ).toBe(false);
});

test('finish waits for a pending flag and ignores a late review after returning to culling', async ({
  page,
}) => {
  let release!: () => void;
  const pending = new Promise<void>((done) => {
    release = done;
  });
  const { calls } = await fixture(page, { beforeMark: () => pending });
  await manualScope(page, ['photo-1', 'photo-2']);
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  let respond!: () => void;
  const held = new Promise<void>((done) => {
    respond = done;
  });
  let captured = false;
  await page.route('**/__culling_rpc', async (route) => {
    const { command, params } = route.request().postDataJSON();
    if (command === 'asset.cull_marks' && params.include_items) {
      captured = true;
      await held;
    }
    await route.fallback();
  });
  await page.goto('/?viewer=1');
  await expect(dock(page).locator('.count-pick')).toHaveText('0 留用');
  await page.keyboard.press('p');
  await expect(dock(page).locator('.count-pick')).toHaveText('1 留用');
  await dock(page).getByRole('button', { name: '完成选片' }).click();
  await expect(review(page).getByRole('status')).toBeVisible();
  expect(captured).toBe(false);
  await expect(review(page).getByRole('button', { name: /导出|废纸篓/ })).toHaveCount(0);
  release();
  await expect.poll(() => captured).toBe(true);
  await page.keyboard.press('Escape');
  await expect(dock(page).locator('.count-pick')).toHaveText('1 留用');
  respond();
  await expect
    .poll(() =>
      calls.some(({ command, params }) => command === 'asset.cull_marks' && params.include_items),
    )
    .toBe(true);
  await expect(review(page)).toHaveCount(0);
  await expect(dock(page).locator('.count-pick')).toHaveText('1 留用');
});
