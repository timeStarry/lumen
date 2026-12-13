import { expect, test } from '@playwright/test';
import { fixture, nav, local, photo, type Call } from './manager-fixture';
import { applyBrowserMarks } from '../../src/library/marks';

test('viewer window choice covers enter, culling and a one-time menu override, including after restart', async ({
  page,
}) => {
  const calls = await fixture(page, (call) =>
    call.command === '$native/open_viewer' ? 'preview' : undefined,
  );
  await nav(page, '设置').click();
  await page
    .locator('.settings-nav')
    .getByRole('button', { name: '浏览与选片', exact: true })
    .click();
  const toggle = page.getByRole('switch', { name: '在独立窗口中查看照片' });
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();
  await nav(page, '图片库').click();
  await expect.poll(() => page.evaluate(() => location.hash)).toBe('');
  await nav(page, '设置').click();
  await expect(toggle).toBeChecked();
  await nav(page, '图片库').click();
  const thumb = page.locator('.thumbnail').first();
  const opened = () => calls.filter((call) => call.command === '$native/open_viewer');
  await thumb.press('Enter');
  await expect.poll(() => opened().length).toBe(1);
  await thumb.click({ button: 'right' });
  await page.getByRole('menuitem', { name: '在当前窗口中打开' }).click();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await viewer.waitFor({ state: 'visible' });
  await expect(viewer).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(viewer).toHaveCount(0);
  await expect(thumb).toBeVisible();
  await page.getByRole('tab', { name: '选片', exact: true }).click();
  await expect
    .poll(() => opened().at(-1)?.params)
    .toMatchObject({
      mode: 'cull',
      queue: { library_id: local.id },
    });
  await page.reload();
  await expect(thumb).toBeVisible();
  await thumb.dblclick();
  await expect.poll(() => opened().length).toBe(3);
  await expect(viewer).toHaveCount(0);
});

test('separate pages share confirmed marks and undo one field without losing the other', async ({
  page,
  context,
}) => {
  const stored = { ...photo };
  const service = (call: Call) => {
    if (call.command === 'asset.get') return stored;
    if (call.command === 'asset.list') return { items: [stored], total: 1 };
    if (call.command === 'asset.mark_batch') return applyBrowserMarks([stored], call.params);
  };
  const manager = await fixture(page, service);
  const tile = page.locator('.thumbnail.tile').first();
  await tile.waitFor();
  const second = await context.newPage();
  try {
    const viewer = await fixture(second, service);
    // Only relay the Tauri event. Manager → viewer uses the real browser BroadcastChannel.
    await second.exposeFunction('relayToManager', async (event: string, payload: unknown) => {
      await page.evaluate(
        ({ event, payload }) => {
          const target = window as unknown as {
            __emitTauriEvent: (name: string, value: unknown) => void;
          };
          target.__emitTauriEvent(event, payload);
        },
        { event, payload },
      );
    });
    await second.goto('/?viewer=1');
    await second.locator('.main-photo').waitFor();
    await second.evaluate(() => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
        };
        relayToManager: (event: string, payload: unknown) => Promise<void>;
      };
      const invoke = host.__TAURI_INTERNALS__.invoke;
      host.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
        if (cmd === 'plugin:event|emit' && args.event === 'asset-updated')
          await host.relayToManager(args.event, args.payload);
        return invoke(cmd, args);
      };
    });
    await second.keyboard.press('i');
    const four = second.getByRole('button', { name: '评为 4 星' });
    await expect(four).toHaveAttribute('aria-pressed', 'false');
    await page.bringToFront();
    await tile.click();
    const reads = () => manager.filter((call) => call.command === 'asset.list').length;
    const initial = reads();
    await page.keyboard.press('4');
    await expect.poll(() => stored.rating).toBe(4);
    await second.bringToFront();
    await expect(four).toHaveAttribute('aria-pressed', 'true');
    await second.keyboard.press('p');
    await expect.poll(() => stored.flag).toBe('pick');
    await page.bringToFront();
    await expect(tile).toHaveClass(/flag-pick/);
    await expect(tile).toHaveAttribute('aria-label', /4 星/);
    await page.keyboard.press('Control+z');
    await expect.poll(() => stored.rating).toBe(0);
    await second.bringToFront();
    await expect(four).toHaveAttribute('aria-pressed', 'false');
    expect(stored.flag).toBe('pick');
    await second.keyboard.press('Control+z');
    await expect.poll(() => stored.flag).toBe('none');
    await page.bringToFront();
    await expect(tile).not.toHaveClass(/flag-pick/);
    await expect(tile).toHaveAttribute('aria-label', /0 星/);
    expect(reads()).toBe(initial);
    expect(viewer.filter((call) => call.command === 'asset.mark_batch')).toHaveLength(2);
  } finally {
    await second.close();
  }
});
