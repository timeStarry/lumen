import { expect, test } from '@playwright/test';
import { fixture, local, photo } from './manager-fixture';

for (const withFocal of [false, true]) {
  test(`overview omits empty hardware sections with ${withFocal ? 'some' : 'no'} EXIF`, async ({
    page,
  }) => {
    const rows = Array.from({ length: 8 }, (_, i) => ({
      ...photo,
      id: 'exif-' + i,
      filename: 'Frame-' + i + '.JPG',
      flag: i === 0 ? 'pick' : i === 1 ? 'reject' : 'none',
      rating: i === 2 ? 3 : 0,
    }));
    await fixture(page, ({ command }) => {
      if (command === 'asset.list') return { total: rows.length, items: rows };
      if (command === 'asset.stats')
        return {
          photos: 8,
          files: 8,
          bytes: 8632412,
          unprocessed: 5,
          rated: 1,
          picks: 1,
          rejects: 1,
          days: [],
          undated: 8,
          cameras: [],
          lenses: [],
          // Rust sends all bins even when no photo has a value.
          focal: [
            { label: '≤23', min: 0, max: 23, count: 0 },
            { label: '24–35', min: 24, max: 35, count: withFocal ? 1 : 0 },
          ],
          iso: [{ label: '≤100', min: 0, max: 100, count: 0 }],
        };
    });
    await page.getByRole('tab', { name: '概览' }).click();
    const overview = page.getByRole('region', { name: '图片库概览' });
    await expect(overview).toContainText('5 张未标记');
    await expect(overview.getByRole('button', { name: '未标记 5 张' })).toContainText('62.5%');
    await expect(overview.getByRole('button', { name: '留用 1 张' })).toContainText('12.5%');
    await expect(
      overview.getByRole('heading', { name: /常用机身|常用镜头|感光度 ISO/ }),
    ).toHaveCount(0);
    await expect(overview.getByRole('heading', { name: '焦段分布' })).toHaveCount(
      withFocal ? 1 : 0,
    );
    await expect(overview.locator('.ov-two-grid')).toHaveCount(withFocal ? 1 : 0);
    await expect(overview.getByText(/当前照片没有机身、镜头、焦距或 ISO 记录/)).toHaveCount(
      withFocal ? 0 : 1,
    );
    if (withFocal) {
      const bins = overview.getByLabel('焦段分布').getByRole('button');
      await expect(bins).toHaveCount(2);
      await expect(bins.first()).toBeDisabled();
      await expect(bins.last()).toBeEnabled();
    }
  });
}

test('long library and folder names keep the status and actions inside the sidebar', async ({
  page,
}) => {
  const name = '本地体验 · 系统壁纸副本与云台相机的全部原始照片';
  const folder = '拍摄任务和项目交付资料的长期存档（含原图）';
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, ({ command }) => {
    if (command === 'library.list') return [{ ...local, name }];
    if (command === 'library.folders')
      return {
        library_id: local.id,
        total: 1,
        folders: [{ path: folder, name: folder, count: 1, children: [] }],
      };
  });
  const rail = page.locator('.nav-library-list');
  const more = rail.getByRole('button', { name: name + ' 更多操作' });
  const folderMore = rail.getByRole('button', { name: folder + ' 的操作' });
  await rail.locator('.tree-label').filter({ hasText: folder }).hover();
  await expect(folderMore).toBeVisible();
  const fits = await rail.evaluate((node) => node.scrollWidth <= node.clientWidth);
  expect(fits).toBe(true);
  await expect(rail.locator('.nav-library-name')).toHaveAttribute('title', name);
  for (const button of [folderMore, more]) {
    await button.hover();
    const hit = await button.evaluate((node) => {
      const box = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(box.right - 3, box.top + box.height / 2));
    });
    expect(hit).toBe(true);
  }
});
