import { expect, test, type Page } from '@playwright/test';
import { fixture, nav, photo, local, type Call } from './manager-fixture';

const batch = {
  id: 'import-11',
  library_id: local.id,
  status: 'completed',
  asset_count: 22,
  started_at: '2026-11-27T09:00:00Z',
  source: 'E:\\',
  copied: 22,
  duplicates: 4,
  failed: 0,
};
const job = {
  ...batch,
  plan_id: 'plan',
  total: 26,
  originals_retained: true,
  destination: local.root,
  items: [],
  batch,
  receipt_counts: { total: 26, copied: 22, failed: 0, duplicate: 4, likely_duplicate: 0 },
};
const stats = {
  photos: 12,
  files: 22,
  bytes: 300000000,
  unprocessed: 8,
  rated: 1,
  picks: 2,
  rejects: 1,
  days: [
    { day: '2026-11-27', count: 8 },
    { day: '2026-11-26', count: 4 },
  ],
  undated: 0,
  cameras: [{ name: 'NIKON Z 30', count: 9 }],
  lenses: [{ name: 'NIKKOR Z DX 16-50mm f/3.5-6.3 VR', count: 12 }],
  focal: [{ label: '35–50', min: 35, max: 50, count: 9 }],
  iso: [{ label: '100–400', min: 100, max: 400, count: 8 }],
};
function respond(call: Call) {
  const { command, params } = call;
  if (command === 'asset.stats') return stats;
  if (command === 'import.batches') return [batch];
  if (command === 'import.history') return [job, { ...job, id: 'detached' }];
  if (command === '$native/open_viewer') return 'viewer-1';
  if (command === 'asset.list') {
    const remaining = params.review_state === 'unmarked';
    const total = remaining ? 8 : 12;
    return {
      total,
      file_total: remaining ? 14 : 22,
      items: Array.from({ length: total }, (_, i) => ({
        ...photo,
        id: (remaining ? 'next-' : 'pass-') + i,
        filename: 'Frame-' + i + '.JPG',
        rating: 0,
        flag: 'none',
      })),
    };
  }
  if (command === 'collection.create')
    return {
      ...params,
      id: 'saved-batch',
      item_count: 12,
      created_at: '2026-12-01',
    };
}

async function viewHistory(page: Page) {
  await nav(page, '导入').click();
  await page.getByRole('button', { name: '历史', exact: true }).click();
  const drawer = page.getByRole('dialog', { name: '导入历史' });
  await expect(drawer.locator('summary')).toHaveCount(2);
  await drawer.locator('summary').nth(1).click();
  await expect(drawer.getByRole('button', { name: '查看本次导入' })).toHaveCount(0);
  await drawer.locator('summary').first().click();
  await drawer.getByRole('button', { name: '查看本次导入' }).click();
  await expect(drawer).toHaveCount(0);
  const overview = page.getByRole('region', { name: '图片库概览' });
  await overview.waitFor({ state: 'visible' });
  await expect(overview).toContainText('8 张未标记');
}

for (const empty of [false, true]) {
  test(`return to the same import from a ${empty ? 'finished' : 'partially reviewed'} subset`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const calls = await fixture(page, (call) => {
      if (empty && call.params.review_state) {
        if (call.command === 'asset.list') return { items: [], total: 0, file_total: 0 };
        if (call.command === 'asset.stats') return { ...stats, photos: 0, files: 0 };
      }
      return respond(call);
    });
    await viewHistory(page);
    const mark = calls.length;
    const overview = page.getByRole('region', { name: '图片库概览' });
    await overview.getByRole('button', { name: '未标记 8 张' }).click();
    const back = page.getByRole('button', { name: '回到本次导入' });
    const toolbar = page.locator('.library-toolbar');
    const hide = toolbar.getByRole('button', { name: '隐藏淘汰' });
    await expect(hide).toBeDisabled();
    await expect(hide).toHaveAttribute('aria-pressed', 'true');
    if (empty) {
      await expect(page.getByText('本次导入中没有符合当前条件的照片')).toBeVisible();
      await expect(back).toBeVisible();
      await page.getByRole('tab', { name: '概览' }).click();
      await expect(overview.getByRole('button', { name: '回到本次导入' })).toBeVisible();
      await expect(page.locator('.collection-scroll')).toHaveJSProperty('inert', true);
      await expect(back).toHaveCount(1);
    } else {
      const filters = toolbar.getByRole('group', { name: '当前筛选' });
      const clear = filters.getByRole('button');
      await expect(clear).toHaveCount(2);
      for (const width of [1440, 1024, 720, 560, 960]) {
        await page.setViewportSize({ width, height: 640 });
        await expect(toolbar.getByRole('button', { name: '显示选项' })).toHaveCount(
          width === 1440 ? 0 : 1,
        );
        const label = filters.getByText('未标记', { exact: true });
        expect(await label.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
        for (const button of await clear.all()) {
          await expect(button).toBeInViewport({ ratio: 1 });
          expect(
            await button.evaluate((el) => {
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return el.contains(hit);
            }),
          ).toBe(true);
        }
        if (width >= 720) await expect(back).toBeInViewport({ ratio: 1 });
      }
      await toolbar.getByRole('button', { name: '显示选项' }).click();
      const toggle = page
        .getByRole('dialog', { name: '显示选项' })
        .getByRole('switch', { name: '隐藏淘汰' });
      await expect(toggle).toBeDisabled();
      await expect(toggle).toBeChecked();
      await page.keyboard.press('Escape');
    }
    await back.click();
    await expect(overview).toContainText('8 张未标记');
    await expect(back).toHaveCount(0);
    const reads = calls
      .slice(mark)
      .filter((c) => ['asset.list', 'asset.stats'].includes(c.command));
    expect(reads.some((c) => c.params.review_state === 'unmarked')).toBe(true);
    for (const call of reads) expect(call.params.import_batch_id).toBe(batch.id);
    expect(reads.filter((c) => c.command === 'asset.stats').at(-1)?.params).not.toHaveProperty(
      'review_state',
    );
  });
}

test('history opens an exact batch and continues only with its unflagged zero-star photos', async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem('nebulume.viewer.separate-window', '1'));
  const calls = await fixture(page, respond);
  await viewHistory(page);
  const overview = page.getByRole('region', { name: '图片库概览' });
  await expect(overview).toContainText('12 张照片');
  await expect(overview).toContainText('22 个文件');
  await expect(overview.getByRole('button', { name: /保存整批/ })).toBeVisible();
  await expect(overview.getByText('最近导入')).toHaveCount(0);
  await expect(overview.locator('.ov-strip button')).toHaveCount(5);
  expect(calls.filter((c) => c.command === 'asset.stats').at(-1)?.params).toMatchObject({
    import_batch_id: batch.id,
    library_id: local.id,
  });
  await overview.getByRole('button', { name: '继续选片' }).click();
  const native = () => calls.filter((c) => c.command === '$native/open_viewer');
  await expect.poll(() => native().length).toBe(1);
  expect(native()[0].params).toMatchObject({
    assetId: 'next-0',
    mode: 'cull',
    assetIds: Array.from({ length: 8 }, (_, i) => 'next-' + i),
    queue: {
      library_id: local.id,
      options: { import_batch_id: batch.id, review_state: 'unmarked' },
    },
  });
  expect(calls.filter((c) => c.command === 'asset.list').at(-1)?.params).toMatchObject({
    import_batch_id: batch.id,
    review_state: 'unmarked',
  });
  expect(calls.filter((c) => c.command === 'collection.create')).toHaveLength(0);
});

test('whole-batch culling ignores Ctrl+2 only while opening', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('nebulume.viewer.separate-window', '1'));
  let finish!: () => void;
  const firstWindow = new Promise<void>((resolve) => (finish = resolve));
  const calls = await fixture(page, async (call) => {
    if (call.command === '$native/open_viewer') await firstWindow;
    return respond(call);
  });
  await viewHistory(page);
  const opened = () => calls.filter((c) => c.command === '$native/open_viewer');
  const opening = page.getByText('正在打开查看窗口…', { exact: true });
  try {
    await page.getByRole('tab', { name: '选片', exact: true }).click();
    await expect.poll(() => opened().length).toBe(1);
    await expect(page.getByRole('region', { name: '图片库概览' })).toBeVisible();
    await expect(opening).toBeVisible();
    await page.keyboard.press('Control+2');
  } finally {
    finish();
  }
  await expect(opening).toBeHidden();
  expect(opened()).toHaveLength(1);
  await page.keyboard.press('Control+2');
  await expect.poll(() => opened().length).toBe(2);
  await expect(opening).toBeHidden();
  expect(opened()).toHaveLength(2);
  for (const call of opened()) {
    expect(call.params).toMatchObject({
      mode: 'cull',
      assetId: 'pass-0',
      queue: { options: { import_batch_id: batch.id } },
    });
    expect((call.params.queue as { options: object }).options).not.toHaveProperty('review_state');
  }
});

test('the named batch collection is opt-in, keeps its scope and never includes a grid selection', async ({
  page,
}) => {
  const calls = await fixture(page, respond);
  await page.getByRole('tab', { name: '概览' }).click();
  const overview = page.getByRole('region', { name: '图片库概览' });
  await expect(overview).toContainText('最近导入');
  await overview.getByRole('button', { name: /22 个文件/ }).click();
  await overview.getByRole('button', { name: '保存整批为精选集' }).click();
  const dialog = page.getByRole('dialog', { name: '新建智能精选集' });
  await expect(dialog).toContainText('全部照片');
  await expect(dialog.getByText('手动精选集')).toHaveCount(0);
  await dialog.getByRole('button', { name: '取消' }).click();
  expect(calls.some((c) => c.command === 'collection.create')).toBe(false);
  await overview.getByRole('button', { name: '保存整批为精选集' }).click();
  await dialog.getByLabel('精选集名称').fill('冬日拍摄');
  await dialog.getByRole('button', { name: '创建精选集' }).click();
  await expect(dialog).toHaveCount(0);
  expect(calls.filter((c) => c.command === 'collection.create').at(-1)?.params).toEqual({
    name: '冬日拍摄',
    kind: 'smart',
    library_id: local.id,
    rules: { import_batch_id: batch.id },
  });
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.stats').at(-1)?.params)
    .toMatchObject({ collection_id: 'saved-batch' });
  expect(
    calls.filter((c) => c.command === 'asset.stats').at(-1)?.params.import_batch_id,
  ).toBeUndefined();
});

test('a delayed cull cannot open after leaving the requested scope and errors are retryable', async ({
  page,
}) => {
  let finish!: () => void;
  const gate = new Promise<void>((resolve) => {
    finish = resolve;
  });
  let fail = true;
  const calls = await fixture(page, async (call) => {
    if (call.command === 'asset.stats' && fail) {
      fail = false;
      throw new Error('索引忙');
    }
    if (call.command === 'asset.list' && call.params.review_state === 'unmarked') await gate;
    return respond(call);
  });
  await expect(page.locator('.thumbnail').first()).toBeVisible();
  await page.getByRole('tab', { name: '概览' }).click();
  await expect(page.locator('.ov-error')).toContainText('索引忙');
  await page.getByRole('button', { name: '重试读取统计' }).click();
  try {
    await page.getByRole('button', { name: '继续选片' }).click();
    await expect
      .poll(() =>
        calls.some((c) => c.command === 'asset.list' && c.params.review_state === 'unmarked'),
      )
      .toBe(true);
    await nav(page, '设置').click();
  } finally {
    finish();
  }
  await expect(page.locator('.settings-nav')).toBeVisible();
  await nav(page, '图片库').click();
  await expect(page.locator('.collection-status')).toContainText('8 张');
  await expect(page.getByRole('dialog', { name: '沉浸影像查看器' })).toHaveCount(0);
  expect(calls.some((c) => c.command === '$native/open_viewer')).toBe(false);
});
