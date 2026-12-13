import { expect, test, type Page } from '@playwright/test';
import { fixture, local, photo, type Call } from './manager-fixture';
import { selectChoice } from './fixtures';

const key = 'nebulume.library.last-place.v1';
const total = 10_000;
const branch = (name: string, path: string, children: object[] = []) => ({
  name,
  path,
  count: total,
  children,
});
const leaf = branch('snow', '2026/12/snow');
const tree = {
  library_id: local.id,
  total,
  folders: [branch('2026', '2026', [branch('12', '2026/12', [leaf])])],
};
function entry(index: number) {
  return {
    ...photo,
    id: 'p' + index,
    filename: 'Frame-' + index + '.JPG',
    flag: 'none',
    captured_at: '2026-12-06T14:00:00',
    path: 'D:\\Photos\\2026\\12\\snow\\' + index + '.JPG',
  };
}
function rows(call: Call) {
  if (call.command === 'library.folders') return tree;
  if (call.command === 'asset.list') {
    const offset = Number(call.params.offset ?? 0);
    return {
      total,
      file_total: total,
      items: Array.from(
        { length: Math.max(0, Math.min(total - offset, Number(call.params.limit ?? 200))) },
        (_, i) => entry(i + offset),
      ),
    };
  }
  if (call.command === 'asset.ids') {
    return { ids: Array.from({ length: total }, (_, i) => 'p' + i), total, file_total: total };
  }
  if (call.command === '$native/open_viewer') return 'preview';
}

async function frame(page: Page) {
  return page.evaluate(
    () =>
      new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
  );
}

test('real scrolling saves the visible photo, opens its folder and reads one page near 9200', async ({
  page,
}) => {
  const calls = await fixture(page, rows);
  await page.locator('.tree-name[title="2026/12"]').click();
  await expect(page.locator('.tree-row.current .tree-name')).toHaveAttribute('title', '2026/12');
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.list').at(-1)?.params.folder)
    .toBe('2026/12');
  await expect(page.locator('.thumbnail').first()).toBeVisible();
  await frame(page);
  const scroller = page.locator('.collection-scroll');
  await scroller.evaluate((node) => {
    node.scrollTop = 1040;
  });
  const saved = () =>
    page.evaluate(
      ([k, id]) =>
        (
          JSON.parse(localStorage.getItem(k) || '[]') as [
            string,
            { folder: string; photo?: { id: string; index: number; order: string; inset: number } },
          ][]
        ).find(([item]) => item === id)?.[1],
      [key, local.id],
    );
  await expect.poll(async () => (await saved())?.photo?.index).toBeGreaterThan(0);
  const stored = (await saved())!;
  const oldId = stored.photo!.id;
  await page.reload();
  await expect(page.locator('.tree-row.current .tree-name')).toHaveAttribute(
    'title',
    stored.folder,
  );
  await expect(page.locator('.thumbnail[data-asset-id="' + oldId + '"]')).toBeInViewport();
  await expect(scroller).toBeVisible();
  await frame(page);
  expect(await scroller.evaluate((node) => node.scrollTop)).toBeGreaterThan(500);
  // Seed the next document after this grid's beforeunload/pagehide bookmark flush.
  await page.addInitScript(
    ({ key, id, order }) => {
      localStorage.setItem(
        key,
        JSON.stringify([
          [id, { folder: '2026/12/snow', photo: { id: 'p9200', index: 9200, order, inset: -8 } }],
        ]),
      );
    },
    { key, id: local.id, order: stored.photo!.order },
  );
  calls.length = 0;
  await page.reload();
  await expect(page.locator('.tree-row.current')).toContainText('snow');
  await expect(page.locator('.thumbnail[data-asset-id="p9200"]')).toBeInViewport();
  expect(calls.filter((c) => c.command === 'asset.list').map((c) => c.params.offset)).toEqual([
    9100,
  ]);
  expect(calls.some((c) => c.command === 'asset.ids')).toBe(false);
  expect(await page.locator('.thumbnail').count()).toBeLessThan(180);
  await scroller.evaluate((node) => {
    node.scrollTop = 4;
  });
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.list').at(-1)?.params.offset)
    .toBe(8900);
  await expect(page.locator('.thumbnail[data-asset-id="p9100"]')).toBeInViewport();
  await expect(page.locator('.thumbnail[tabindex="0"]')).toHaveCount(1);
  await page.locator('.thumbnail[data-asset-id="p9100"]').click();
  await page.keyboard.press('End');
  await expect(page.locator('.thumbnail[data-asset-id="p9999"]')).toBeFocused();
  await page.keyboard.press('Home');
  await expect(page.locator('.thumbnail[data-asset-id="p0"]')).toBeFocused();
  expect(
    calls
      .filter((c) => c.command === 'asset.list')
      .slice(-2)
      .map((c) => c.params.offset),
  ).toEqual([9800, 0]);
});

test('folding the active tree keeps a remembered subfolder and Enter deliberately returns to the root', async ({
  page,
}) => {
  await fixture(page, rows);
  await page.locator('.tree-name[title="2026/12"]').click();
  const library = page.getByRole('button', { name: /打开图片库 本地摄影/ });
  await expect(page.locator('.tree-row.current')).toContainText('12');
  await library.dblclick();
  await expect(library).toHaveAttribute('aria-expanded', 'false');
  await page.reload();
  await expect(page.locator('.tree-row.current')).toContainText('12');
  await library.press('Enter');
  await expect(page.locator('.tree-row.current')).toHaveCount(0);
  await page.reload();
  await expect(library).toBeVisible();
  await expect(page.locator('.tree-row.current')).toHaveCount(0);
});

test('a single-photo action bar follows deliberate visible selection, filters stay legible and clear', async ({
  page,
}) => {
  const calls = await fixture(page, rows);
  const bar = page.getByRole('group', { name: '当前照片' });
  const first = page.locator('.thumbnail').first();
  await expect(first).toBeVisible();
  await expect(bar).toHaveCount(0);
  await first.click();
  await expect(bar).toContainText('Frame-0.JPG');
  await page.locator('.collection-scroll').evaluate((node) => {
    node.scrollTop = 1880;
  });
  await expect(bar).toHaveCount(0);
  await page.keyboard.press('p');
  await expect(page.getByText(/所选照片已滚出视野/)).toBeVisible();
  expect(calls.some((call) => call.command === 'asset.mark_batch')).toBe(false);
  await page.locator('.collection-scroll').evaluate((node) => {
    node.scrollTop = 0;
  });
  await expect(bar).toBeVisible();
  // Lay out the active tile just beyond the dock's bottom edge. Mounting and
  // unmounting the bar cannot create a ResizeObserver feedback loop.
  const scroller = page.locator('.collection-scroll');
  const id = await scroller.evaluate((parent) => {
    const bottom = parent.getBoundingClientRect().bottom;
    const next = [...parent.querySelectorAll<HTMLElement>('.thumbnail')].find(
      (node) => node.getBoundingClientRect().top > bottom + 90,
    );
    return next!.dataset.assetId!;
  });
  const lower = page.locator('.thumbnail[data-asset-id="' + id + '"]');
  await lower.click();
  await expect(bar).toContainText('Frame-' + id.slice(1) + '.JPG');
  await lower.evaluate((node) => {
    const viewport = node.closest('.collection-scroll')!;
    viewport.scrollTop +=
      node.getBoundingClientRect().top - viewport.getBoundingClientRect().bottom - 8;
  });
  await frame(page);
  await frame(page);
  const heights = await scroller.evaluate(async (node) => {
    const seen = new Set<number>();
    for (let i = 0; i < 8; i++) {
      await new Promise(requestAnimationFrame);
      seen.add(node.clientHeight);
    }
    return [...seen];
  });
  expect(heights).toHaveLength(1);
  await lower.scrollIntoViewIfNeeded();
  await expect(bar).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(bar).toHaveCount(0);
  const toggle = page.locator('.filter-toggle');
  const panel = page.getByRole('group', { name: '筛选条件' });
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  const open = await toggle.evaluate((el) => getComputedStyle(el).backgroundColor);
  for (const width of [1440, 960, 760]) {
    await page.setViewportSize({ width, height: 780 });
    await frame(page);
    const bounds = await panel.evaluate((el) => {
      const rect = el.getBoundingClientRect();
      const children = Array.from(el.children, (item) => item.getBoundingClientRect()).filter(
        (r) => r.height,
      );
      return [
        Math.min(...children.map((c) => c.top)) - rect.top,
        rect.bottom - Math.max(...children.map((c) => c.bottom)),
        document.documentElement.scrollWidth - window.innerWidth,
      ];
    });
    expect(bounds[0]).toBeGreaterThanOrEqual(10);
    expect(bounds[1]).toBeGreaterThanOrEqual(10);
    expect(bounds[2]).toBeLessThanOrEqual(0);
  }
  await selectChoice(page.getByLabel('最低评级筛选'), '3');
  await toggle.click();
  await page.mouse.move(0, 0);
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect(toggle.locator('.library-filter-count')).toHaveText('1');
  await expect(panel).toHaveCount(0);
  await expect
    .poll(() => toggle.evaluate((el) => getComputedStyle(el).backgroundColor))
    .not.toBe(open);
  await toggle.press('Enter');
  await expect(panel).toBeVisible();
  await panel.getByRole('button', { name: '清除全部' }).click();
  await expect(toggle.locator('.library-filter-count')).toHaveCount(0);
});

test('restored UNC folders never request originals, scans or online previews in grid and overview', async ({
  page,
}) => {
  const requests: string[] = [];
  page.on('request', (req) => {
    const url = new URL(req.url());
    if (url.hostname === 'neb.localhost') requests.push(decodeURIComponent(url.pathname));
  });
  await page.addInitScript(
    ([id, key]) => {
      localStorage.setItem('nebulume.last-library', id);
      localStorage.setItem(key, JSON.stringify([[id, { folder: '2026/12/snow' }]]));
    },
    [local.id, key],
  );
  const share = '\\\\?\\UNC\\mock-server\\photos';
  const item = { ...photo, path: share + '\\2026\\12\\snow\\Photo.jpg' };
  const calls = await fixture(page, (call) => {
    if (call.command === 'library.list') return [{ ...local, root: share }];
    if (call.command === 'library.folders') return tree;
    if (call.command === 'asset.list') return { items: [item], total: 1 };
    if (call.command === 'asset.get') return item;
    if (call.command === 'asset.stats')
      return {
        photos: 1,
        files: 1,
        bytes: 1000,
        picks: 0,
        rejects: 0,
        rated: 0,
        unprocessed: 1,
        undated: 1,
        days: [],
        cameras: [],
        lenses: [],
        iso: [],
        focal: [],
      };
  });
  await expect(page.locator('.tree-row.current')).toContainText('snow');
  await expect(page.getByText('当前仅显示本机缓存的缩略图。')).toBeVisible();
  await expect(page.locator('.thumbnail img:visible')).toBeVisible();
  const original = [...requests];
  await page.getByRole('tab', { name: '概览' }).click();
  await expect(page.locator('.ov-strip img:visible')).toBeVisible();
  await page.waitForLoadState('networkidle');
  expect(requests).toEqual(original);
  expect(requests.length).toBeGreaterThan(0);
  expect(requests.every((x) => x.endsWith('/cached'))).toBe(true);
  expect(
    calls.filter((call) =>
      /^(storage\.(check|write_check)|asset\.(histogram|focus|preview)|library\.(scan|scan_quick))$/.test(
        call.command,
      ),
    ),
  ).toHaveLength(0);
});
