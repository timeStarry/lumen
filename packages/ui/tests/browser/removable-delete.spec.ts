import { expect, test, type Page } from '@playwright/test';

async function setupRemovableLibrary(page: Page) {
  await page.addInitScript(() => {
    const trashCalls: unknown[] = [];
    let removed = false;
    const library = {
      id: 'lib-usb',
      name: '佳能',
      root: 'E:\\DCIM\\100CANON',
      source_kind: 'local',
      availability: 'online',
      removable: true,
      volume_label: 'EOS_DIGITAL (E:)',
      asset_count: 2,
      pair_raw_jpeg: true,
    };
    const assets = [
      {
        id: 'jpg-1',
        library_id: 'lib-usb',
        path: 'E:\\DCIM\\100CANON\\IMG_0606.JPG',
        filename: 'IMG_0606.JPG',
        extension: 'jpg',
        kind: 'raster',
        width: 6000,
        height: 4000,
        size: 8_000_000,
        rating: 0,
        flag: 'none',
        availability: 'available',
        captured_at: '2026-12-26T12:00:00Z',
        variants: [
          { id: 'jpg-1', filename: 'IMG_0606.JPG', extension: 'jpg', kind: 'raster', size: 8_000_000 },
          { id: 'raw-1', filename: 'IMG_0606.CR3', extension: 'cr3', kind: 'raw', size: 28_000_000 },
        ],
      },
    ];
    Object.assign(window, {
      isTauri: true,
      __trashCalls: trashCalls,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
        transformCallback: () => 1,
        unregisterCallback: () => {},
        convertFileSrc: (path: string, scheme: string) =>
          `http://${scheme}.localhost/${encodeURIComponent(path)}`,
        invoke: async (command: string, params: Record<string, unknown>) => {
          if (command === 'update_support') return { supported: false, can_check: false, kind: 'development' };
          if (command === 'plugin:window|theme') return 'dark';
          if (command === 'plugin:window|set_theme') return null;
          if (command === 'plugin:event|listen') return 1;
          if (command === 'plugin:event|unlisten') return null;
          if (command === 'list_volumes') {
            return [{ id: 'E:\\', name: 'EOS_DIGITAL', path: 'E:\\', kind: 'removable', removable: true }];
          }
          if (command === 'execute') {
            const cmd = params.command;
            const args = (params.params ?? {}) as Record<string, unknown>;
            if (cmd === 'library.list') return [{ ...library, asset_count: removed ? 0 : 2 }];
            if (cmd === 'storage.list' || cmd === 'collection.list' || cmd === 'workflow.list' || cmd === 'import.batches')
              return [];
            if (cmd === 'library.folders') return { library_id: 'lib-usb', folders: [] };
            if (cmd === 'asset.facets') return { cameras: [], lenses: [], captured: { first: null, last: null } };
            if (cmd === 'keyword.list') return [];
            if (cmd === 'system.info') return { originals_read_only: true };
            if (cmd === 'cache.status' || cmd === 'cache.settings') return {};
            if (cmd === 'xmp.policy.get') return { auto_write: false };
            if (cmd === 'asset.list') {
              const items = removed ? [] : assets;
              return { items, total: items.length, file_total: removed ? 0 : 2 };
            }
            if (cmd === 'asset.trash') {
              trashCalls.push(args);
              if (args.permanent === true) {
                removed = true;
                return { trashed: ['jpg-1', 'raw-1'], tokens: {}, failed: [], permanent: true };
              }
              return {
                trashed: [],
                tokens: {},
                failed: [{ id: 'jpg-1', message: 'E_REMOVABLE_TRASH: 此文件位于移动磁盘（无系统回收站），原片未移动。' }],
              };
            }
            return {};
          }
          return null;
        },
      },
    });
  });
}

test('removable library shows drive/path hint and prompts Windows-style permanent delete warning', async ({ page }) => {
  await setupRemovableLibrary(page);
  await page.goto('/');
  await page.locator('.app-loading').waitFor({ state: 'hidden', timeout: 25_000 });

  // Sidebar & library header clearly surface removable drive/path info
  await expect(page.getByRole('complementary', { name: '图片库与文件夹' })).toContainText('EOS_DIGITAL (E:)');
  const main = page.getByRole('main', { name: '影像管理工作区' });
  await expect(main).toContainText('移动磁盘 · EOS_DIGITAL (E:) · E:\\DCIM\\100CANON');

  // Selecting the paired photo and pressing Ctrl+Delete opens the irreversible permanent-delete dialog
  const thumb = main.getByRole('button', { name: 'IMG_0606.JPG，0 星' });
  await expect(thumb).toBeVisible();
  await thumb.click();
  await page.keyboard.press('Control+Delete');

  const dialog = page.getByRole('dialog', { name: '永久删除这 2 个文件？' });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('移动磁盘不支持系统回收站');
  await expect(dialog).toContainText('无法撤销或恢复');
  await expect(dialog).toContainText('配对的 RAW 与 JPEG 文件将一并永久删除');

  // Cancelling never invokes asset.trash
  await dialog.getByRole('button', { name: '取消' }).click();
  await expect(dialog).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __trashCalls: unknown[] }).__trashCalls)).toHaveLength(0);

  // Confirming executes permanent delete with permanent: true and no undo toast
  await thumb.focus();
  await page.keyboard.press('Control+Delete');
  const confirmDialog = page.getByRole('dialog', { name: '永久删除这 2 个文件？' });
  await confirmDialog.getByRole('button', { name: '永久删除' }).click();
  await expect(confirmDialog).toHaveCount(0);

  const calls = await page.evaluate(
    () => (window as unknown as { __trashCalls: Array<Record<string, unknown>> }).__trashCalls,
  );
  expect(calls).toHaveLength(1);
  expect(calls[0]).toMatchObject({ ids: ['jpg-1'], permanent: true });
  await expect(page.getByRole('status')).toContainText('已永久删除 2 个文件（无法恢复）');
  await expect(page.getByRole('button', { name: '撤销' })).toHaveCount(0);
});
