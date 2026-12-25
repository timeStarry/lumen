import { expect, test, type Page } from '@playwright/test';
import type { Asset, Crop, Library } from '../../src/model';
import { browserCullMarks } from '../../src/library/cull-snapshot';
import { applyBrowserMarks } from '../../src/library/marks';
import { parseNebUrl, servePreviewImages } from './fixtures';

const library: Library = {
  id: 'library-stage2',
  name: 'Stage2 摄影库',
  root: '/Users/photographer/Shoot',
  created_at: '2026-11-12',
  source_kind: 'local',
  source_prefix: '',
};

function makePhoto(index: number): Asset {
  const isRaw = index === 1 || index === 2;
  const ext = isRaw ? 'cr3' : 'heic';
  return {
    id: `shot-${index}`,
    library_id: library.id,
    filename: `EOSR5_000${index}.${ext.toUpperCase()}`,
    path: `/Users/photographer/Shoot/EOSR5_000${index}.${ext.toUpperCase()}`,
    extension: ext,
    kind: isRaw ? 'raw' : 'raster',
    size: 28_000_000,
    width: 6000,
    height: 4000,
    rating: 0,
    flag: 'none',
    metadata: {
      Make: 'Canon',
      Model: 'Canon EOS R5',
      ColorSpace: 'Adobe RGB (1998)',
    },
    availability: 'available',
    modified_at: '2026-11-12T10:00:00Z',
  };
}

async function setupStage2Fixture(page: Page, mode: 'view' | 'cull' = 'cull') {
  const calls: Array<{ command: string; params: Record<string, unknown> }> = [];
  const assets = new Map([1, 2, 3, 4].map((i) => [`shot-${i}`, makePhoto(i)]));

  await page.route('**/__stage2_rpc', async (route) => {
    const call = route.request().postDataJSON() as {
      command: string;
      params: Record<string, unknown>;
    };
    calls.push(call);
    const target = assets.get(String(call.params.id));
    let result: unknown = null;

    switch (call.command) {
      case 'library.list':
        result = [library];
        break;
      case 'storage.list':
      case 'import.batches':
        result = [];
        break;
      case 'system.info':
        result = { originals_read_only: true };
        break;
      case 'asset.list': {
        const items = [...assets.values()];
        result = { items, total: items.length };
        break;
      }
      case 'asset.ids': {
        const ids = [...assets.keys()];
        result = { ids, total: ids.length };
        break;
      }
      case 'asset.cull_marks':
        result = browserCullMarks(assets, call.params);
        break;
      case 'asset.get':
        result = { ...target };
        break;
      case 'asset.mark_batch':
        result = applyBrowserMarks(
          (call.params.ids as string[]).map((id) => assets.get(id)!),
          call.params,
        );
        break;
      case 'asset.crop': {
        const crop: Crop = {
          x: Number(call.params.x),
          y: Number(call.params.y),
          width: Number(call.params.width),
          height: Number(call.params.height),
        };
        target!.crop = crop;
        result = { ...target };
        break;
      }
      case 'asset.reset_crop':
        delete target!.crop;
        result = { ...target };
        break;
      case 'edit.set': {
        const recipe = (call.params.recipe as { geometry?: { crop?: Crop | null } } | null) || null;
        target!.edit = recipe as Asset['edit'];
        target!.crop = recipe?.geometry?.crop ?? null;
        target!.has_edits = Boolean(recipe);
        result = { ...target };
        break;
      }
      case 'edit.reset':
        target!.edit = null;
        target!.crop = null;
        target!.has_edits = false;
        result = { ...target };
        break;
      case 'asset.focus':
        result = {
          status: 'missing',
          reason: '此照片未记录对焦区域',
          source: null,
          coordinate_space: 'oriented_full_image',
          orientation: 1,
          regions: [],
        };
        break;
      case 'asset.offline.set':
        target!.cache_pinned = Boolean(call.params.pinned);
        result = { pinned: target!.cache_pinned };
        break;
      case 'asset.histogram':
        result = {
          red: Array(256).fill(2),
          green: Array(256).fill(2),
          blue: Array(256).fill(2),
          luminance: Array(256).fill(2),
          pixels: 512,
          source: call.params.prefer_raw ? 'raw_demosaic' : 'embedded_jpeg',
        };
        break;
      case 'asset.preview': {
        const tier = String(call.params.tier || 'p2560');
        const preferRaw = !!call.params.prefer_raw;
        const crop = (!call.params.uncropped && target?.crop) || {
          x: 0,
          y: 0,
          width: 1,
          height: 1,
        };
        const width = tier === 'full' ? 6000 : 2560;
        const height = tier === 'full' ? 4000 : 1707;
        result = {
          width,
          height,
          tier,
          source:
            target?.kind === 'raw'
              ? preferRaw || target.has_edits
                ? 'raw_demosaic'
                : 'embedded_jpeg'
              : 'raster',
          coordinate_mapping: {
            source_space: 'oriented_full_image',
            full_width: 6000,
            full_height: 4000,
            crop,
            preview_width: width,
            preview_height: height,
          },
          asset: { ...target },
        };
        break;
      }
      case '$native/viewer_context':
        result = {
          asset_id: 'shot-1',
          asset_ids: ['shot-1', 'shot-2', 'shot-3', 'shot-4'],
          mode,
          queue: mode === 'cull' ? { library_id: library.id, options: {} } : null,
          from_file: false,
        };
        break;
      case '$native/plugin:window|theme':
        result = 'dark';
        break;
      case '$native/plugin:window|is_fullscreen':
        result = false;
        break;
      default:
        result = null;
        break;
    }
    await route.fulfill({ json: { result } });
  });

  const imageRequests = await servePreviewImages(page);

  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        convertFileSrc: (path: string, scheme: string) =>
          'http://' + scheme + '.localhost/' + encodeURIComponent(path),
        transformCallback: () => 1,
        unregisterCallback: () => {},
        metadata: {
          currentWindow: { label: 'viewer-stage2' },
          currentWebview: { label: 'viewer-stage2' },
        },
        invoke: async (command: string, params: Record<string, unknown>) => {
          if (command.startsWith('plugin:event|')) return 1;
          const response = await fetch('/__stage2_rpc', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(
              command === 'execute'
                ? params
                : { command: '$native/' + command, params: params || {} },
            ),
          });
          const body = await response.json();
          if (body.error) throw body.error;
          return body.result;
        },
      },
    });
  });

  return { calls, assets, imageRequests };
}

test('1:1 zoom (Z) upgrades to native full tier and R toggles RAW sensor decode', async ({
  page,
}) => {
  const { calls, imageRequests } = await setupStage2Fixture(page, 'view');
  await page.goto('/?viewer=1');

  await expect(page.locator('img.main-photo')).toBeVisible();
  const fitBtn = page.getByTestId('zoom-fit-btn');
  const actualBtn = page.getByTestId('zoom-actual-btn');
  const rawBtn = page.getByTestId('zoom-raw-toggle');
  await expect(fitBtn).toHaveAttribute('aria-pressed', 'true');
  await expect(actualBtn).toHaveAttribute('aria-pressed', 'false');
  await expect(rawBtn).toHaveAttribute('aria-pressed', 'false');

  // Press Z to enter native 1:1 pixel zoom; PhotoView upgrades from p2560 to full tier without text jitter.
  await page.keyboard.press('z');
  await expect(fitBtn).toHaveAttribute('aria-pressed', 'false');
  await expect(actualBtn).toHaveAttribute('aria-pressed', 'true');
  await expect(actualBtn).toHaveText('1:1');
  await expect
    .poll(() => imageRequests.some((req) => req.id === 'shot-1' && req.tier === 'full'))
    .toBe(true);

  // Press Shift+R (Plan A) to toggle manual RAW sensor decode; protocol path gains `/raw`.
  await page.keyboard.press('Shift+R');
  await expect(rawBtn).toHaveAttribute('aria-pressed', 'true');
  await expect
    .poll(() => imageRequests.some((req) => req.id === 'shot-1' && req.preferRaw === true))
    .toBe(true);
  expect(
    calls.some(
      (call) =>
        call.command === 'asset.preview' &&
        call.params.id === 'shot-1' &&
        call.params.prefer_raw === true,
    ),
  ).toBe(true);
});

test('inspector histogram follows the displayed sensor mode in both directions', async ({
  page,
}) => {
  const { calls, assets } = await setupStage2Fixture(page, 'view');
  Object.assign(assets.get('shot-1')!, { extension: 'nef', filename: 'snow.nef' });
  const histogramModes = () =>
    calls
      .filter((c) => c.command === 'asset.histogram' && c.params.id === 'shot-1')
      .map((c) => Boolean(c.params.prefer_raw));
  await page.goto('/?viewer=1');
  await expect(page.locator('img.main-photo')).toBeVisible();
  await page.keyboard.press('i');
  await expect.poll(() => histogramModes().at(-1)).toBe(false);
  await page.keyboard.press('Shift+R');
  await expect.poll(() => histogramModes().at(-1)).toBe(true);
  await page.keyboard.press('Shift+R');
  await expect.poll(() => histogramModes().at(-1)).toBe(false);
});

test('the mode button reports the actual decoded source for edited RAWs', async ({ page }) => {
  const { assets } = await setupStage2Fixture(page, 'view');
  Object.assign(assets.get('shot-1')!, { extension: 'nef', filename: 'snow.nef', has_edits: true });
  await page.goto('/?viewer=1');
  const mode = page.getByTestId('zoom-raw-toggle');
  await expect(mode).toHaveAttribute('aria-label', /RAW 显影，自动选择/);
  await expect(mode).toHaveAttribute('aria-pressed', 'false');
  await mode.click();
  await expect(mode).toHaveAttribute('aria-label', /RAW 显影，已优先使用 RAW/);
  await mode.click();
  await expect(mode).toHaveAttribute('aria-label', /RAW 显影，自动选择/);
});

test('pinning and unpinning in the inspector updates RAW controls in place', async ({ page }) => {
  const { assets, calls } = await setupStage2Fixture(page, 'view');
  Object.assign(assets.get('shot-1')!, {
    extension: 'nef',
    filename: 'snow.nef',
    source_key: 'card/snow.nef',
    cache_pinned: false,
  });
  await page.goto('/?viewer=1');
  await expect(page.getByTestId('zoom-raw-status')).toHaveAttribute('aria-label', /未开启离线保留/);
  await page.keyboard.press('i');
  await page.getByRole('button', { name: '离线保留', exact: true }).click();
  const mode = page.getByTestId('zoom-raw-toggle');
  await expect(mode).toBeVisible();
  await mode.click();
  await expect(mode).toHaveAttribute('aria-label', /RAW 显影，已优先使用 RAW/);
  await page.getByRole('button', { name: '解除离线保留' }).click();
  await expect(mode).toHaveCount(0);
  await expect(page.getByTestId('zoom-raw-status')).toHaveAttribute('aria-label', /未开启离线保留/);
  expect(
    calls.filter((c) => c.command === 'asset.offline.set').map((c) => c.params.pinned),
  ).toEqual([true, false]);
});

test('edit navigator uses the developed portrait and updates without another preview', async ({
  page,
}) => {
  const { assets, imageRequests } = await setupStage2Fixture(page, 'view');
  Object.assign(assets.get('shot-1')!, { extension: 'nef', filename: 'snow.nef' });
  const png = await page.evaluate(() => {
    const c = document.createElement('canvas');
    c.width = 120;
    c.height = 180;
    const ctx = c.getContext('2d')!;
    ctx.fillStyle = 'rgb(128, 85, 65)';
    ctx.fillRect(0, 0, 120, 90);
    ctx.fillStyle = 'rgb(65, 85, 128)';
    ctx.fillRect(0, 90, 120, 90);
    return c.toDataURL().split(',')[1];
  });
  let sensorRequests = 0;
  await page.route('http://neb.localhost/**', async (route) => {
    const req = parseNebUrl(route.request().url());
    if (req.id !== 'shot-1' || !req.preferRaw) return route.fallback();
    sensorRequests++;
    await route.fulfill({
      contentType: 'image/png',
      headers: { 'access-control-allow-origin': '*' },
      body: Buffer.from(png, 'base64'),
    });
  });
  await page.goto('/?viewer=1');
  await expect(page.locator('img.main-photo')).toBeVisible();
  await page.keyboard.press('e');
  const nav = page.locator('.edit-nav-image canvas');
  await expect(nav).toBeVisible({ timeout: 15_000 });
  const pixel = () =>
    nav.evaluate((el: HTMLCanvasElement) => {
      const top = getComputedStyle(el).transform === 'none' ? 0.25 : 0.75;
      return Array.from(
        el.getContext('2d')!.getImageData(el.width / 2, el.height * top, 1, 1).data,
      );
    });
  const before = await pixel();
  expect(before[0]).toBeGreaterThan(before[2]);
  const size = await nav.boundingBox();
  expect(size!.width / size!.height).toBeCloseTo(2 / 3, 1);
  const exposure = page.getByTestId('edit-panel').getByLabel('曝光', { exact: true });
  await exposure.fill('1');
  await exposure.press('Enter');
  await expect.poll(async () => (await pixel())[0]).toBeGreaterThan(before[0] + 10);
  expect(sensorRequests).toBe(1);
  expect(
    imageRequests.filter(
      (req) => req.id === 'shot-1' && req.tier === 't512' && req.crop === 'base',
    ),
  ).toHaveLength(0);
});

test('native pixel zoom stays at 100% across stage resizes and fit remains responsive', async ({
  page,
}) => {
  await setupStage2Fixture(page, 'view');
  await page.goto('/?viewer=1');
  await expect(page.locator('img.main-photo')).toBeVisible();
  const wrap = page.locator('.photo-wrap');
  const actual = page.getByTestId('zoom-actual-btn');
  await actual.click();
  await expect(wrap).toHaveCSS('width', '6000px');
  await page.setViewportSize({ width: 960, height: 600 });
  // Wait for layout and its ResizeObserver callback, not just the viewport.
  await page.evaluate(
    () =>
      new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
  );
  await expect(wrap).toHaveCSS('width', '6000px');
  await expect(wrap).toHaveCSS('height', '4000px');
  await expect(actual).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('.zoom-percent')).toHaveText('100%');
  await page.keyboard.press('z');
  await expect(page.getByTestId('zoom-fit-btn')).toHaveAttribute('aria-pressed', 'true');
  const small = await wrap.boundingBox();
  expect(small!.width).toBeLessThanOrEqual(960);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await expect.poll(async () => (await wrap.boundingBox())?.width).toBeGreaterThan(small!.width);
  await expect(page.getByTestId('zoom-fit-btn')).toHaveAttribute('aria-pressed', 'true');
});

test('J shortcut toggles highlight/shadow clipping zebra overlay', async ({ page }) => {
  await setupStage2Fixture(page, 'view');
  await page.goto('/?viewer=1');
  await expect(page.locator('img.main-photo')).toBeVisible();

  const clipBtn = page.getByTestId('zoom-clip-toggle');
  await expect(clipBtn).toHaveAttribute('aria-pressed', 'false');
  await expect(page.locator('canvas.clipping-overlay')).toHaveCount(0);

  await page.keyboard.press('j');
  await expect(clipBtn).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('canvas.clipping-overlay')).toBeVisible();

  await page.keyboard.press('j');
  await expect(clipBtn).toHaveAttribute('aria-pressed', 'false');
  await expect(page.locator('canvas.clipping-overlay')).toHaveCount(0);
});

test('2-up and 4-up CompareStage synchronizes zoom and marks focused pane in place', async ({
  page,
}) => {
  const { assets } = await setupStage2Fixture(page, 'cull');
  await page.goto('/?viewer=1');
  await expect(page.locator('.cull-status')).toContainText('1 / 4');

  // Enter 2-up compare view via C shortcut.
  await page.keyboard.press('c');
  const compare = page.getByRole('listbox', { name: '对比视图' });
  await expect(compare).toBeVisible();
  await expect(compare.locator('.compare-pane')).toHaveCount(2);

  // Synchronized 1:1 zoom expands both panes simultaneously.
  const pane1Box = compare.locator('.compare-pane').nth(0).locator('.compare-photo-box');
  const pane2Box = compare.locator('.compare-pane').nth(1).locator('.compare-photo-box');
  await expect(pane1Box).toBeVisible();
  await expect(pane2Box).toBeVisible();
  const initialW1 = await pane1Box.evaluate((el) => parseFloat(getComputedStyle(el).width));
  await page.keyboard.press('z');
  await expect
    .poll(() => pane1Box.evaluate((el) => parseFloat(getComputedStyle(el).width)))
    .toBeGreaterThan(initialW1 * 1.5);
  const zoomedW2 = await pane2Box.evaluate((el) => parseFloat(getComputedStyle(el).width));
  expect(zoomedW2).toBeGreaterThan(initialW1 * 1.5);

  // Clicking pane 2 focuses shot-2 without sliding shot-1 out of the 2-up window, and marks in place.
  await compare.locator('.compare-pane[data-asset-id="shot-2"]').click();
  await expect(compare.locator('.compare-pane[data-asset-id="shot-1"]')).toBeVisible();
  await expect(compare.locator('.compare-pane[data-asset-id="shot-2"]')).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await page.keyboard.press('p');
  await page.keyboard.press('4');
  await expect.poll(() => assets.get('shot-2')?.flag).toBe('pick');
  await expect.poll(() => assets.get('shot-2')?.rating).toBe(4);
  await expect(compare.locator('.compare-pane[data-asset-id="shot-1"]')).toBeVisible();

  // Switch to 4-up compare layout.
  await page.getByRole('button', { name: '4 张' }).click();
  await expect(compare.locator('.compare-pane')).toHaveCount(4);
});

test('aspect-ratio crop presets constrain pixel ratio and swap orientation cleanly', async ({
  page,
}) => {
  const { assets } = await setupStage2Fixture(page, 'view');
  await page.goto('/?viewer=1');
  await expect(page.locator('img.main-photo')).toBeVisible();

  await page.keyboard.press('r');
  // The editing workspace is a dynamic chunk. Wait for its mount separately
  // from the assertion that R opened the crop tools in that workspace.
  await page.getByTestId('edit-panel').waitFor({ state: 'visible' });
  const bar = page.getByRole('group', { name: '裁切画幅比例' });
  await expect(bar).toBeVisible();

  // On a 6000x4000 image, 1:1 square crop yields 4000x4000 pixels -> width = 0.6667, height = 1.
  await bar.getByRole('button', { name: '1:1' }).click();
  await bar.getByRole('button', { name: '4:5' }).click();
  // 4:5 portrait on 6000x4000 -> pixel width = 3200 (0.5333), pixel height = 4000 (1.0).
  await page.keyboard.press('x');
  // Swapped to 5:4 landscape on 6000x4000 -> pixel width = 5000 (0.8333), pixel height = 4000 (1.0).

  await page.keyboard.press('Enter');
  await page.getByTestId('edit-panel').getByRole('button', { name: '完成' }).click();
  await expect.poll(() => !!assets.get('shot-1')?.crop).toBe(true);
  const saved = assets.get('shot-1')!.crop!;
  const pixelRatio = (saved.width * 6000) / (saved.height * 4000);
  expect(pixelRatio).toBeCloseTo(5 / 4, 2);
});
