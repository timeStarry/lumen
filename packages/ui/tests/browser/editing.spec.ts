import { expect, test } from '@playwright/test';

async function loadTwoSamplePhotos(page: import('@playwright/test').Page) {
  await page.goto('/');
  // The management module is loaded on demand after the window shell.
  await page.locator('.app-loading').waitFor({ state: 'hidden', timeout: 25_000 });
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

  // Viewer top bar exposes single Edit entry (no duplicate standalone Crop button)
  const bar = viewer.locator('.nl-viewer-bar');
  await expect(bar.getByRole('button', { name: '编辑（E）', exact: true })).toBeVisible();
  await expect(bar.getByRole('button', { name: /裁剪/ })).toHaveCount(0);

  // E opens EditPanel and mounts WebGL2 canvas
  await page.keyboard.press('e');
  const panel = viewer.getByTestId('edit-panel');
  await expect(panel).toBeVisible({ timeout: 15_000 });
  await expect(viewer.getByTestId('edit-webgl-canvas')).toBeVisible({ timeout: 15_000 });

  // Design-system compliance: zero raw <select>, 40px header aligned with viewer bar, visible 4px slider tracks
  await expect(panel.locator('select')).toHaveCount(0);
  await expect(panel.getByRole('combobox', { name: '白平衡预设' })).toBeVisible();
  const headerH = await panel.locator('.edit-panel-header').evaluate((el) => el.getBoundingClientRect().height);
  expect(Math.round(headerH)).toBe(40);
  const trackH = await panel.locator('.nl-param-slider-track').first().evaluate((el) => el.getBoundingClientRect().height);
  expect(Math.round(trackH)).toBe(4);
  // Stage overlay histogram is suppressed while EditPanel displays its own live histogram
  await expect(viewer.locator('.nl-overlay .nl-widget-hist')).toHaveCount(0);
  // Verify WebGL2 canvas actually renders non-black image pixels and populates live histogram!
  await expect
    .poll(async () =>
      viewer.getByTestId('edit-webgl-canvas').evaluate((el) => {
        const c = el as HTMLCanvasElement;
        if (!c.width || !c.height) return 0;
        const probe = document.createElement('canvas');
        probe.width = 4;
        probe.height = 4;
        const ctx = probe.getContext('2d')!;
        ctx.drawImage(c, 0, 0, 4, 4);
        const d = ctx.getImageData(0, 0, 4, 4).data;
        let sum = 0;
        for (let i = 0; i < d.length; i += 4) sum += d[i] + d[i + 1] + d[i + 2];
        return sum;
      }),
    )
    .toBeGreaterThan(200);
  await expect(panel.locator('.edit-hist-svg path.hist-r')).toHaveAttribute('d', /L /);

  // Verify range input height matches its 20px control container (thumb centered on 4px track)
  const sliderH = await panel
    .locator('.nl-param-slider-input')
    .first()
    .evaluate((el) => Math.round(el.getBoundingClientRect().height));
  expect(sliderH).toBe(20);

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

  // Left Rail hosts Snapshots & Copy/Paste (right footer stays decluttered)
  const leftRail = viewer.getByTestId('edit-left-rail');
  await expect(leftRail).toBeVisible();
  const clipSection = leftRail.getByTestId('edit-clipboard-section');
  await expect(clipSection.getByRole('button', { name: '粘贴', exact: true })).toBeDisabled();

  // Create Snapshot in Left Rail, reset all, then restore Snapshot
  const snapToggle = leftRail.getByRole('button', { name: /快照/ });
  await snapToggle.scrollIntoViewIfNeeded();
  await snapToggle.click();
  await leftRail.getByPlaceholder('快照名称…').fill('暖色初版');
  await leftRail.getByRole('button', { name: '新建', exact: true }).click();
  await expect(leftRail.getByRole('button', { name: '暖色初版', exact: true })).toBeVisible();

  await panel.getByRole('button', { name: '全部复位', exact: true }).click();
  await expect(panel).toContainText('+0.00 EV');

  await leftRail.getByRole('button', { name: '暖色初版', exact: true }).click();
  await expect(panel).toContainText('+1.20 EV');

  // Split Compare supports vertical/horizontal orientation and swapping before/after sides
  await panel.getByRole('button', { name: '前后对比' }).click();
  const splitBar = viewer.getByTestId('edit-split-bar');
  await expect(splitBar).toBeVisible();
  await splitBar.getByRole('button', { name: '横分' }).click();
  await expect(viewer.getByTestId('edit-split-handle')).toHaveClass(/is-horizontal/);
  await splitBar.getByRole('button', { name: '交换' }).click();
  await expect(viewer.getByTestId('edit-split-handle').locator('.first')).toHaveText('编辑后');
  await panel.getByRole('button', { name: '前后对比' }).click();
  await expect(splitBar).toHaveCount(0);

  // Copy recipe in Left Rail (shows copied filename + unlocks Paste), save via "完成", return to Grid for BatchDock paste
  await clipSection.getByRole('button', { name: '复制', exact: true }).click();
  await expect(clipSection).toContainText('来自 alpha.png');
  await expect(clipSection.getByRole('button', { name: '粘贴', exact: true })).toBeEnabled();
  await panel.getByRole('button', { name: '完成' }).click();
  await page.keyboard.press('Escape');
  await expect(viewer).not.toBeVisible();

  // Select both photos via Ctrl+A and click BatchDock "调色 -> 粘贴调色"
  await page.getByRole('button', { name: 'alpha.png，0 星' }).click();
  await page.keyboard.press('Control+a');
  const dock = page.getByRole('toolbar', { name: '批量操作' });
  await expect(dock).toBeVisible();
  await dock.getByRole('button', { name: '调色' }).click();
  await dock.getByRole('menuitem', { name: '粘贴调色' }).click();

  // Both thumbnails now show edited badge, and Undo toast rolls back atomically
  await expect(page.getByTestId('edited-badge')).toHaveCount(2);
  const undoBtn = page.getByRole('button', { name: /撤销/ });
  await expect(undoBtn).toBeVisible();
  await undoBtn.click();
  await expect(page.getByTestId('edited-badge')).toHaveCount(1);

  expect(errors).toEqual([]);
});

test('Milestone 2: Intelligent auto-edit bar, style switching, 60fps strength blending, Shift+dblclick, and batch auto with atomic undo', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));

  await loadTwoSamplePhotos(page);
  await page.getByRole('button', { name: 'alpha.png，0 星' }).dblclick();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();

  await page.keyboard.press('e');
  const panel = viewer.getByTestId('edit-panel');
  await expect(panel).toBeVisible();

  // Auto-edit bar exposes primary CTA, 3-way style segmented control, and 5 single-row module chips
  const autoBar = panel.getByTestId('edit-auto-bar');
  await expect(autoBar).toBeVisible();
  await expect(autoBar.getByRole('button', { name: '一键优化' })).toBeVisible();
  await expect(autoBar.getByRole('radio', { name: '自然' })).toBeChecked();
  await expect(autoBar.getByRole('radio', { name: '鲜明' })).toBeVisible();
  await expect(autoBar.getByRole('radio', { name: '人像' })).toBeVisible();
  for (const label of ['调平', '白平衡', '调色', '降噪', '镜头']) {
    await expect(autoBar.getByRole('button', { name: label, exact: true })).toBeVisible();
  }
  await expect(autoBar.getByLabel('自动强度')).toHaveCount(0);

  // Click "一键优化" -> updates tone/color and reveals contextual Auto Strength slider (default 80%)
  await autoBar.getByRole('button', { name: '一键优化' }).click();
  const strengthSlider = autoBar.getByLabel('自动强度');
  await expect(strengthSlider).toBeVisible();
  await expect(autoBar).toContainText('80%');

  const contrastSlider = panel.getByLabel('对比度');
  await expect(contrastSlider).not.toHaveValue('0');
  const naturalContrast80 = Number(await contrastSlider.inputValue());
  expect(naturalContrast80).toBeGreaterThan(0);

  // Verify centered viewer alert stays completely clear of the top-left EXIF/timestamp overlay
  const alertBox = await viewer.locator('.viewer-alert').boundingBox();
  const tlCorner = viewer.locator('.nl-overlay-corner--tl');
  if (alertBox && (await tlCorner.isVisible())) {
    const tlBox = await tlCorner.boundingBox();
    if (tlBox) {
      expect(alertBox.x).toBeGreaterThanOrEqual(tlBox.x + tlBox.width - 1);
    }
  }

  // Switch style to "鲜明" -> solves cleanly against base without compounding and raises contrast
  await autoBar.getByRole('radio', { name: '鲜明' }).click();
  await expect
    .poll(async () => Number(await contrastSlider.inputValue()))
    .toBeGreaterThan(naturalContrast80);

  // Drag Auto Strength slider to 0% -> smoothly blends back to identity baseline (Reset disables cleanly)
  await strengthSlider.fill('0');
  await strengthSlider.dispatchEvent('input');
  await expect(autoBar).toContainText('0%');
  await expect(contrastSlider).toHaveValue('0');
  await expect(panel.getByRole('button', { name: '全部复位', exact: true })).toBeDisabled();

  // Shift+double-click Contrast slider -> solves only Contrast
  await contrastSlider.dblclick({ modifiers: ['Shift'] });
  await expect
    .poll(async () => Number(await contrastSlider.inputValue()))
    .toBeGreaterThan(0);

  // Reset alpha.png, finish & save clean state, return to Grid, select both photos, and run BatchDock "一键优化" + atomic undo
  await panel.getByRole('button', { name: '全部复位', exact: true }).click();
  await panel.getByRole('button', { name: '完成' }).click();
  await page.keyboard.press('Escape');
  await expect(viewer).not.toBeVisible();
  await expect(page.getByTestId('edited-badge')).toHaveCount(0);

  await page.getByRole('button', { name: 'alpha.png，0 星' }).click();
  await page.keyboard.press('Control+a');
  const dock = page.getByRole('toolbar', { name: '批量操作' });
  await expect(dock).toBeVisible();
  await dock.getByRole('button', { name: '调色' }).click();
  await dock.getByRole('menuitem', { name: '一键优化' }).click();

  await expect(page.getByTestId('edited-badge')).toHaveCount(2);
  const undoBtn = page.getByRole('button', { name: /撤销/ });
  await expect(undoBtn).toBeVisible();
  await undoBtn.click();
  await expect(page.getByTestId('edited-badge')).toHaveCount(0);

  expect(errors).toEqual([]);
});

test('browser demo identifies desktop-only CLI actions and simulates optional ONNX pack lifecycle', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));

  await page.goto('/#settings-ai');
  // Navigate to Settings workspace from sidebar
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '设置', exact: true })
    .click();
  await page
    .getByRole('navigation', { name: '设置导航' })
    .getByRole('button', { name: '智能与 AI', exact: true })
    .click();

  const section = page.getByTestId('settings-ai-section');
  await expect(section).toBeVisible();
  await expect(section).toContainText('命令行工具与 AI 助手');
  await expect(section).toContainText('lumen-cli skill');
  await expect(section).toContainText('浏览器中的模型操作仅供演示');
  await expect(section.getByRole('button', { name: '通道自检' })).toBeDisabled();
  await expect(section.getByRole('button', { name: '导出 SKILL.md…' })).toBeDisabled();
  await expect(section).not.toContainText('CLI 通道正常');

  // Install, verify, and remove NAFNet optional AI pack
  await expect(section).toContainText('超分辨率 2× 模型（Real-ESRGAN x2）');
  await expect(section).toContainText('超分辨率 4× 模型（Real-ESRGAN x4）');
  await expect(section).toContainText('NAFNet 深度高感降噪');

  const nafRow = section.locator('.nl-row', { hasText: 'NAFNet 深度高感降噪' });
  await nafRow.getByRole('button', { name: '导入 .onnx…' }).click();
  await expect(nafRow).toContainText(/AI 已就绪|缺运行时/);

  await section.getByRole('button', { name: '校验全部' }).click();
  await expect(section).toContainText('校验通过');

  await nafRow.getByRole('button', { name: '移除' }).click();
  await expect(nafRow).toContainText('未安装');

  expect(errors).toEqual([]);
});

test('Phase 3.5: Tone Curve editor, per-step Edit Undo/Redo, Discard Session, Save-As policy, and Finish closure', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));

  await loadTwoSamplePhotos(page);
  await page.getByRole('button', { name: 'alpha.png，0 星' }).dblclick();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();

  await page.keyboard.press('e');
  const panel = viewer.getByTestId('edit-panel');
  await expect(panel).toBeVisible();

  // Undo, Redo, and Discard Session ("还原本次") start disabled on a fresh session
  const undoBtn = panel.getByRole('button', { name: '撤销上一步编辑' });
  const redoBtn = panel.getByRole('button', { name: '重做编辑' });
  const discardBtn = panel.getByRole('button', { name: '还原本次', exact: true });
  await expect(undoBtn).toBeDisabled();
  await expect(redoBtn).toBeDisabled();
  await expect(discardBtn).toBeDisabled();

  // Left Rail (Navigator + History) and Universal Filmstrip are both visible in Edit mode
  const leftRail = viewer.getByTestId('edit-left-rail');
  await expect(leftRail).toBeVisible();
  await expect(viewer.getByTestId('viewer-filmstrip')).toBeVisible();

  // Expand Tone Curve accordion and apply "胶片抬黑" preset
  await panel.getByRole('button', { name: /色调曲线/ }).click();
  const curveEditor = panel.getByTestId('tone-curve-editor');
  await expect(curveEditor).toBeVisible();
  await curveEditor.getByRole('button', { name: '胶片抬黑' }).click();

  // Verify Undo, Discard, and Left Rail History step immediately appear (edits auto-save silently)
  await expect(undoBtn).toBeEnabled();
  await expect(discardBtn).toBeEnabled();
  await expect(leftRail.getByRole('option', { name: /色调曲线/ })).toBeVisible();

  // History time-travel: clicking initial entry reverts live, Ctrl+Shift+Z redoes
  await leftRail.getByRole('option', { name: /进入编辑/ }).click();
  await expect(redoBtn).toBeEnabled();
  await expect(discardBtn).toBeDisabled();
  await page.keyboard.press('Control+Shift+z');
  await expect(discardBtn).toBeEnabled();

  // Reversible Auto-Edit toggle: clicking "一键优化" applies active state, clicking again reverts
  const autoBar = panel.getByTestId('edit-auto-bar');
  await autoBar.getByRole('button', { name: '一键优化' }).click();
  await expect(autoBar.getByRole('button', { name: '已一键优化' })).toHaveAttribute('aria-pressed', 'true');
  await autoBar.getByRole('button', { name: '已一键优化' }).click();
  await expect(autoBar.getByRole('button', { name: '一键优化' })).toHaveAttribute('aria-pressed', 'false');

  // "导出成片" opens ExportDialog by default (askBeforeSave: true), user enables silent next time and confirms
  await panel.getByRole('button', { name: '导出成片' }).click();
  const exportDialog = page.getByRole('dialog', { name: '导出成片（JPEG）' });
  await expect(exportDialog).toBeVisible();
  await exportDialog.getByLabel('下次导出成片直接静默输出到默认位置，不再每次弹窗询问').check();
  await exportDialog.getByRole('button', { name: '导出成片' }).click();
  await expect(exportDialog).toHaveCount(0);

  // Subsequent "导出成片" exports silently with ZERO dialog!
  await panel.getByRole('button', { name: '导出成片' }).click();
  await expect(page.getByRole('dialog', { name: '导出成片（JPEG）' })).toHaveCount(0);

  // "完成" closes EditPanel cleanly and filmstrip stays available in View mode (toggleable with T)
  await panel.getByRole('button', { name: '完成' }).click();
  await expect(panel).toHaveCount(0);
  await expect(viewer.getByTestId('viewer-filmstrip')).toBeVisible();
  await page.keyboard.press('t');
  await expect(viewer.getByTestId('viewer-filmstrip')).toHaveCount(0);
  await page.keyboard.press('t');
  await expect(viewer.getByTestId('viewer-filmstrip')).toBeVisible();

  expect(errors).toEqual([]);
});

test('v0.4 Darkroom: 8-band HSL Color Mixer and Parametric Local Masks with interactive MaskCanvas & overlay', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await loadTwoSamplePhotos(page);
  await page.getByRole('button', { name: 'alpha.png，0 星' }).dblclick();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();

  await page.keyboard.press('e');
  const panel = viewer.getByTestId('edit-panel');
  await expect(panel).toBeVisible();

  // 1. 8-Band HSL Color Mixer: expand, switch to Yellow swatch, adjust Hue/Saturation/Luminance
  await panel.getByRole('button', { name: /混色器（HSL）/ }).click();
  await panel.getByTestId('hsl-swatch-yellow').click();
  await expect(panel.getByTestId('hsl-swatch-yellow')).toHaveAttribute('aria-checked', 'true');
  const hslSection = panel.getByRole('region', { name: '混色器（HSL）' });
  const hueSlider = hslSection.getByRole('slider', { name: '色相' });
  await hueSlider.fill('-18');
  await hueSlider.dispatchEvent('input');
  await expect(hslSection.getByRole('button', { name: '重置黄色' })).toBeVisible();

  // 2. Parametric Local Masks: open via M shortcut, create Linear Gradient mask, verify MaskCanvas handles
  await page.keyboard.press('m');
  await panel.getByTestId('mask-add-linear').click();
  await expect(panel.getByTestId('mask-editor')).toBeVisible();
  await expect(viewer.getByTestId('mask-canvas-overlay')).toBeVisible();
  await expect(viewer.getByTestId('mask-linear-start-0')).toBeVisible();
  await expect(viewer.getByTestId('mask-linear-end-0')).toBeVisible();

  // Combine Linear Gradient with Intersect Luma Range (fog-tower workflow)
  await panel.getByRole('button', { name: '∩ 亮度范围' }).click();
  await expect(panel.getByText('亮度范围', { exact: true })).toBeVisible();

  // Toggle ruby mask overlay via O shortcut
  const overlayToggle = panel.getByRole('button', { name: '蒙版叠加（O）' });
  await expect(overlayToggle).toHaveAttribute('aria-pressed', 'false');
  await page.keyboard.press('o');
  await expect(overlayToggle).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('o');
  await expect(overlayToggle).toHaveAttribute('aria-pressed', 'false');

  // Adjust local exposure inside mask and confirm Undo history recorded both HSL & Masks
  const localExp = panel.getByTestId('mask-editor').getByRole('slider', { name: '局部曝光' });
  await localExp.fill('-0.65');
  await localExp.dispatchEvent('input');
  const leftRail = viewer.getByTestId('edit-left-rail');
  await expect(leftRail.getByRole('option', { name: /局部蒙版/ }).first()).toBeVisible();

  expect(errors).toEqual([]);
});
