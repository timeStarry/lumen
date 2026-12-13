import { expect, test } from '@playwright/test';
import { selectChoice } from './fixtures';

test('default library sort preference and video format filtering & stage', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');

  // 1. Configure default library sort in Settings -> 浏览与选片 to Filename · Ascending.
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '设置', exact: true })
    .click();
  await page
    .getByRole('navigation', { name: '设置导航' })
    .getByRole('button', { name: '浏览与选片', exact: true })
    .click();

  await selectChoice(page.locator('#library-default-sort'), 'filename');
  await selectChoice(page.getByLabel('默认排序方向'), 'asc');

  // Navigate back to Library; entering the library applies the configured default sort.
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '图片库', exact: true })
    .click();

  const pngBase64 = await page.evaluate(() => {
    const canvas = document.createElement('canvas');
    canvas.width = 320;
    canvas.height = 240;
    const ctx = canvas.getContext('2d')!;
    ctx.fillStyle = '#4c78a8';
    ctx.fillRect(0, 0, 320, 240);
    return canvas.toDataURL('image/png').split(',')[1];
  });
  // Deterministic 1054-byte 64×48 VP9 WebM fixture so headless Chromium/Edge never flakes on MediaRecorder under CPU load.
  const webmBase64 =
    'GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQRChYECGFOAZwH/////////FUmpZpkq17GDD0JATYCGQ2hyb21lV0GGQ2hyb21lFlSua7yuuteBAXPFhwzcnyy8TxKDgQFV7oEBhoVWX1ZQOeCdsIFAuoEwU8CBAVWwkFWxgQFVuYECVbqBDVW7gQEfQ7Z1Af/////////ngQCgQMqh14EAAACCSYNCUAPwAvYGOCQcGDoAACBAAGtD/+WNOU8C4m2F3FTj3a2BTBk561qExf/laTlPAuJthdxU492tgUwZOetahMAAv////4Mc/////txR0eHRAHWh7qbs7oEBpeeCSYNCAAPwAvYGOCQcGDoAACBAAGxb///bb1WZA/gBJFE6okJMnEOY0gR4zaRwP/YHHtFLXOBkjKCtosC///xIEidmzqq8NZlbM88toro6aGvvjmsGDJColB3OFbFN4o7oUQWHsDIAoMahqIEAXACGAECS8KEggAAMcAAAcw9b/YoAAD////Ii/////vWBDMWlMAB1oZamlO6BAaWPhgBAkpwoSCAAA3AAAFRw+4EAoLShloEBFQCGAECSnChJgAADcAAAejySwAB1oZamlO6BAaWPhgBAkpwoSYAAA3AAAFRw+4FcoLShlYEBcgCGAECSnChIYAADcAAAezHFQHWhlqaU7oEBpY+GAECSnChIYAADcAAAVHD7ggEVoLShlYEBmACGAECSnCRHgAADcAAAeizagHWhlqaU7oEBpY+GAECSnCRHgAADcAAAVHD7ggFyoMehqIEB0ACGAECS8JEbAAAMcAAAcw9b/tCAAB////5Qv////8pIQzFpTAB1oZamlO6BAaWPhgBAkpwkRsAAA3AAAFRw+4IBmKC0oZWBAi0AhgBAkpwgRkAAA3AAAHsxxUB1oZamlO6BAaWPhgBAkpwgRkAAA3AAAFRw+4IB0KDIoamBAosAhgBAkvCBFwAADHAAAHMPW/87gAAH////8Yq/////1cZDMWlMAHWhlqaU7oEBpY+GAECSnCBFwAADcAAAVHD7ggItoLShlYEC6ACGAECSnCBFQAADcAAAezHFQHWhlqaU7oEBpY+GAECSnCBFQAADcAAAVHD7ggKLoMihqYEDRACGAECS8IETgAAMcAAAcw9b/4AAAAf////0GV/////viRDMWlMAdaGWppTugQGlj4YAQJKcIETgAANwAABUcPuCAuigtKGVgQOgAIYAQJKcHERgAANwAAB7McVAdaGWppTugQGlj4YAQJKcHERgAANwAABUcPuCA0SgyKGpgQP+AIYAQJLwcRAAAAxwAABzD1v/t8AAA/////tO7/////lxCGYtKYB1oZamlO6BAaWPhgBAkpwcRAAAA3AAAFRw+4IDoA==';

  // Load two photos (`zulu.png`, `alpha.png`) plus one playable `.webm` video clip.
  await page.getByLabel('选择浏览器演示图片').setInputFiles([
    {
      name: 'zulu.png',
      mimeType: 'image/png',
      buffer: Buffer.from(pngBase64, 'base64'),
    },
    {
      name: 'alpha.png',
      mimeType: 'image/png',
      buffer: Buffer.from(pngBase64, 'base64'),
    },
    {
      name: 'clip-mid.webm',
      mimeType: 'video/webm',
      buffer: Buffer.from(webmBase64, 'base64'),
    },
  ]);

  const tiles = page.locator('button.thumbnail.tile');
  await expect(tiles).toHaveCount(3);
  // Alphabetical ascending: alpha.png -> clip-mid.webm -> zulu.png
  await expect(tiles.nth(0)).toHaveAttribute('aria-label', /alpha\.png/);
  await expect(tiles.nth(1)).toHaveAttribute('aria-label', /clip-mid\.webm/);
  await expect(tiles.nth(2)).toHaveAttribute('aria-label', /zulu\.png/);

  // Video tile displays the video badge.
  await expect(tiles.nth(1).locator('.video-badge')).toBeVisible();

  // Temporarily flip toolbar sort direction to Descending, then verify Reset View restores Filename · Asc.
  await page.getByRole('button', { name: /排序方向：升序/ }).click();
  await expect(tiles.nth(0)).toHaveAttribute('aria-label', /zulu\.png/);

  // Narrow viewport so `显示选项` popover appears, then click `重置视图`.
  await page.setViewportSize({ width: 980, height: 800 });
  await page.getByRole('button', { name: /显示选项/ }).click();
  await page.getByRole('button', { name: '重置视图' }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(tiles.nth(0)).toHaveAttribute('aria-label', /alpha\.png/);

  // 2. Filter by Video (`视频`) and Photo-only (`仅照片`).
  await page.locator('button.filter-toggle').click();
  const filterGroup = page.getByRole('group', { name: '筛选条件' });
  await expect(filterGroup).toBeVisible();

  await selectChoice(filterGroup.getByLabel('文件格式筛选'), 'video');
  await expect(tiles).toHaveCount(1);
  await expect(tiles.nth(0)).toHaveAttribute('aria-label', /clip-mid\.webm/);

  await selectChoice(filterGroup.getByLabel('文件格式筛选'), 'photo');
  await expect(tiles).toHaveCount(2);
  await expect(page.getByRole('button', { name: /clip-mid\.webm/ })).toHaveCount(0);

  await filterGroup.getByRole('button', { name: '清除全部' }).click();
  await expect(tiles).toHaveCount(3);

  // 3. Open photo first, then step right (`→`) to video: verify custom darkroom controls & zero corner jump.
  await page.getByRole('button', { name: /alpha\.png/ }).dblclick();
  await expect(page.locator('.viewer-overlay .photo-stage')).toBeVisible();
  const photoTlTop = await page
    .locator('.viewer-overlay .nl-overlay-corner--tl')
    .evaluate((el) => parseFloat(getComputedStyle(el).top));

  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.viewer-overlay .video-stage')).toBeVisible();
  await expect(page.locator('.viewer-overlay .nl-widget-hist')).toHaveCount(0);

  const videoEl = page.locator('.viewer-overlay video.video-stage-player');
  await expect(videoEl).toBeVisible();
  await expect(videoEl).not.toHaveAttribute('controls');
  await expect(videoEl).not.toHaveAttribute('poster');

  // Crisp vector center play button appears before first play, then hides once played/paused.
  const heroPlay = page.locator('.viewer-overlay button.nl-video-hero-play');
  await expect(heroPlay).toBeVisible();
  await heroPlay.click();
  await expect(heroPlay).toHaveCount(0);
  await page.keyboard.press(' ');
  await expect.poll(() => videoEl.evaluate((el: HTMLVideoElement) => el.paused)).toBe(true);
  await expect(heroPlay).toHaveCount(0);
  await expect(videoEl).toBeVisible();

  const videoBar = page.locator('.viewer-overlay').getByRole('region', { name: '视频播放控制' });
  await expect(videoBar).toBeVisible();

  // Verify both timeline & volume scrubber thumbs are centered on their 4px rails (< 0.5px offset).
  for (const scrubberSel of ['.nl-video-timeline', '.nl-video-vol-wrap']) {
    const deltaY = await videoBar.locator(scrubberSel).evaluate((root) => {
      const rail = root.querySelector('.nl-scrubber-rail')!.getBoundingClientRect();
      const thumb = root.querySelector('.nl-scrubber-thumb')!.getBoundingClientRect();
      return Math.abs(rail.top + rail.height / 2 - (thumb.top + thumb.height / 2));
    });
    expect(deltaY).toBeLessThan(0.5);
  }

  await expect(videoBar.getByRole('button', { name: /播放倍速：当前 1 倍/ })).toBeVisible();
  await videoBar.getByRole('button', { name: /播放倍速：当前 1 倍/ }).click();
  await expect(videoBar.getByRole('button', { name: /播放倍速：当前 1\.5 倍/ })).toBeVisible();

  await page.keyboard.press('m');
  await expect(videoBar.getByRole('button', { name: /取消静音（M）/ })).toBeVisible();

  // Open Inspector (`i`) on the video clip: unrecorded pinned photo fields (`—`) and internal keys are omitted.
  await page.keyboard.press('i');
  const shootingPanel = page.locator('.viewer-overlay .shooting-parameters');
  await expect(shootingPanel).toBeVisible();
  await expect(shootingPanel).not.toContainText('—');
  await expect(shootingPanel).not.toContainText('Duration Seconds');
  await expect(shootingPanel).not.toContainText('Media Type');
  await page.keyboard.press('i');

  const videoTlTop = await page
    .locator('.viewer-overlay .nl-overlay-corner--tl')
    .evaluate((el) => parseFloat(getComputedStyle(el).top));
  expect(videoTlTop).toBe(photoTlTop);

  const barBox = await page.locator('.viewer-overlay .nl-viewer-bar').boundingBox();
  const stagePaddingTop = await page
    .locator('.viewer-overlay .video-stage')
    .evaluate((el) => parseFloat(getComputedStyle(el).paddingTop));
  expect(barBox).not.toBeNull();
  expect(stagePaddingTop).toBeGreaterThanOrEqual(barBox!.height);

  // A decoded video frame is counted even when the user enters culling after playback.
  await page.keyboard.press('Shift+C');
  await expect(page.locator('.viewer-overlay .cull-bar-seen')).toHaveText('已看 1 / 3');
  await page.keyboard.press('Shift+C');
  await page.keyboard.press('p');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: /clip-mid\.webm.*留用/ })).toBeVisible();

  expect(errors).toEqual([]);
});
