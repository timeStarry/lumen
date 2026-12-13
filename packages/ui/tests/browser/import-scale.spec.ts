import { expect, test } from '@playwright/test';
import { fixture } from './manager-fixture';
import { openCard, plan, run } from './import-fixture';

test('import at small desktop sizes keeps independent columns and a reachable action', async ({
  page,
}) => {
  const images = Array.from(
    { length: 80 },
    (_, i) => '旅行中拍摄的长文件名'.repeat(6) + i + '.jpg',
  );
  await fixture(page, (call) => {
    if (call.command === 'import.plan') return plan('multi', String(call.params.source), images);
  });
  await openCard(page);
  await expect(run(page)).toBeEnabled();
  await page.getByRole('button', { name: '高级整理规则' }).click();
  for (const [width, height] of [
    [960, 600],
    [720, 600],
    [1024, 700],
    [1440, 900],
  ]) {
    await page.setViewportSize({ width, height });
    await run(page).click({ trial: true });
    const list = page.locator('.import-workbench .nl-split-main');
    await list.evaluate((el) => {
      el.scrollTop = el.scrollHeight;
    });
    await expect(page.locator('.import-item-name').last()).toHaveText(images.at(-1)!);
    await expect(page.locator('.import-item-name').last()).toBeInViewport();
    const state = await page.locator('.import-workbench').evaluate((root) => {
      const rect = (cls: string) => root.querySelector(cls)!.getBoundingClientRect();
      const main = rect('.nl-split-main'),
        side = rect('.nl-split-aside'),
        ops = rect('.nl-split-aside-foot');
      const overflows = Array.from(
        root.querySelectorAll('.nl-split-main,.nl-split-aside-body,.nl-split-aside-foot'),
      )
        .filter((el) => el.scrollWidth > el.clientWidth + 1)
        .map((el) => el.className);
      return {
        columns: main.right <= side.left + 1,
        footer: ops.bottom <= innerHeight + 1 && ops.right <= innerWidth + 1 && ops.height > 0,
        outerScroll:
          root.scrollHeight > root.clientHeight + 1 ||
          document.documentElement.scrollHeight > innerHeight + 1,
        overflows,
      };
    });
    expect(state, String(width)).toEqual({
      columns: true,
      footer: true,
      outerScroll: false,
      overflows: [],
    });
  }
  expect(await page.locator('.import-item-card').count()).toBeLessThan(32);
  const last = page.locator('.import-item-card').last().getByRole('checkbox');
  await last.focus();
  await page.keyboard.press('Space');
  await expect(run(page)).toContainText('79 项');
  await expect(page.getByRole('checkbox', { name: '选择 2026-10-22' })).toHaveJSProperty(
    'indeterminate',
    true,
  );
  await expect(page.locator('.import-day-toggle')).toContainText('已选 79/80 项');
  await page.getByRole('button', { name: '收起', exact: true }).click();
  await expect(page.locator('.import-item-card')).toHaveCount(0);
  await page.getByRole('button', { name: '展开', exact: true }).click();
  await expect(page.locator('.import-item-name').first()).toHaveText(images[0]);
});

test('a ten-thousand-item review bounds both visible days and individual file rows', async ({
  page,
}) => {
  await fixture(page, (call) => {
    if (call.command !== 'import.plan') return;
    const p = plan(
      'large',
      String(call.params.source),
      Array.from({ length: 10000 }, (_, i) => 'IMG_' + i + '.jpg'),
    );
    p.items.forEach((item, i) => {
      item.relative_path = '2026-11-' + String((i % 25) + 1).padStart(2, '0') + '/' + i + '.jpg';
    });
    return p;
  });
  await openCard(page);
  await expect(run(page)).toContainText('10000 项');
  await expect(page.locator('.import-item-name').first()).toHaveText('24.jpg');
  expect(await page.locator('.import-item-card').count()).toBeLessThan(32);
  const list = page.locator('.import-workbench .nl-split-main');
  const stop = page.locator('.import-item-card input[tabindex="0"]');
  const focusedRow = page.locator('.import-item-card:focus-within .import-item-name');
  await expect(stop).toHaveCount(1);
  await stop.focus();
  await page.keyboard.press('ArrowDown');
  await expect(focusedRow).toHaveText('49.jpg');
  await page.keyboard.press('PageDown');
  await expect(focusedRow).toHaveCount(1);
  await expect(focusedRow).not.toHaveText('49.jpg');
  await page.keyboard.press('PageUp');
  await expect(focusedRow).toHaveText('49.jpg');
  await page.keyboard.press('End');
  await expect(focusedRow).toHaveText('9975.jpg');
  await expect(stop).toBeInViewport();
  await expect(stop).toHaveCount(1);
  await page.keyboard.press('Space');
  await expect(run(page)).toContainText('9999 项');
  await page.keyboard.press('Space');
  await page.keyboard.press('Home');
  await expect(focusedRow).toHaveText('24.jpg');
  await expect(stop).toBeInViewport();
  await page.keyboard.press('Tab');
  await expect(focusedRow).toHaveCount(0);
  await list.evaluate((el) => {
    el.scrollTop = el.scrollHeight / 2;
  });
  await expect(page.locator('.import-day-toggle b').first()).toHaveText('2026-11-13');
  await list.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await expect(page.locator('.import-item-name').last()).toHaveText('9975.jpg');
  await expect(page.locator('.import-item-name').last()).toBeInViewport();
  expect(await page.locator('.import-item-card').count()).toBeLessThan(32);
  await page.getByRole('checkbox', { name: '选择 2026-11-01' }).click();
  await expect(run(page)).toContainText('9600 项');
  await list.evaluate((el) => {
    el.scrollTop = 0;
  });
  await expect(page.locator('.import-item-name').first()).toHaveText('24.jpg');
  await list.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await expect(page.locator('.import-item-card').last().getByRole('checkbox')).not.toBeChecked();
  await page.getByRole('button', { name: '取消全选' }).click();
  await expect(run(page)).toBeDisabled();
  await page.getByRole('button', { name: '全选待导入' }).click();
  await expect(run(page)).toBeEnabled();
  const tab = page.getByRole('tab', { name: /全部 10000/ });
  await tab.focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('tab', { name: /待导入 10000/ })).toBeFocused();
  await expect(page.locator('.import-item-name').first()).toHaveText('24.jpg');
  await page.keyboard.press('ArrowRight');
  await expect(page.getByText('没有符合条件的文件')).toBeVisible();
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator('.import-item-name').first()).toHaveText('24.jpg');
});
