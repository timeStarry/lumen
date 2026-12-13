import { expect, test } from '@playwright/test';
import { selectChoice } from './fixtures';
import { fixture } from './manager-fixture';
import { KEYS } from '../../src/keymap';

for (const size of [
  { width: 960, height: 600 },
  { width: 1440, height: 900 },
])
  test(`no window-level or nested scrollbar at ${size.width}×${size.height} in any workspace`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await page.goto('/');
    const nav = page.getByRole('navigation', { name: '主导航' });
    for (const [name, selector] of [
      ['图片库', '.collection-scroll'],
      ['位置', '.storage-workspace'],
      ['导入', '.import-workspace'],
      ['设置', '.settings-workspace'],
    ]) {
      await nav.getByRole('button', { name, exact: true }).click();
      // Wait for the lazy workspace's real root. The temporary loading shell
      // has no scrollable content and must never satisfy this layout check.
      await page.locator(selector).waitFor({ state: 'visible' });
      const overflow = await page.evaluate(() => {
        const root = document.scrollingElement!;
        const scrollers = Array.from(document.querySelectorAll('body *')).filter(
          (el) =>
            el.clientHeight > 0 &&
            el.scrollHeight > el.clientHeight + 1 &&
            ['auto', 'scroll'].includes(getComputedStyle(el).overflowY),
        );
        // Adjacent panels scroll independently. A nested scroll steals the
        // wheel once the inner panel reaches its boundary.
        const nested = scrollers
          .filter((el) => scrollers.some((outer) => outer !== el && outer.contains(el)))
          .map((el) => el.className || el.nodeName);
        return {
          vertical: root.scrollHeight - window.innerHeight,
          horizontal: root.scrollWidth - window.innerWidth,
          body: getComputedStyle(document.body).overflow,
          nested,
        };
      });
      expect(overflow.body, name).toBe('hidden');
      expect(overflow.nested, name).toEqual([]);
      expect(overflow.vertical, name).toBeLessThanOrEqual(0);
      expect(overflow.horizontal, name).toBeLessThanOrEqual(0);
    }
  });

test('photo status buttons share the visible, accessible and tooltip shortcuts', async ({
  page,
}) => {
  await fixture(page);
  const bar = page.getByRole('group', { name: '当前照片' });
  await expect(page.locator('.thumbnail').first()).toBeVisible();
  await expect(bar).toHaveCount(0);
  await page.locator('.thumbnail').first().click();
  await expect(bar).toBeVisible();
  for (const [name, key] of [
    ['留用当前照片', KEYS.pick],
    ['淘汰当前照片', KEYS.reject],
    ['预览当前照片', KEYS.quickPreview],
  ]) {
    const button = bar.getByRole('button', { name });
    await expect(button).toHaveAttribute('aria-keyshortcuts', key);
    await expect(button.locator('kbd')).toHaveText(key);
    await button.hover();
    const hint = page.getByRole('tooltip');
    await expect(hint).toContainText(name);
    await expect(hint.locator('kbd')).toHaveText(key);
  }
});

test('the WebView context menu is suppressed except in text fields', async ({ page }) => {
  await page.goto('/');
  const prevented = (selector: string) =>
    page
      .locator(selector)
      .first()
      .evaluate((element) => {
        const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true });
        element.dispatchEvent(event);
        return event.defaultPrevented;
      });
  expect(await prevented('.nl-rail')).toBe(true);
  expect(await prevented('main')).toBe(true);
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '设置', exact: true })
    .click();
  await page.locator('body').evaluate(() => {
    const input = document.createElement('input');
    input.id = 'probe-input';
    document.querySelector('main')!.append(input);
  });
  expect(await prevented('#probe-input')).toBe(false);
});

test('interface text is not selectable while paths and inputs are', async ({ page }) => {
  await page.goto('/');
  const selectable = (selector: string) =>
    page
      .locator(selector)
      .first()
      .evaluate((element) => getComputedStyle(element).userSelect);
  expect(await selectable('.nl-rail')).toBe('none');
  expect(await selectable('main')).toBe('none');
  await page.locator('body').evaluate(() => {
    const code = document.createElement('code');
    code.id = 'probe-code';
    code.textContent = '/Volumes/SD/DCIM';
    document.querySelector('main')!.append(code);
  });
  expect(await selectable('#probe-code')).toBe('text');
});

test('the motion preference applies at once, persists and syncs to other windows', async ({
  page,
  context,
}) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '设置', exact: true })
    .click();
  const second = await context.newPage();
  await second.goto('/');
  await selectChoice(page.getByLabel('界面动效'), 'full');
  // An explicit choice wins over the OS setting.
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'full');
  await expect(second.locator('html')).toHaveAttribute('data-motion', 'full');
  const duration = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue('--nl-d-base').trim(),
  );
  expect(duration).toBe('180ms');
  await selectChoice(page.getByLabel('界面动效'), 'standard');
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'standard');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'standard');
  await second.close();
});
