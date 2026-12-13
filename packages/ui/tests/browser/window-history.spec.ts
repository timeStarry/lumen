import { test, expect, type Page } from '@playwright/test';
import { fixture } from './viewer-fixture';

const tiles = (page: Page) => page.locator('.photo-grid .thumbnail');
const viewer = (page: Page) => page.getByRole('dialog', { name: '沉浸影像查看器' });

async function grid(page: Page, beforeMark?: (params: Record<string, unknown>) => Promise<void>) {
  const result = await fixture(page, { beforeMark });
  await page.addInitScript(() => {
    localStorage.setItem('nebulume.cull.auto-advance', 'off');
  });
  await page.goto('/');
  await expect(tiles(page)).toHaveCount(3);
  return result;
}

test('grid, viewer and reopened viewer keep one undo order without a stale selection', async ({
  page,
}) => {
  const { assets } = await grid(page);
  const first = tiles(page).first();
  await first.click();
  await page.keyboard.press('2');
  await expect(first).toHaveAttribute('aria-label', /2 星/);
  await tiles(page).nth(1).dblclick();
  await expect(viewer(page)).toBeVisible();
  await page.keyboard.press('5');
  await expect.poll(() => assets.get('photo-2')!.rating).toBe(5);
  await page.keyboard.press('Escape');
  await expect(viewer(page)).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+z');
  await expect(tiles(page).nth(1)).toHaveAttribute('aria-label', /0 星/);
  expect(assets.get('photo-2')!.rating).toBe(0);
  expect(assets.get('photo-1')!.rating).toBe(2);
  await first.click();
  await page.keyboard.press('Shift+C');
  await expect(page.locator('.cull-status').getByLabel('2 星')).toBeVisible();
  await page.keyboard.press('ControlOrMeta+z');
  await expect.poll(() => assets.get('photo-1')!.rating).toBe(0);
  await expect(page.locator('.cull-status').getByLabel('2 星')).toHaveCount(0);
  await expect(first).toHaveAttribute('aria-label', /0 星/);
});

test('a slow grid write cannot finish after a later mark in the embedded viewer', async ({
  page,
}) => {
  let release!: () => void;
  const paused = new Promise<void>((resolve) => {
    release = resolve;
  });
  const { calls, assets } = await grid(page, async (params) => {
    if (params.rating === 3) await paused;
  });
  const writes = () => calls.filter((c) => c.command === 'asset.mark_batch');
  const first = tiles(page).first();
  try {
    await first.click();
    await page.keyboard.press('3');
    await expect.poll(() => writes().length).toBe(1);
    await page.keyboard.press('Shift+C');
    const status = page.locator('.cull-status');
    // The opening frame can precede the frozen queue. Exercise ordering only once
    // this ID is actually eligible. cull-boundary covers keys during the pending read.
    await expect(status).toContainText('1 / 3');
    await page.keyboard.press('5');
    await expect(status.getByLabel('5 星')).toBeVisible();
    expect(writes()).toHaveLength(1);
  } finally {
    release();
  }
  await expect.poll(() => assets.get('photo-1')!.rating).toBe(5);
  await page.keyboard.press('Escape');
  await expect(viewer(page)).toHaveCount(0);
  await expect(first).toHaveAttribute('aria-label', /5 星/);
  await page.keyboard.press('ControlOrMeta+z');
  await expect(first).toHaveAttribute('aria-label', /3 星/);
  await page.keyboard.press('ControlOrMeta+z');
  await expect(first).toHaveAttribute('aria-label', /0 星/);
});

test('a viewer trash receipt remains undoable from the library after closing the viewer', async ({
  page,
}) => {
  const { assets, calls } = await grid(page);
  await tiles(page).nth(1).dblclick();
  await expect(viewer(page)).toBeVisible();
  await page.keyboard.press('ControlOrMeta+Backspace');
  const notice = page.getByText('已把 1 个文件移到废纸篓。', { exact: true });
  await expect(notice).toHaveCount(1);
  await expect(tiles(page)).toHaveCount(2);
  await page.keyboard.press('Escape');
  await expect(viewer(page)).toHaveCount(0);
  await expect(notice).toHaveCount(1);
  await page.keyboard.press('ControlOrMeta+z');
  await expect(tiles(page)).toHaveCount(3);
  expect(assets.has('photo-2')).toBe(true);
  expect(calls.filter((call) => call.command === 'asset.restore')).toHaveLength(1);
  await expect(notice).toHaveCount(0);
});

test('slow first viewer load can be cancelled and cannot reopen over a newer selection', async ({
  page,
}) => {
  let release!: () => void;
  const paused = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route('**/src/Viewer.tsx*', async (route) => {
    await paused;
    await route.continue();
  });
  await grid(page);
  try {
    await tiles(page).first().dblclick();
    await expect(page.getByRole('dialog', { name: '正在打开查看器' })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await tiles(page).nth(1).click();
  } finally {
    release();
  }
  await tiles(page).nth(1).dblclick();
  await expect(viewer(page)).toBeVisible();
  await expect(viewer(page).locator('.viewer-filename strong')).toHaveText('Frame-2.png');
});
