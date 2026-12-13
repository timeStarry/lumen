import { expect, test, type Page } from '@playwright/test';
import type { Asset } from '../../src/model';
import { photo, type Call } from './manager-fixture';
import { fixture, library } from './viewer-fixture';

const total = 9042;
const pick = 'photo-9041';
const reject = 'photo-9042';

async function frozenQueue(page: Page, failLastReviewPage = false) {
  const assets = new Map<string, Asset>();
  for (let n = 1; n <= total; n++) {
    const id = `photo-${n}`;
    const filename = `Frame-${n}.png`;
    // In the failure case even a marked-only review needs multiple batches.
    const extraPick = failLastReviewPage && n > 5000 && n <= 6000;
    assets.set(id, {
      ...photo,
      id,
      filename,
      library_id: library.id,
      path: `${library.root}\\${filename}`,
      flag: id === reject ? 'reject' : id === pick || extraPick ? 'pick' : 'none',
    });
  }
  const { calls } = await fixture(page, { sharedAssets: assets });
  const frozen = [...assets.keys()];
  let failOnce = failLastReviewPage;
  const invalid: string[] = [];
  await page.route('**/__culling_rpc', async (route) => {
    const call = route.request().postDataJSON() as Call;
    if (!['$native/viewer_context', 'asset.ids', 'asset.cull_marks'].includes(call.command)) {
      return route.fallback();
    }
    calls.push(call);
    const reply = (result: unknown) => route.fulfill({ json: { result } });
    // The generic viewer fixture starts with flag:none. This pass includes
    // prior decisions, but seeds the viewer with just the current photo.
    if (call.command === '$native/viewer_context') {
      return reply({
        asset_id: frozen[0],
        asset_ids: frozen.slice(0, 1),
        mode: 'cull',
        queue: { library_id: library.id, options: {} },
      });
    }
    if (call.command === 'asset.ids') return reply({ ids: frozen, total });
    const { ids, include_items: details } = call.params;
    if (
      !Array.isArray(ids) ||
      !ids.length ||
      ids.length > 1000 ||
      ids.some((id) => typeof id !== 'string' || !id) ||
      new Set(ids).size !== ids.length ||
      (details !== undefined && typeof details !== 'boolean')
    ) {
      invalid.push('Invalid asset.cull_marks request');
      return route.fulfill({ json: { error: { code: 'E_INVALID', message: invalid[0] } } });
    }
    if (details && failOnce && ids.includes(reject)) {
      failOnce = false;
      return route.fulfill({
        json: { error: { code: 'E_OPERATION', message: '队尾核对暂时失败' } },
      });
    }
    const items = ids
      .map((id) => assets.get(id))
      .filter((asset): asset is Asset => asset?.flag === 'pick' || asset?.flag === 'reject');
    return reply({
      checked: ids.length,
      marks: items.map(({ id, flag }) => ({ id, flag })),
      missing: ids.filter((id) => !assets.has(id)),
      ...(details ? { items } : {}),
    });
  });
  await page.goto('/?viewer=1');
  const panel = page.getByRole('complementary', { name: '选片面板' });
  const review = page.getByRole('region', { name: '完成选片' });
  const finish = panel.getByRole('button', { name: '完成选片' });
  await expect(panel).toContainText(/已看\s*1\s*\/\s*9,?042/);
  await expect(panel.locator('.count-reject')).toHaveText('1 淘汰');
  return { calls, panel, finish, review, invalid, frozen };
}

function expectWindowedMetadata(calls: Call[]) {
  // Allow a generous viewport around the current photo. Neither the old
  // 5,000-row warmup nor a full metadata request per ID should fit this budget.
  const listed = calls
    .filter(({ command }) => command === 'asset.list')
    .reduce((sum, { params }) => sum + Number(params.limit ?? 200), 0);
  expect(listed).toBeLessThanOrEqual(1000);
  expect(calls.filter(({ command }) => command === 'asset.get').length).toBeLessThan(25);
  expect(calls.filter(({ command }) => command === 'asset.ids')).toHaveLength(1);
}

test('a 9,042-photo frozen pass counts and reviews the last two flags without loading the whole catalog', async ({
  page,
}) => {
  const { calls, panel, finish, review, invalid, frozen } = await frozenQueue(page);
  await expect(panel.locator('.count-pick')).toHaveText('1 留用');
  const summary = calls.filter(({ command }) => command === 'asset.cull_marks');
  expect(summary.every(({ params }) => !params.include_items)).toBe(true);
  const checked = new Set(summary.flatMap(({ params }) => params.ids as string[]));
  expect(checked.has(pick) && checked.has(reject)).toBe(true);
  // A viewport row already carrying a flag need not be queried twice.
  for (const { command, params } of calls) {
    if (command === 'asset.get') checked.add(String(params.id));
    if (command === 'asset.list') {
      const start = Number(params.offset ?? 0);
      for (const id of frozen.slice(start, start + Number(params.limit ?? 200))) checked.add(id);
    }
  }
  expect(frozen.filter((id) => !checked.has(id)).slice(0, 5)).toEqual([]);
  expectWindowedMetadata(calls);

  await finish.click();
  for (const [title, id] of [
    ['留用 1 张', pick],
    ['淘汰 1 张', reject],
  ]) {
    const column = review.locator('.review-col').filter({ hasText: title });
    await expect(column.locator('.thumbnail')).toHaveAttribute('data-asset-id', id);
  }
  expect(invalid).toEqual([]);
  expectWindowedMetadata(calls);
});

test('a failed final review batch cannot expose partial export or trash actions and can be retried', async ({
  page,
}) => {
  const { calls, panel, finish, review, invalid } = await frozenQueue(page, true);
  await expect(panel.locator('.count-pick')).toHaveText(/1,?001 留用/);
  await finish.click();
  const retry = page.getByRole('button', { name: '重试核对' });
  await expect(retry).toBeVisible();
  await expect(
    review.getByRole('button', { name: /导出|移到废纸篓|确认移走/, disabled: false }),
  ).toHaveCount(0);
  expect(calls.some(({ command }) => /^(asset\.trash|asset\.export)/.test(command))).toBe(false);
  await retry.click();
  await expect(review).toContainText(/留用 1,?001 张/);
  await expect(review).toContainText('淘汰 1 张');
  await expect(review.locator(`[data-asset-id="${reject}"]`)).toBeVisible();
  await expect(review.getByRole('button', { name: /导出成片/ })).toBeEnabled();
  await expect(review.getByRole('button', { name: '移到废纸篓…' })).toBeEnabled();
  await expect(retry).toBeHidden();
  expect(invalid).toEqual([]);
  expectWindowedMetadata(calls);
});
