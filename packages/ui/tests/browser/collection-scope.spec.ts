import { expect, test } from '@playwright/test';
import { fixture, local, photo } from './manager-fixture';

test('a collection carries its initial selection and reports the returned photo count', async ({
  page,
}) => {
  const album = {
    id: 'trip',
    name: '旅行交付',
    library_id: local.id,
    kind: 'manual',
    item_count: 1,
    created_at: '2026-12-12',
  };
  let saved = false;
  const calls = await fixture(page, ({ command }) => {
    if (command === 'collection.list') return saved ? [album] : [];
    if (command === 'collection.create') {
      saved = true;
      return album;
    }
  });
  await page.locator('.thumbnail').first().click();
  await page.locator('.sidebar-collections').getByRole('button', { name: '新建精选集' }).click();
  await page.getByRole('menuitem', { name: '新建精选集…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '新建精选集' });
  await expect(dialog.getByRole('checkbox')).toBeChecked();
  await dialog.getByLabel('精选集名称').fill(album.name);
  await dialog.getByRole('button', { name: '创建精选集' }).click();
  await expect(dialog).not.toBeVisible();
  await expect(page.getByRole('button', { name: /旅行交付 1/ })).toBeVisible();
  expect(calls.filter((c) => c.command === 'collection.create').map((c) => c.params)).toEqual([
    { library_id: local.id, name: album.name, kind: 'manual', asset_ids: [photo.id] },
  ]);
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.list').at(-1)?.params)
    .toMatchObject({ collection_id: album.id });
});

test('a legacy empty seed response never claims the selection was added', async ({ page }) => {
  const calls = await fixture(page, ({ command }) => {
    if (command === 'collection.list') return [];
    if (command === 'collection.create')
      return {
        id: 'empty',
        name: '旧服务',
        library_id: local.id,
        kind: 'manual',
        item_count: 0,
      };
  });
  const tile = page.locator('.thumbnail').first();
  await tile.click();
  await tile.click({ button: 'right' });
  await page.getByRole('menuitem', { name: /加入精选集/ }).click();
  const dialog = page.getByRole('dialog', { name: /将 1 张照片加入精选集/ });
  await dialog.getByLabel('新建精选集名称').fill('旧服务');
  await dialog.getByRole('button', { name: '新建并加入' }).click();
  await expect(page.getByRole('alert')).toContainText('所选照片未显示在精选集中');
  await expect(tile).toHaveClass(/selected/);
  expect(calls.find((c) => c.command === 'collection.create')?.params.asset_ids).toEqual([
    photo.id,
  ]);
  expect(calls.some((c) => c.command === 'asset.list' && c.params.collection_id === 'empty')).toBe(
    false,
  );
});

test('an overview read error can be retried, then ISO and focal length keep both constraints', async ({
  page,
}) => {
  let failed = false;
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const calls = await fixture(page, ({ command }) => {
    if (command !== 'asset.stats') return;
    if (!failed) {
      failed = true;
      throw new Error('索引暂不可用');
    }
    return {
      photos: 1,
      files: 1,
      bytes: 10,
      picks: 0,
      rejects: 0,
      rated: 0,
      unprocessed: 1,
      undated: 1,
      days: [],
      cameras: [],
      lenses: [],
      focal: [{ label: '36–50', min: 36, max: 50.99, count: 1 }],
      iso: [{ label: '400', min: 201, max: 400, count: 1 }],
    };
  });
  await expect(page.locator('.thumbnail')).toHaveCount(1);
  const overview = page.getByLabel('图片库概览');
  const tab = page.getByRole('tab', { name: '概览' });
  await tab.click();
  await expect(overview.getByRole('alert')).toContainText('索引暂不可用');
  await overview.getByRole('button', { name: '重试读取统计' }).click();
  await overview.getByLabel('焦段分布').getByRole('button').click();
  const last = () => calls.filter((c) => c.command === 'asset.list').at(-1)?.params;
  await expect.poll(last).toMatchObject({ focal_min: 36, focal_max: 50.99 });
  await tab.click();
  await overview.getByLabel('感光度 ISO').getByRole('button').click();
  await expect
    .poll(last)
    .toMatchObject({ iso_min: 201, iso_max: 400, focal_min: 36, focal_max: 50.99 });
  await page.getByRole('button', { name: '移除筛选：ISO 400' }).click();
  await expect.poll(() => last()?.iso_min).toBeUndefined();
  expect(last()).toMatchObject({ focal_min: 36, focal_max: 50.99 });
  expect(errors).toEqual([]);
});
