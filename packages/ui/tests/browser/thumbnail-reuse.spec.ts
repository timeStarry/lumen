import { expect, test, type Page } from '@playwright/test';
import type { Asset } from '../../src/model';
import { servePreviewImages } from './fixtures';

// Synthetic UNC paths only. The native protocol and all image bytes are supplied by fixtures.
const photo = (id: string, share = true): Asset => ({
  id,
  library_id: 'test-library',
  filename: id + '.jpg',
  path: (share ? '\\\\?\\UNC\\fixture\\photos\\' : 'C:\\fixture\\') + id + '.jpg',
  kind: 'raster',
  extension: 'jpg',
  size: 1000,
  modified_at: '',
  source_key: null,
  availability: 'available',
  rating: 0,
  metadata: {},
});

async function mount(page: Page, delayed: string[]) {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  const errors: string[] = [];
  page.on('pageerror', (cause) => errors.push(cause.message));
  const requests = await servePreviewImages(page, async ({ id }) => {
    if (delayed.includes(id)) await gate;
    return true as const;
  });
  await page.addInitScript(() => {
    let serial = 0;
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = function (this: HTMLImageElement) {
      this.dataset.decodeId = String(++serial);
      return decode.call(this).finally(() => {
        document.documentElement.dataset.finishedDecode = this.dataset.decodeId;
      });
    };
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: 'thumbnail-test' },
          currentWebview: { label: 'thumbnail-test' },
        },
        transformCallback: () => 1,
        unregisterCallback() {},
        convertFileSrc: (path: string, scheme: string) => {
          if (path.startsWith('discard/')) {
            queueMicrotask(() => window.previewHarness.tile(undefined));
          }
          return 'http://' + scheme + '.localhost/' + encodeURIComponent(path);
        },
      },
    });
  });
  await page.goto('/tests/browser/preview-harness.html');
  await page.waitForFunction(() => !!window.previewHarness);
  const tile = page.locator('.thumbnail.tile');
  return {
    tile,
    image: tile.locator('img'),
    errors,
    release,
    requests,
    show: (item?: Asset) => page.evaluate((asset) => window.previewHarness.tile(asset), item),
  };
}

test('an in-flight tile keeps a single decode across repeated virtual row remounts', async ({
  page,
}) => {
  const view = await mount(page, ['held']);
  try {
    const item = photo('held');
    await view.show(item);
    await expect.poll(() => view.requests.length).toBe(1);
    for (let i = 0; i < 3; i++) {
      await view.show();
      await expect(view.tile).toHaveCount(0);
      await view.show(item);
      await expect(view.image).toHaveAttribute('data-decode-id', '1');
    }
    view.release();
    await expect(view.image).toBeVisible();
    await expect(view.tile).not.toHaveAttribute('aria-busy', 'true');
    expect(view.requests).toHaveLength(1);
    expect(view.errors).toEqual([]);
  } finally {
    view.release();
  }
});

test('a late completed decode belongs to the same binding and revision only', async ({ page }) => {
  const view = await mount(page, ['late']);
  try {
    const item = photo('late');
    await view.show(item);
    await expect.poll(() => view.requests.length).toBe(1);
    await view.show();
    view.release();
    await expect(page.locator('html')).toHaveAttribute('data-finished-decode', '1');
    await view.show(item);
    await expect(view.image).toBeVisible();
    await expect(view.image).toHaveAttribute('data-decode-id', '1');
    await view.show();
    await view.show({ ...item, library_id: 'rebound' });
    await expect(view.image).toBeVisible();
    await expect(view.image).toHaveAttribute('data-decode-id', '2');
    await view.show();
    await view.show({ ...item, library_id: 'rebound', preview_revision: 1 });
    await expect(view.image).toBeVisible();
    await expect(view.image).toHaveAttribute('data-decode-id', '3');
    expect(view.errors).toEqual([]);
  } finally {
    view.release();
  }
});

test('cache-only UNC access cannot adopt a normal render or issue another normal request', async ({
  page,
}) => {
  const view = await mount(page, ['share']);
  try {
    await view.show(photo('share'));
    await expect.poll(() => view.requests.length).toBe(1);
    await view.show();
    await page.evaluate(() => window.previewHarness.cachedOnly(true));
    await view.show(photo('share'));
    await expect.poll(() => view.requests.length).toBe(2);
    expect(decodeURIComponent(view.requests[1].url)).toMatch(/\/cached$/);
    view.release();
    await expect(view.image).toBeVisible();
    await expect(view.image).toHaveAttribute('data-decode-id', '2');
    await expect(view.image).toHaveAttribute('src', /cached$/);
    await view.show();
    await view.show(photo('share'));
    await expect(view.image).toHaveAttribute('data-decode-id', '2');
    expect(view.requests).toHaveLength(2);
    expect(view.errors).toEqual([]);
  } finally {
    view.release();
  }
});

test('cancel between URL preparation and dispatch does not start a stale protocol render', async ({
  page,
}) => {
  const view = await mount(page, []);
  await view.show(photo('discard'));
  await expect(view.tile).toHaveCount(0);
  await view.show(photo('wanted'));
  await expect(view.image).toBeVisible();
  await expect(view.image).toHaveAttribute('data-decode-id', '1');
  expect(view.requests.map((item) => item.id)).toEqual(['wanted']);
  expect(view.errors).toEqual([]);
});

test('slow UNC thumbnails share the network cap and leave local thumbnail lanes free', async ({
  page,
}) => {
  const shares = Array.from({ length: 5 }, (_, i) => photo('share-' + i));
  const view = await mount(
    page,
    shares.map((item) => item.id),
  );
  try {
    await page.evaluate(
      (items) => window.previewHarness.thumbnails(items),
      [...shares, photo('local', false)],
    );
    await expect(page.locator('[data-asset-id="local"] img')).toBeVisible();
    await expect.poll(() => view.requests.length).toBe(5);
    expect(view.requests.filter((item) => item.id.startsWith('share-'))).toHaveLength(4);
    view.release();
    await expect.poll(() => view.requests.length).toBe(6);
    expect(view.errors).toEqual([]);
  } finally {
    view.release();
  }
});
