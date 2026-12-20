import { expect, test, type Page } from '@playwright/test';
import { fixture } from './viewer-fixture';

type Runtime = Window & {
  __requestViewerClose: () => Promise<void>;
  __pendingClose?: Promise<void>;
};

async function startClose(page: Page) {
  await page.evaluate(() => {
    const runtime = window as unknown as Runtime;
    runtime.__pendingClose = runtime.__requestViewerClose();
  });
}

const finishClose = (page: Page) =>
  page.evaluate(() => (window as unknown as Runtime).__pendingClose);

function gate() {
  let release!: () => void;
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { wait, release };
}

test('a close during a move leaves the new undo receipt visible until the next close', async ({
  page,
}) => {
  const { calls } = await fixture(page);
  const gateMove = gate();
  let moving = false;
  const destroyed = () => calls.filter((call) => call.command === '$native/plugin:window|destroy');
  await page.route('**/__culling_rpc', async (route) => {
    if (route.request().postDataJSON().command === 'asset.trash') {
      moving = true;
      await gateMove.wait;
    }
    await route.fallback();
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  try {
    await page.keyboard.press('Control+Delete');
    await expect.poll(() => moving).toBe(true);
    await startClose(page);
  } finally {
    gateMove.release();
  }
  await finishClose(page);
  await expect(page.getByRole('button', { name: /^撤销/ })).toBeVisible();
  expect(destroyed()).toHaveLength(0);
  await startClose(page);
  await finishClose(page);
  expect(destroyed()).toHaveLength(1);
});

test('native close waits for the move and an immediate restore, retaining a failed undo', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page);
  const move = gate();
  const restore = gate();
  let moving = false;
  let restoring = false;
  const destroyed = () => calls.filter((call) => call.command === '$native/plugin:window|destroy');
  await page.route('**/__culling_rpc', async (route) => {
    const { command } = route.request().postDataJSON();
    if (command === 'asset.trash') {
      moving = true;
      await move.wait;
    }
    if (command === 'asset.restore' && !restoring) {
      restoring = true;
      await restore.wait;
      return route.fulfill({
        json: { result: { restored: [], failed: [{ id: 'photo-1', message: '位置已占用' }] } },
      });
    }
    await route.fallback();
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  try {
    await page.keyboard.press('Control+Delete');
    await expect.poll(() => moving).toBe(true);
    await page.keyboard.press('Control+z');
    await startClose(page);
    expect(destroyed()).toHaveLength(0);
    move.release();
    await expect.poll(() => restoring).toBe(true);
    expect(destroyed()).toHaveLength(0);
  } finally {
    move.release();
    restore.release();
  }
  await finishClose(page);
  await expect(page.getByRole('alert')).toContainText('位置已占用');
  await expect(page.getByRole('button', { name: '重试撤销' })).toBeVisible();
  expect(destroyed()).toHaveLength(0);
  await page.keyboard.press('Control+z');
  await expect.poll(() => assets.has('photo-1')).toBe(true);
  await startClose(page);
  await finishClose(page);
  expect(destroyed()).toHaveLength(1);
});

test('native close keeps a failed edit and retries the same draft before destroying the window', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page);
  const save = gate();
  const writes: unknown[] = [];
  const destroyed = () => calls.filter((call) => call.command === '$native/plugin:window|destroy');
  await page.route('**/__culling_rpc', async (route) => {
    const { command, params } = route.request().postDataJSON();
    if (command !== 'edit.set') return route.fallback();
    writes.push(params);
    if (writes.length === 1) {
      await save.wait;
      return route.fulfill({ json: { error: { code: 'E_IO', message: '无法保存配方' } } });
    }
    return route.fulfill({ json: { result: { ...assets.get(params.id), edit: params.recipe } } });
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('Shift+C');
  await page.keyboard.press('e');
  const editor = page.getByTestId('edit-panel');
  const exposure = editor.getByLabel('曝光');
  try {
    await exposure.fill('1.2');
    await expect(editor).toContainText('+1.20 EV');
    await startClose(page);
    await expect.poll(() => writes.length).toBe(1);
    expect(destroyed()).toHaveLength(0);
  } finally {
    save.release();
  }
  await finishClose(page);
  await expect(page.locator('.viewer-alert.error')).toContainText('无法保存配方');
  await expect(editor).toContainText('+1.20 EV');
  expect(destroyed()).toHaveLength(0);
  await startClose(page);
  await finishClose(page);
  expect(writes).toHaveLength(2);
  expect(writes[1]).toEqual(writes[0]);
  expect(destroyed()).toHaveLength(1);
});

test('standalone toolbar close also stays open after an edit failure', async ({ page }) => {
  const { calls } = await fixture(page);
  await page.route('**/__culling_rpc', async (route) => {
    if (route.request().postDataJSON().command !== 'edit.set') return route.fallback();
    return route.fulfill({ json: { error: { code: 'E_IO', message: '配方写入失败' } } });
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 3');
  await page.keyboard.press('Shift+C');
  await page.keyboard.press('e');
  const panel = page.getByTestId('edit-panel');
  await panel.getByLabel('曝光').fill('0.8');
  await page.getByRole('button', { name: '关闭查看器（Esc）' }).click();
  await expect(page.locator('.viewer-alert.error')).toContainText('配方写入失败');
  await expect(panel).toBeVisible();
  expect(calls.some((call) => call.command === '$native/plugin:window|close')).toBe(false);
});

test('non-library standalone viewer closes cleanly via toolbar and native close under viewer capability ACL', async ({
  page,
}) => {
  const { calls } = await fixture(page, { fromFile: true });
  const closed = () => calls.filter((call) => call.command === '$native/plugin:window|close');
  const destroyed = () => calls.filter((call) => call.command === '$native/plugin:window|destroy');

  await page.goto('/?viewer=1');
  await expect(page.locator('.viewer-banner')).toContainText('不在图片库中');

  // Toolbar × invokes plugin:window|close, then OS delivers close-requested which calls plugin:window|destroy.
  await page.getByRole('button', { name: '关闭查看器（Esc）' }).click();
  await expect.poll(() => closed().length).toBe(1);
  await startClose(page);
  await finishClose(page);
  expect(destroyed()).toHaveLength(1);
});
