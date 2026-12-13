import { expect, test } from '@playwright/test';
import { fixture } from './viewer-fixture';

function gate() {
  let release!: () => void;
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { wait, release };
}

test('review shortcuts leave the current pick alone and only confirmed rejects go to Trash', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  await page.goto('/?viewer=1');
  const panel = page.getByRole('complementary', { name: '选片面板' });
  const status = page.locator('.cull-status');
  await expect(status).toContainText('1 / 3');
  await page.keyboard.press('p');
  await expect.poll(() => assets.get('photo-1')?.flag).toBe('pick');
  await page.keyboard.press('ArrowRight');
  await expect(status).toContainText('2 / 3');
  await page.keyboard.press('x');
  await expect.poll(() => assets.get('photo-2')?.flag).toBe('reject');
  await page.keyboard.press('ArrowLeft');
  await expect(status).toContainText('1 / 3');
  await panel.getByRole('button', { name: '完成选片' }).click();
  const review = page.getByRole('region', { name: '完成选片' });
  await expect(review.getByRole('button', { name: '继续选片' })).toBeFocused();
  await page.keyboard.press('Control+Delete');
  await page.keyboard.press('Meta+Backspace');
  await page.keyboard.press('x');
  await expect(review).toContainText('留用 1 张');
  await expect(review).toContainText('淘汰 1 张');
  const trashIds = () =>
    calls.filter((call) => call.command === 'asset.trash').map((call) => call.params.ids);
  await review.getByRole('button', { name: '移到废纸篓…' }).click();
  expect(trashIds()).toEqual([]);
  await review.getByRole('button', { name: '确认移走 1 个文件' }).click();
  await expect.poll(trashIds).toEqual([['photo-2']]);
  expect(calls.find((call) => call.command === 'asset.trash')?.params).toMatchObject({
    expected_flag: 'reject',
    expected_members: { 'photo-2': ['photo-2'] },
  });
  expect(assets.get('photo-1')?.flag).toBe('pick');
});

test('a stale review retains a new keeper and only offers to restore the moved reject', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  await page.goto('/?viewer=1');
  const panel = page.getByRole('complementary', { name: '选片面板' });
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('x');
  await expect.poll(() => assets.get('photo-1')?.flag).toBe('reject');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('x');
  await expect.poll(() => assets.get('photo-2')?.flag).toBe('reject');
  await page.keyboard.press('ArrowRight');
  await expect(panel).toContainText('2 淘汰');
  await panel.getByRole('button', { name: '完成选片' }).click();
  const review = page.getByRole('region', { name: '完成选片' });
  await review.getByRole('button', { name: '移到废纸篓…' }).click();
  // A CLI edit or an unavailable notification channel leaves the viewer stale.
  assets.get('photo-2')!.flag = 'pick';
  await review.getByRole('button', { name: '确认移走 2 个文件' }).click();
  await expect(page.locator('.viewer-alert.error')).toContainText('淘汰标记已更改');
  await expect(panel).toContainText('1 留用');
  await expect(panel).toContainText('0 淘汰');
  await expect(page.locator('.filmstrip-item')).toHaveCount(2);
  expect(assets.get('photo-2')?.flag).toBe('pick');
  await page.getByRole('button', { name: '撤销' }).click();
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.restore')?.params.ids)
    .toEqual(['photo-1']);
  await expect(page.locator('.filmstrip-item')).toHaveCount(3);
  await expect(panel).toContainText('1 淘汰');
});

test('manager flags update a separate review and invalidate its confirmation without queue scans', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page);
  await page.addInitScript(() => localStorage.setItem('nebulume.cull.auto-advance', 'off'));
  await page.goto('/?viewer=1');
  const panel = page.getByRole('complementary', { name: '选片面板' });
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('x');
  await expect.poll(() => assets.get('photo-1')?.flag).toBe('reject');
  await panel.getByRole('button', { name: '完成选片' }).click();
  const review = page.getByRole('region', { name: '完成选片' });
  const move = review.getByRole('button', { name: '移到废纸篓…' });
  await move.click();
  const countScans = () =>
    calls.filter((call) => ['asset.ids', 'asset.list'].includes(call.command)).length;
  const scans = countScans();
  const manager = await page.context().newPage();
  try {
    await fixture(manager, { sharedAssets: assets });
    await manager.goto('/');
    await manager
      .getByRole('button', { name: /本地摄影/ })
      .first()
      .click();
    await manager
      .getByRole('button', { name: /Frame-1\.png，/ })
      .first()
      .click();
    await manager.keyboard.press('p');
    await expect.poll(() => assets.get('photo-1')?.flag).toBe('pick');
    await page.bringToFront();
    await expect(review).toContainText('留用 1 张');
    await expect(move).toBeDisabled();
    await manager.bringToFront();
    await manager.keyboard.press('Control+z');
    await expect.poll(() => assets.get('photo-1')?.flag).toBe('reject');
    await page.bringToFront();
    await expect(move).toBeEnabled();
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    expect(countScans()).toBe(scans);
    expect(calls.some((call) => call.command === 'asset.trash')).toBe(false);
  } finally {
    await manager.close();
  }
});

test('a cold folder switch keeps the previous frame but cannot delete or edit it', async ({
  page,
}) => {
  const { assets, calls } = await fixture(page, { fromFile: true });
  const opening = gate();
  let waiting = false;
  await page.route('**/__culling_rpc', async (route) => {
    const { command, params } = route.request().postDataJSON();
    if (command === 'file.open' && params.path.endsWith('Frame-2.png')) {
      waiting = true;
      await opening.wait;
    }
    await route.fallback();
  });
  const viewer = page.getByLabel('沉浸影像查看器');
  const inspector = page.getByRole('complementary', { name: '影像详情' });
  const more = viewer.getByRole('button', { name: '更多', exact: true });
  const editor = viewer.getByRole('button', { name: '编辑（E）', exact: true });
  try {
    await page.goto('/?viewer=1');
    await expect(viewer.getByLabel('第 1 张，共 3 张')).toBeVisible();
    await expect(more).toBeEnabled();
    await page.keyboard.press('i');
    await expect(inspector.locator('h2')).toHaveText('Frame-1.png');
    await page.keyboard.press('ArrowRight');
    await expect(viewer.getByLabel('第 2 张，共 3 张')).toBeVisible();
    await expect.poll(() => waiting).toBe(true);
    await expect(inspector).toHaveAttribute('aria-busy', 'true');
    await expect(inspector.getByRole('button', { name: '评为 5 星' })).toBeDisabled();
    await expect(more).toBeDisabled();
    await expect(editor).toBeDisabled();
    await page.keyboard.press('Control+Delete');
    await page.keyboard.press('e');
    await page.keyboard.press('r');
    await expect(editor).toBeDisabled();
    await expect(viewer.locator('.photo-wrap')).toHaveCount(1);
    // A keyboard mark follows the selected file even before file.open resolves.
    await page.keyboard.press('5');
  } finally {
    opening.release();
  }
  await expect.poll(() => assets.get('photo-2')?.rating).toBe(5);
  await expect(inspector.locator('h2')).toHaveText('Frame-2.png');
  await expect(more).toBeEnabled();
  await expect(editor).toBeEnabled();
  expect(assets.get('photo-1')?.rating).toBe(0);
  expect(
    calls.some((call) => ['asset.trash', 'edit.set', 'asset.crop'].includes(call.command)),
  ).toBe(false);
  await page.keyboard.press('Control+Delete');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.trash')?.params.ids)
    .toEqual(['photo-2']);
});

for (const surface of ['viewer', 'grid'] as const) {
  test(`${surface} keeps the keyword draft and late save on their own photos`, async ({ page }) => {
    const { assets } = await fixture(page);
    const pending = gate();
    const writes: string[][] = [];
    let refreshes = 0;
    await page.route('**/__culling_rpc', async (route) => {
      const { command, params } = route.request().postDataJSON();
      if (command === 'library.keywords') {
        refreshes++;
        return route.fulfill({ json: { result: [] } });
      }
      if (command !== 'asset.keywords.set') return route.fallback();
      writes.push(params.ids);
      await pending.wait;
      const photo = assets.get(params.ids[0])!;
      photo.keywords = params.add;
      return route.fulfill({ json: { result: { keywords: photo.keywords } } });
    });
    const inspector = page.getByRole('complementary', { name: '影像详情' });
    const input = inspector.getByLabel('输入关键词');
    const choose = async (index: number) => {
      if (surface === 'grid')
        await page
          .locator('.thumbnail')
          .nth(index - 1)
          .click();
      else await page.locator(`.filmstrip-item[data-id="photo-${index}"] .thumbnail`).click();
      await expect(inspector.locator('h2')).toHaveText(`Frame-${index}.png`);
    };
    try {
      await page.goto(surface === 'viewer' ? '/?viewer=1' : '/');
      if (surface === 'grid') {
        await page
          .getByRole('button', { name: /本地摄影/ })
          .first()
          .click();
        await expect(page.locator('.thumbnail')).toHaveCount(3);
        await page.locator('.thumbnail').first().click();
      } else {
        await expect(page.locator('.cull-status')).toContainText('1 / 3');
      }
      if (!(await inspector.isVisible())) await page.keyboard.press('i');
      await expect(inspector.locator('h2')).toHaveText('Frame-1.png');
      await input.fill('未提交草稿');
      await choose(2);
      await expect(input).toHaveValue('');
      await choose(1);
      await input.fill('第一张专用');
      await input.press('Enter');
      await expect.poll(() => writes).toEqual([['photo-1']]);
      await choose(2);
      await expect(input).toBeEnabled();
      await input.fill('第二张草稿');
      const before = refreshes;
      pending.release();
      await expect.poll(() => refreshes).toBeGreaterThan(before);
      await expect(inspector.getByRole('list', { name: '当前照片关键词' })).toHaveCount(0);
      await expect(input).toHaveValue('第二张草稿');
      await choose(1);
      await expect(inspector.getByRole('list', { name: '当前照片关键词' })).toContainText(
        '第一张专用',
      );
      await expect(input).toHaveValue('');
      expect(writes).toEqual([['photo-1']]);
    } finally {
      pending.release();
    }
  });
}

test('a delayed or rejected window title never delays the frame or clears the open photo', async ({
  page,
}) => {
  const { calls } = await fixture(page);
  const first = gate();
  let blocked = false;
  const titleCommand = '$native/plugin:window|set_title';
  await page.route('**/__culling_rpc', async (route) => {
    const request = route.request().postDataJSON();
    if (request.command !== titleCommand || blocked) return route.fallback();
    blocked = true;
    await first.wait;
    await route.fulfill({ json: { error: { code: 'FIXTURE', message: 'Title unavailable' } } });
  });
  await page.goto('/?viewer=1');
  try {
    await expect(page.locator('.main-photo')).toBeVisible();
    await expect(page).toHaveTitle('Frame-1.png — Lumen');
    await expect.poll(() => blocked).toBe(true);
    await page.keyboard.press('ArrowRight');
    await expect(page).toHaveTitle('Frame-2.png — Lumen');
    await expect(page.locator('.cull-status')).toContainText('2 / 3');
  } finally {
    first.release();
  }
  await expect
    .poll(() => calls.filter((call) => call.command === titleCommand).at(-1)?.params.value)
    .toBe('Frame-2.png — Lumen');
  await expect(page.locator('.main-photo')).toBeVisible();
  await expect(page.getByText('Title unavailable')).toHaveCount(0);
});
