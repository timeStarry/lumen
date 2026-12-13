import { expect, test, type Page } from '@playwright/test';
import { nav } from './manager-fixture';
import { fixture, library } from './viewer-fixture';
import { mountain, workFixture } from './work-fixture';

const scope = { workflow_id: 'work-a', folder: '秋/山坡' };
const windowContext = (mode: 'view' | 'cull', pair = false) => ({
  asset_id: 'photo-2',
  asset_ids: ['photo-2', 'photo-3'],
  mode,
  queue: {
    library_id: library.id,
    options: scope,
    ...(pair ? { replace_representative_id: 'photo-1' } : {}),
  },
});

function held() {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { gate, release };
}

async function separateViewer(
  page: Page,
  mode: 'view' | 'cull',
  snapshot: { result?: unknown; error?: unknown },
  pair = false,
) {
  const { assets, calls } = await fixture(page);
  const pending = held();
  const requests: string[] = [];
  const scopes: Record<string, unknown>[] = [];
  page.on('request', (request) => {
    if (new URL(request.url()).hostname === 'neb.localhost') requests.push(request.url());
  });
  await page.route('**/__culling_rpc', async (route) => {
    const { command, params } = route.request().postDataJSON();
    if (command === '$native/viewer_context')
      return route.fulfill({ json: { result: windowContext(mode, pair) } });
    if (command === 'asset.ids') {
      scopes.push(params);
      await pending.gate;
      return route.fulfill({ json: snapshot });
    }
    await route.fallback();
  });
  await page.goto('/?viewer=1');
  return { assets, calls, requests, scopes, release: pending.release };
}

for (const mode of ['view', 'cull'] as const) {
  test(`a work ${mode} waits for membership before showing or marking the requested photo`, async ({
    page,
  }) => {
    const { calls, assets, requests, scopes, release } = await separateViewer(page, mode, {
      result: { ids: ['photo-1', 'photo-2'], total: 2 },
    });
    try {
      await expect(page.getByText('正在核实工作范围…')).toBeVisible();
      await page.keyboard.press('ArrowRight');
      await page.keyboard.press('4');
      await expect(page.getByTestId('hud')).toContainText('请稍后再标记');
      await expect(page.locator('.viewer-filename')).not.toContainText('Frame');
      expect(calls.some((call) => call.command.startsWith('asset.'))).toBe(false);
      expect(requests).toEqual([]);
      expect(scopes).toEqual([{ ...scope, library_id: library.id }]);
    } finally {
      release();
    }
    await expect(page.locator('.viewer-filename')).toContainText('Frame-2.png');
    expect(assets.get('photo-2')!.rating).toBe(0);
    await page.keyboard.press('4');
    await expect.poll(() => assets.get('photo-2')!.rating).toBe(4);
    expect(assets.get('photo-3')!.rating).toBe(0);
  });
}

for (const [reason, snapshot, expected, pair] of [
  ['removed seed', { result: { ids: ['photo-3'], total: 1 } }, /不在当前工作范围/, false],
  [
    'rebound source',
    { error: { code: 'E_CONFLICT', message: 'stale' } },
    /无法核实工作范围/,
    false,
  ],
  ['incomplete response', { result: { ids: ['photo-2'], total: 2 } }, /无法核实工作范围/, false],
  [
    'changed RAW companion',
    { result: { ids: ['photo-1'], total: 1, companions: { 'photo-1': 'photo-3' } } },
    /不在当前工作范围/,
    true,
  ],
] as const) {
  test(`work viewer blocks ${reason} without falling back to a seed or a page`, async ({
    page,
  }) => {
    const { calls, requests, release } = await separateViewer(page, 'view', snapshot, pair);
    release();
    await expect(page.getByRole('alert')).toContainText(expected);
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('p');
    await page.keyboard.press('Control+Backspace');
    await page.getByRole('button', { name: '关闭查看器', exact: true }).click();
    await expect
      .poll(() => calls.some((c) => c.command === '$native/plugin:window|close'))
      .toBe(true);
    expect(calls.some((call) => call.command.startsWith('asset.'))).toBe(false);
    expect(requests).toEqual([]);
  });
}

test('a verified RAW companion occupies its representative slot in the frozen work queue', async ({
  page,
}) => {
  const { scopes, release } = await separateViewer(
    page,
    'view',
    {
      result: { ids: ['photo-1', 'photo-3'], total: 2, companions: { 'photo-1': 'photo-2' } },
    },
    true,
  );
  release();
  await expect(page.locator('.viewer-filename')).toContainText('Frame-2.png');
  expect(scopes[0]).toEqual({ ...scope, library_id: library.id, include_companions: true });
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.viewer-filename')).toContainText('Frame-3.png');
});

test('an embedded stale cover never becomes the active photograph even when the grid knows it', async ({
  page,
}) => {
  const { gate, release } = held();
  const snapshots: Record<string, unknown>[] = [];
  const { calls } = await workFixture(page, [mountain], async (call) => {
    if (call.command === 'asset.ids' && call.params.workflow_id) {
      snapshots.push(call.params);
      await gate;
      return { ids: ['frame-0'], total: 1 };
    }
  });
  await nav(page, '工作流').click();
  await page.locator('.wf-contact button').last().click();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  try {
    await expect(viewer.getByText('正在核实工作范围…')).toBeVisible();
    await page.keyboard.press('p');
    await expect(viewer.locator('.photo-wrap, .photo-placeholder')).toHaveCount(0);
    await expect(viewer.locator('.viewer-filename')).not.toContainText('Frame-11');
    expect(snapshots[0]).toMatchObject({ workflow_id: mountain.id, folder: mountain.folder });
  } finally {
    release();
  }
  await expect(viewer.getByRole('alert')).toContainText('不在当前工作范围');
  await viewer.getByRole('button', { name: '返回图片库重新选择', exact: true }).click();
  await expect(viewer).toHaveCount(0);
  expect(calls.some((c) => c.command === 'asset.mark_batch')).toBe(false);
  expect(calls.some((c) => c.command === 'asset.get' && c.params.id === 'frame-11')).toBe(false);
});

test('closing an embedded work while checking membership discards its late snapshot', async ({
  page,
}) => {
  const { gate, release } = held();
  const { calls } = await workFixture(page, [mountain], async (call) => {
    if (call.command === 'asset.ids' && call.params.workflow_id) {
      await gate;
      return { ids: ['frame-11'], total: 1 };
    }
  });
  await nav(page, '工作流').click();
  await page.locator('.wf-contact button').last().click();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  const reply = page.waitForResponse(
    (response) =>
      response.url().endsWith('/__management_rpc') &&
      response.request().postDataJSON().command === 'asset.ids',
  );
  try {
    await expect(viewer.getByText('正在核实工作范围…')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(viewer).toHaveCount(0);
  } finally {
    release();
  }
  await (await reply).finished();
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
  await expect(viewer).toHaveCount(0);
  expect(calls.some((c) => c.command === 'asset.get' && c.params.id === 'frame-11')).toBe(false);
});
