import { expect, test } from '@playwright/test';
import { fixture, photo } from './manager-fixture';
import { selectChoice } from './fixtures';

test('large library counts, search and long filters stay usable with the panel closed', async ({
  page,
}) => {
  const lens = 'NIKKOR Z DX 16-50mm f/3.5-6.3 VR (camera metadata with a very long model name)';
  const camera = 'NIKON Z 30';
  const total = 9042;
  await fixture(page, ({ command, params }) => {
    if (command === 'asset.facets')
      return {
        cameras: [{ value: camera, count: total }],
        lenses: [{ value: lens, count: total }],
        captured: { first: null, last: null },
      };
    if (command === 'asset.list') {
      const offset = Number(params.offset ?? 0);
      const count = Math.max(0, Math.min(total - offset, Number(params.limit ?? 200)));
      return {
        total,
        file_total: 17944,
        items: Array.from({ length: count }, (_, i) => ({ ...photo, id: 'id' + (i + offset) })),
      };
    }
  });
  const toolbar = page.locator('.library-toolbar');
  const chips = toolbar.getByRole('group', { name: '当前筛选' });
  await selectChoice(page.getByLabel('机身筛选'), camera);
  await selectChoice(page.getByLabel('镜头筛选'), lens);
  await selectChoice(page.getByLabel('旗标筛选'), 'pick');
  await toolbar.getByRole('button', { name: /^筛选/ }).click();
  await expect(page.getByRole('group', { name: '筛选条件' })).toHaveCount(0);
  await toolbar.getByRole('textbox', { name: '搜索照片' }).fill('Frame');
  await expect(chips.getByRole('button')).toHaveCount(3);
  await expect(chips.getByText(lens)).toHaveAttribute('title', lens);
  await expect(toolbar.locator('.library-count')).toHaveText(/9,?042 张 · 17,?944 文件/);
  for (const width of [2560, 1440, 1200, 1024, 960, 760, 720, 560]) {
    await page.setViewportSize({ width, height: 640 });
    const clipped = await toolbar.evaluate(async (bar) => {
      await new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      );
      const box = bar.getBoundingClientRect();
      const failures: string[] = [];
      if (bar.scrollWidth > bar.clientWidth + 1) failures.push('toolbar');
      for (const el of bar.querySelectorAll<HTMLElement>(
        'button, input[type="text"], .library-count, .library-search input',
      )) {
        const r = el.getBoundingClientRect();
        if (!r.height) continue;
        const name = el.getAttribute('aria-label') || el.textContent || el.className;
        if (r.left < box.left - 1 || r.right > box.right + 1 || r.width < 10) failures.push(name);
        if (
          el.closest('.library-chips') &&
          !el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
        )
          failures.push(name);
      }
      return failures;
    });
    expect(clipped, String(width)).toEqual([]);
  }
  await chips.getByRole('button', { name: '移除筛选：' + lens }).click();
  await expect(chips.getByRole('button')).toHaveCount(2);
  await toolbar.getByRole('button', { name: '清除搜索' }).click();
  await expect(toolbar.getByRole('textbox', { name: '搜索照片' })).toHaveValue('');
});
