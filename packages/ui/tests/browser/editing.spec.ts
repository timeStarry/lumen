import { expect, test } from '@playwright/test';

async function loadTwoSamplePhotos(page: import('@playwright/test').Page) {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: '图片库尚无照片' })).toBeVisible();
  const [buf1, buf2] = await page.evaluate(() => {
    const make = (c1: string, c2: string) => {
      const canvas = document.createElement('canvas');
      canvas.width = 600;
      canvas.height = 400;
      const ctx = canvas.getContext('2d')!;
      ctx.fillStyle = c1;
      ctx.fillRect(0, 0, 300, 400);
      ctx.fillStyle = c2;
      ctx.fillRect(300, 0, 300, 400);
      return canvas.toDataURL('image/png').split(',')[1];
    };
    return [make('#4a6fa5', '#d99a5b'), make('#6a8e5c', '#c8685c')];
  });
  await page.getByLabel('选择浏览器演示图片').setInputFiles([
    { name: 'alpha.png', mimeType: 'image/png', buffer: Buffer.from(buf1, 'base64') },
    { name: 'beta.png', mimeType: 'image/png', buffer: Buffer.from(buf2, 'base64') },
  ]);
  await expect(page.getByRole('button', { name: 'alpha.png，0 星' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'beta.png，0 星' })).toBeVisible();
}

test('EditPanel supports E/R/W/backslash shortcuts, crop handles, snapshots, presets, and BatchDock atomic undo', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));

  await loadTwoSamplePhotos(page);
  await page.getByRole('button', { name: 'alpha.png，0 星' }).dblclick();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();

  // E opens EditPanel and mounts WebGL2 canvas
  await page.keyboard.press('e');
  const panel = viewer.getByTestId('edit-panel');
  await expect(panel).toBeVisible();
  await expect(viewer.getByTestId('edit-webgl-canvas')).toBeVisible();

  // Adjust Exposure & Vibrance sliders and verify live readout
  const expSlider = panel.getByLabel('曝光');
  await expSlider.fill('1.2');
  await expSlider.dispatchEvent('input');
  await expect(panel).toContainText('+1.20 EV');

  const vibSlider = panel.getByLabel('自然饱和度');
  await vibSlider.fill('25');
  await vibSlider.dispatchEvent('input');
  await expect(panel).toContainText('+25');

  // Hold backslash (\) shows Before comparison pill, release hides it
  await page.keyboard.down('\\');
  await expect(viewer.getByTestId('before-badge')).toBeVisible();
  await page.keyboard.up('\\');
  await expect(viewer.getByTestId('before-badge')).toHaveCount(0);

  // R activates CropCanvas with 8 handles, O cycles overlay guides, angle slider tilts & auto-constrains
  await page.keyboard.press('r');
  await expect(viewer.getByTestId('crop-canvas')).toBeVisible();
  await expect(viewer.locator('.crop-handle')).toHaveCount(8);
  await expect(panel).toContainText('三分线');
  await page.keyboard.press('o');
  await expect(panel).toContainText('黄金分割');

  const angleSlider = panel.getByLabel('拉直角度');
  await angleSlider.fill('4.5');
  await angleSlider.dispatchEvent('input');
  await expect(viewer.locator('.crop-angle-pill')).toContainText('+4.5°');
  await page.keyboard.press('Enter');
  await expect(viewer.getByTestId('crop-canvas')).toHaveCount(0);

  // W activates WB eyedropper, clicking image sets custom WB
  await page.keyboard.press('w');
  await expect(panel.getByRole('button', { name: '吸管（W）' })).toHaveAttribute('aria-pressed', 'true');
  const canvasBox = (await viewer.getByTestId('edit-webgl-canvas').boundingBox())!;
  await page.mouse.click(canvasBox.x + canvasBox.width * 0.25, canvasBox.y + canvasBox.height * 0.5);
  await expect(panel.getByRole('button', { name: '吸管（W）' })).toHaveAttribute('aria-pressed', 'false');

  // Create Snapshot, reset all, then restore Snapshot
  await panel.getByRole('button', { name: '快照' }).click();
  await panel.getByPlaceholder('快照名称（留空使用时间）').fill('暖色初版');
  await panel.getByRole('button', { name: '新建快照' }).click();
  await expect(panel.getByRole('button', { name: '暖色初版', exact: true })).toBeVisible();
  await panel.getByRole('button', { name: '关闭', exact: true }).click();

  await panel.getByRole('button', { name: '全部复位' }).click();
  await expect(panel).toContainText('+0.00 EV');

  await panel.getByRole('button', { name: '快照' }).click();
  await panel.getByRole('button', { name: '暖色初版', exact: true }).click();
  await expect(panel).toContainText('+1.20 EV');

  // Copy recipe and return to Grid for BatchDock batch paste + atomic batch undo
  await panel.getByRole('button', { name: '复制' }).click();
  await panel.getByRole('button', { name: '关闭编辑面板' }).click();
  await page.keyboard.press('Escape');
  await expect(viewer).not.toBeVisible();

  // Select both photos via Ctrl+A and click BatchDock "粘贴调色"
  await page.getByRole('button', { name: 'alpha.png，0 星' }).click();
  await page.keyboard.press('Control+a');
  const dock = page.getByRole('toolbar', { name: '批量操作' });
  await expect(dock).toBeVisible();
  await dock.getByRole('button', { name: '粘贴调色' }).click();

  // Both thumbnails now show edited badge, and Undo toast rolls back atomically
  await expect(page.getByTestId('edited-badge')).toHaveCount(2);
  const undoBtn = page.getByRole('button', { name: /撤销/ });
  await expect(undoBtn).toBeVisible();
  await undoBtn.click();
  await expect(page.getByTestId('edited-badge')).toHaveCount(1);

  expect(errors).toEqual([]);
});
