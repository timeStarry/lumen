import { expect, test, type Page } from '@playwright/test';
import { selectChoice, servePreviewImages } from './fixtures';
import { pregenerateResult } from './pregenerate-fixture';
import type { Asset, AssetListOptions, CaptureIndexStatus } from '../../src/model';
import { browserAssetFacets, browserAssetList } from '../../src/workspace';
import { browserCullMarks } from '../../src/library/cull-snapshot';
import { applyBrowserMarks } from '../../src/library/marks';

type Call = { command: string; params: Record<string, unknown> };
async function fixture(
  page: Page,
  count = 410,
  listenerFailures = 0,
  paired = false,
  browserMode = false,
  capturePending = false,
  customize?: (assets: Asset[]) => void,
) {
  const calls: Call[] = [];
  const trashed = new Map<string, { at: number; asset: Asset }>();
  let failedReads = 0;
  let failedLists = 0;
  if (browserMode)
    await page.route('**/src/api.ts', (route) =>
      route.fulfill({
        contentType: 'application/javascript',
        body: `
      export const desktop = false;
      export const IMPORT_SOURCE_EVENT = 'lumen:import-source', takePendingImport = async()=>null;
      export const schedulePreview = (operation) => operation();
      export async function execute(command, params={}) {
        const body = await (await fetch('/__sync_rpc', {method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify({command,params})})).json();
        if(body.error) throw body.error;
        return body.result;
      }
      export const chooseDirectory = async()=>null, chooseSave = async(path)=>path, chooseImage = async()=>null;
      export const openViewerWindow = async()=>'', viewerContext = async()=>({asset_ids:[]}), listVolumes=async()=>[];
      export const readPregenerate = ()=>false, writePregenerate = ()=>{}, pregeneratePreviews = async()=>{}, cancelPregeneration = async()=>false;
      export const readWatchLibraries = ()=>false, writeWatchLibraries = ()=>{}, watchLibraries = async()=>[];
      export const revealInFolder = async()=>{}, openDataDirectory = async()=>{}, openProjectUrl = async()=>{}, openExternal = async()=>{}, chooseExternalApp = async()=>null, ejectVolume = async()=>{};
      export const AI_PACKS_CHANGED_EVENT = 'lumen-ai-packs-changed', AI_OPEN_SETTINGS_EVENT = 'lumen-open-ai-settings';
      export const broadcastAiPacksChanged = ()=>{}, subscribeAiPacksChanged = ()=>()=>{}, requestOpenAiSettingsInManager = async()=>{};
      export const prepareSuperResBase = async()=>({width:100,height:80,cached:true,engine:'builtin',execution_provider:'cpu'});
      export const cancelSuperRes = async()=>true;
      export const getCliStatus = async()=>({bundled:false,binary_path:null,bin_dir:null,on_path:false,version:null,command_name:'lumen-cli',data_dir:'',skill_markdown:'',agent_prompt:''});
      export const installCliToPath = getCliStatus, uninstallCliFromPath = getCliStatus, probeCli = async()=>({ok:false,binary_path:'',latency_ms:0,version:null,summary:''});
      export const chooseSkillExportPath = async()=>null, exportCliSkill = async(p)=>p;
      export const chooseModelFile = async()=>null, chooseRuntimeFile = async()=>null;
    `,
      }),
    );
  const assets: Asset[] = Array.from({ length: count }, (_, i) => ({
    id: `photo-${i}`,
    library_id: 'library',
    filename: `Photo-${String(i).padStart(3, '0')}.jpg`,
    path: `/photos/Photo-${String(i).padStart(3, '0')}.jpg`,
    extension: 'jpg',
    kind: 'raster',
    size: 100,
    width: 100,
    height: 80,
    rating: 0,
    metadata: { Camera: 'Fixture' },
    availability: 'available',
    captured_at: capturePending
      ? ''
      : `2026-10-${String(25 - Math.floor(i / 60)).padStart(2, '0')}T${String(23 - (i % 24)).padStart(2, '0')}:${String(59 - (Math.floor(i / 24) % 60)).padStart(2, '0')}:00`,
    capture_status: capturePending ? 'pending' : 'available',
    modified_at: `2026-10-${String(25 - (i % 20)).padStart(2, '0')}`,
  }));
  customize?.(assets);
  const capture: CaptureIndexStatus = {
    library_id: 'library',
    total: count,
    known: capturePending ? 0 : count,
    missing: 0,
    pending: capturePending ? count : 0,
    job: null,
  };
  if (paired)
    assets[1] = {
      ...assets[1],
      filename: assets[0].filename.replace('.jpg', '.NEF'),
      path: assets[0].path.replace('.jpg', '.NEF'),
      extension: 'nef',
      kind: 'raw',
      rating: 5,
    };
  await page.route('**/__sync_rpc', async (route) => {
    const call = route.request().postDataJSON() as Call;
    calls.push(call);
    if (call.command === 'asset.get' && failedReads > 0) {
      failedReads--;
      await route.fulfill({ json: { error: { message: 'Synthetic unavailable image' } } });
      return;
    }
    if (call.command === 'asset.list' && failedLists > 0) {
      failedLists--;
      await route.fulfill({ json: { error: { message: 'Synthetic unavailable index' } } });
      return;
    }
    let result: unknown;
    switch (call.command) {
      case '$native/pregenerate_previews':
        result = pregenerateResult(call.params);
        break;
      case 'library.list':
        result = [
          {
            id: 'library',
            name: '同步图库',
            root: '/photos',
            created_at: '2026',
            pair_raw_jpeg: paired,
            source_kind: 'local',
            availability: 'online',
          },
        ];
        break;
      case 'storage.list':
        result = [];
        break;
      case 'system.info':
        result = {};
        break;
      case 'asset.list':
        result = browserAssetList(assets, call.params as AssetListOptions, paired);
        break;
      case 'asset.ids': {
        const listed = browserAssetList(
          assets,
          { ...(call.params as AssetListOptions), limit: 100000, offset: 0 },
          paired,
        );
        result = { ids: listed.items.map((item) => item.id), total: listed.total };
        break;
      }
      case 'asset.cull_marks': {
        // Rebuild the live lookup after marks, trash or undo, without reapplying the grid filter.
        const byId = new Map(assets.map((item) => [item.id, item]));
        if (paired && call.params.include_items === true) {
          const rows = browserAssetList(assets, { limit: assets.length }, true);
          for (const row of rows.items) {
            if (!row.variants) continue;
            const variants = row.variants.map((file) => ({ ...file, size: byId.get(file.id)?.size }));
            for (const { id } of variants) byId.set(id, { ...byId.get(id)!, variants });
          }
        }
        result = browserCullMarks(byId, call.params);
        break;
      }
      case 'import.batches':
        result = [];
        break;
      case 'library.capture_index.status':
        result = capture;
        break;
      case 'library.capture_index.start':
        capture.job = {
          id: 'capture-job',
          library_id: 'library',
          status: 'running',
          total: capture.pending,
          processed: 0,
          found: 0,
          missing: 0,
          failed: 0,
        };
        result = capture;
        break;
      case 'library.capture_index.cancel':
        capture.job!.status = 'stopping';
        result = capture;
        break;
      case 'asset.get':
        result = assets.find((a) => a.id === call.params.id);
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
      case 'asset.rate': {
        const asset = assets.find((a) => a.id === call.params.id)!;
        asset.rating = Number(call.params.rating);
        result = asset;
        break;
      }
      case 'asset.flag': {
        const asset = assets.find((a) => a.id === call.params.id)!;
        asset.flag = call.params.flag as Asset['flag'];
        result = asset;
        break;
      }
      case 'asset.mark_batch': {
        const ids = call.params.ids as string[];
        const selected = new Set(ids);
        try {
          result = applyBrowserMarks(assets.filter((a) => selected.has(a.id)), call.params);
        } catch (error) {
          await route.fulfill({json:{error:{code:'E_CONFLICT',message:String(error)}}});
          return;
        }
        break;
      }
      case 'asset.trash': {
        const ids = call.params.ids as string[];
        for (const id of ids) {
          const at = assets.findIndex((item) => item.id === id);
          if (at >= 0) trashed.set(id, { at, asset: assets.splice(at, 1)[0] });
        }
        result = { trashed: ids, failed: [] };
        break;
      }
      case 'asset.restore': {
        const ids = call.params.ids as string[];
        for (const id of ids) {
          const entry = trashed.get(id);
          if (entry) assets.splice(entry.at, 0, entry.asset);
        }
        result = { restored: ids, failed: [] };
        break;
      }
      case 'asset.preview':
        result = { tier: 'p2560' as const, width: 100, height: 80, source: 'fixture' };
        break;
      case 'asset.histogram':
        result = {
          red: Array(256).fill(1),
          green: Array(256).fill(1),
          blue: Array(256).fill(1),
          luminance: Array(256).fill(1),
          pixels: 256,
          source: 'fixture',
        };
        break;
      case 'import.history':
        result = [];
        break;
      case '$native/plugin:dialog|open':
        result = '/Exports';
        break;
      case 'asset.export_original': {
        const destination = String(call.params.destination);
        if (destination === '/Exports/Photo-002.jpg') {
          await route.fulfill({
            json: { error: { message: 'E_EXISTS: Export destination already exists' } },
          });
          return;
        }
        if (destination.startsWith('/Exports/Photo-003')) {
          await route.fulfill({ json: { error: { message: 'E_IO: Synthetic unreadable file' } } });
          return;
        }
        result = { path: destination, bytes: 100 };
        break;
      }
      case 'asset.export': {
        const destination = String(call.params.destination);
        // Photo-002 already has an export on disk; Photo-003 cannot be rendered.
        if (destination === '/Exports/Photo-002-edited.jpg') {
          await route.fulfill({
            json: { error: { message: 'E_EXISTS: Export destination already exists' } },
          });
          return;
        }
        if (destination.startsWith('/Exports/Photo-003')) {
          await route.fulfill({ json: { error: { message: 'E_DECODE: Synthetic broken file' } } });
          return;
        }
        result = { path: destination };
        break;
      }
      case '$native/classify_dropped': {
        // In these fixtures folders have no extension and images end in .jpg.
        const paths = call.params.paths as string[];
        const hasExtension = (path: string) => /\.[a-z]+$/i.test(path);
        result = {
          folders: paths.filter((path) => !hasExtension(path)),
          images: paths.filter((path) => /\.jpg$/i.test(path)),
          ignored: paths.filter((path) => hasExtension(path) && !/\.jpg$/i.test(path)).length,
        };
        break;
      }
      case 'file.open': {
        const path = String(call.params.path);
        result = assets.find((asset) => asset.path === path) ?? {
          ...assets[0],
          id: `opened-${path}`,
          path,
        };
        break;
      }
      case 'asset.facets':
        result = browserAssetFacets(assets, 'library');
        break;
      case 'asset.stats': {
        const listed = browserAssetList(
          assets,
          { ...(call.params as AssetListOptions), limit: 100000, offset: 0 },
          paired,
        ).items;
        const picks = listed.filter((item) => item.flag === 'pick').length;
        const rejects = listed.filter((item) => item.flag === 'reject').length;
        const rated = listed.filter(
          (item) => item.flag !== 'pick' && item.flag !== 'reject' && item.rating > 0,
        ).length;
        const days = new Map<string, number>();
        for (const item of listed)
          if (item.captured_at)
            days.set(
              item.captured_at.slice(0, 10),
              (days.get(item.captured_at.slice(0, 10)) ?? 0) + 1,
            );
        result = {
          photos: listed.length,
          files: listed.length,
          bytes: listed.length * 100,
          picks,
          rejects,
          rated,
          unprocessed: listed.length - picks - rejects - rated,
          undated: 0,
          days: [...days].sort().map(([day, count]) => ({ day, count })),
          cameras: browserAssetFacets(listed, 'library').cameras.map((c) => ({
            name: c.value,
            count: c.count,
          })),
          lenses: browserAssetFacets(listed, 'library').lenses.map((l) => ({
            name: l.value,
            count: l.count,
          })),
          focal: [],
          iso: [{ label: '≤100', min: 0, max: 100, count: listed.length }],
        };
        break;
      }
      default:
        result = null;
    }
    await route.fulfill({ json: { result } });
  });
  await page.addInitScript(
    ({ listenerFailures }) => {
      let nextCallback = 0;
      const callbacks = new Map<number, (event: unknown) => void>();
      const listeners = new Map<string, number>();
      Object.assign(window, {
        isTauri: true,
        __emitTauriEvent: (event: string, payload: unknown) =>
          callbacks.get(listeners.get(event)!)?.({ event, id: 1, payload }),
        __emitAssetUpdate: (payload: unknown) =>
          callbacks.get(listeners.get('asset-updated')!)?.({
            event: 'asset-updated',
            id: 1,
            payload,
          }),
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
        __TAURI_INTERNALS__: {
          convertFileSrc: (p: string, s: string) =>
            'http://' + s + '.localhost/' + encodeURIComponent(p),
          transformCallback: (callback: (event: unknown) => void) => {
            callbacks.set(++nextCallback, callback);
            return nextCallback;
          },
          unregisterCallback: (id: number) => callbacks.delete(id),
          metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
          invoke: async (command: string, params: Record<string, unknown>) => {
            if (command === 'plugin:window|set_theme') return null;
            if (command === 'plugin:window|theme') return 'dark';
            if (command === 'plugin:event|listen') {
              if (params.event === 'asset-updated' && listenerFailures-- > 0)
                throw new Error('Synthetic listener unavailable');
              listeners.set(String(params.event), Number(params.handler));
              return 1;
            }
            if (command.startsWith('plugin:event|')) return null;
            const response = await fetch('/__sync_rpc', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify(
                command === 'execute' ? params : { command: '$native/' + command, params },
              ),
            });
            const body = await response.json();
            if (body.error) throw body.error;
            return body.result;
          },
        },
      });
    },
    { listenerFailures },
  );
  const images = await servePreviewImages(page);
  await page.addInitScript(() => localStorage.setItem('nebulume.filters-open', 'true'));
  await page.goto('/');
  await page.getByRole('button', { name: '打开图片库 同步图库' }).click();
  // The grid is virtualized: count what is loaded via the status attribute/title, while visible text shows total.
  await expect(page.locator('.collection-status')).toHaveAttribute(
    'title',
    new RegExp(`^已载入 ${Math.min(count - (paired ? 1 : 0), 200)} / `),
  );
  await expect(page.locator('.photo-grid .thumbnail').first()).toBeVisible();
  return {
    calls,
    images,
    assets,
    capture,
    failRead: () => failedReads++,
    failList: () => failedLists++,
  };
}
async function emit(
  page: Page,
  asset: Asset,
  change?: 'rating' | 'crop' | 'refresh',
  attached = true,
) {
  await page.evaluate(
    ({ asset, change, attached }) => {
      (window as unknown as { __emitAssetUpdate: (event: unknown) => void }).__emitAssetUpdate({
        id: asset.id,
        change,
        revision: change === 'rating' ? undefined : asset.preview_revision,
        ...(attached ? { asset } : {}),
      });
    },
    { asset, change, attached },
  );
}
async function settle(page: Page, calls: Call[]) {
  await expect(page.locator('.thumbnail[aria-busy="true"]')).toHaveCount(0);
  let count = calls.length;
  await expect
    .poll(async () => {
      await page.waitForTimeout(80);
      const stable = calls.length === count;
      count = calls.length;
      return stable;
    })
    .toBe(true);
}
async function rememberNodes(page: Page) {
  await page.evaluate(() =>
    Object.assign(window, { __nodes: [...document.querySelectorAll('.photo-grid .thumbnail')] }),
  );
}
async function nodesUnchanged(page: Page) {
  return page.evaluate(() => {
    const current = [...document.querySelectorAll('.photo-grid .thumbnail')];
    return (window as unknown as { __nodes: Element[] }).__nodes.every((node) =>
      current.includes(node),
    );
  });
}
async function loadAllPhotos(page: Page, total: number) {
  // Each append moves the sentinel below the viewport. Follow it through every page.
  await expect
    .poll(async () => {
      await page.locator('.collection-scroll').evaluate((el) => (el.scrollTop = el.scrollHeight));
      return (await page.locator('.collection-status').getAttribute('title')) ?? '';
    })
    .toContain(`已载入 ${total} / ${total}`);
}
test('repeated blur/focus preserves all loaded pages, detail, selection, scroll and thumbnail nodes without image/catalog reads', async ({
  page,
}) => {
  const { calls } = await fixture(page);
  await loadAllPhotos(page, 410);
  await page.getByRole('button', { name: '影像详情（I）' }).click();
  await expect(page.getByRole('complementary', { name: '影像详情' })).toBeVisible();
  await page.locator('.collection-scroll').evaluate((el) => (el.scrollTop = 700));
  await settle(page, calls);
  await rememberNodes(page);
  const before = calls.length;
  const selected = await page.locator('.thumbnail.selected').getAttribute('aria-label');
  const scroll = await page.locator('.collection-scroll').evaluate((el) => el.scrollTop);
  await page.evaluate(() => {
    for (let i = 0; i < 5; i++) {
      window.dispatchEvent(new Event('blur'));
      window.dispatchEvent(new Event('focus'));
    }
  });
  await page.waitForTimeout(250);
  expect(calls.slice(before)).toEqual([]);
  expect(await nodesUnchanged(page)).toBe(true);
  expect(await page.locator('.collection-scroll').evaluate((el) => el.scrollTop)).toBe(scroll);
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute('aria-label', selected!);
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 410 \/ 410/);
  await expect(page.getByRole('complementary', { name: '影像详情' })).toBeVisible();
});
test('rating updates fields only; crop and refresh invalidate only the changed asset pixels', async ({
  page,
}) => {
  const { calls, images, assets } = await fixture(page, 8);
  await page.getByRole('button', { name: '影像详情（I）' }).click();
  await expect(page.getByRole('complementary', { name: '影像详情' })).toBeVisible();
  await settle(page, calls);
  await rememberNodes(page);
  let before = calls.length;
  let imagesBefore = images.length;
  assets[0].rating = 4;
  await emit(page, assets[0], 'rating');
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，4 星',
  );
  expect(calls.slice(before)).toEqual([]);
  expect(images.slice(imagesBefore)).toEqual([]);
  expect(await nodesUnchanged(page)).toBe(true);
  assets[0].crop = { x: 0, y: 0, width: 0.5, height: 1 };
  assets[0].preview_revision = 100;
  before = calls.length;
  imagesBefore = images.length;
  await emit(page, assets[0], 'crop');
  await expect.poll(() => images.slice(imagesBefore).map((i) => i.revision)).toEqual(['100']);
  await expect
    .poll(() => calls.slice(before).filter((c) => c.command === 'asset.histogram').length)
    .toBe(1);
  expect(
    calls.slice(before).every((c) => c.command === 'asset.histogram' && c.params.id === 'photo-0'),
  ).toBe(true);
  expect(images.slice(imagesBefore).every((i) => i.id === 'photo-0')).toBe(true);
  expect(await nodesUnchanged(page)).toBe(true);
  before = calls.length;
  imagesBefore = images.length;
  assets[0].preview_revision = 200;
  await emit(page, assets[0], 'refresh');
  await expect.poll(() => images.slice(imagesBefore).map((i) => i.revision)).toEqual(['200']);
  await expect
    .poll(() => calls.slice(before).filter((c) => c.command === 'asset.histogram').length)
    .toBe(1);
  expect(
    calls.slice(before).every((c) => c.command === 'asset.histogram' && c.params.id === 'photo-0'),
  ).toBe(true);
  expect(images.slice(imagesBefore).every((i) => i.id === 'photo-0')).toBe(true);
});
test('rating sort reconciles the loaded window in the background without remounting its thumbnails or detail', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page);
  await selectChoice(page.getByLabel('排序字段'), 'rating');
  await expect
    .poll(() => calls.filter((c) => c.command === 'asset.list').at(-1)?.params.sort_by)
    .toBe('rating');
  await loadAllPhotos(page, 410);
  await page.getByRole('button', { name: '影像详情（I）' }).click();
  await expect(page.getByRole('complementary', { name: '影像详情' })).toBeVisible();
  await page.locator('.collection-scroll').evaluate((el) => (el.scrollTop = 600));
  await settle(page, calls);
  await rememberNodes(page);
  const selected = await page.locator('.thumbnail.selected').getAttribute('aria-label');
  const before = calls.length;
  // photo-90 lies within the already loaded window but is not selected.
  assets[90].rating = 5;
  await emit(page, assets[90], 'rating');
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-090.jpg，5 星',
  );
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 410 \/ /);
  expect(calls.slice(before).filter((c) => c.command === 'asset.list')).toHaveLength(1);
  expect(calls.slice(before).find((c) => c.command === 'asset.list')?.params.limit).toBe(410);
  expect(
    calls.slice(before).filter((c) => ['asset.get', 'asset.histogram'].includes(c.command)),
  ).toEqual([]);
  expect(await nodesUnchanged(page)).toBe(true);
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute('aria-label', selected!);
  expect(await page.locator('.collection-scroll').evaluate((el) => el.scrollTop)).toBe(600);
});
test('legacy id event precisely reads one asset and a rating filter can change a paired representative', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 4, 0, true);
  await selectChoice(page.getByLabel('最低评级筛选'), '3');
  await expect(page.locator('.photo-grid .thumbnail')).toHaveCount(1);
  await expect(page.locator('.photo-grid .thumbnail')).toHaveAttribute(
    'aria-label',
    'Photo-000.NEF，5 星',
  );
  const before = calls.length;
  assets[0].rating = 4;
  await emit(page, assets[0], undefined, false);
  await expect(page.locator('.photo-grid .thumbnail')).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，4 星',
  );
  expect(
    calls
      .slice(before)
      .filter((c) => c.command === 'asset.get')
      .map((c) => c.params.id),
  ).toEqual(['photo-0']);
  expect(calls.slice(before).filter((c) => c.command === 'asset.list')).toHaveLength(1);
});
test('a creation time refresh reconciles the whole loaded catalog in the selected direction', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 4);
  assets.forEach((asset, index) => {
    asset.created_at = `2026-10-${String(index + 1).padStart(2, '0')}T00:00:00Z`;
  });
  await selectChoice(page.getByLabel('排序字段'), 'created_at');
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-003.jpg，0 星',
  );
  await page.getByRole('button', { name: /^排序方向：降序/ }).click();
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，0 星',
  );
  await settle(page, calls);
  const before = calls.length;
  assets[3].created_at = '2020-01-01T00:00:00Z';
  // Older viewers attach the updated asset without classifying the change.
  await emit(page, assets[3]);
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-003.jpg，0 星',
  );
  const queries = calls.slice(before).filter((call) => call.command === 'asset.list');
  expect(queries).toHaveLength(1);
  expect(queries[0].params).toMatchObject({
    sort_by: 'created_at',
    sort_direction: 'asc',
    offset: 0,
  });
});
test('capture metadata updates reorder the authoritative catalog without decoding thumbnails or histograms again', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 8);
  await expect(page.getByLabel('排序字段')).toHaveAttribute('data-value', 'captured_at');
  await page.getByRole('button', { name: '影像详情（I）' }).click();
  await expect(page.getByRole('complementary', { name: '影像详情' })).toBeVisible();
  await settle(page, calls);
  await rememberNodes(page);
  const before = calls.length;
  assets[0].captured_at = '2020-01-01T08:30:00';
  assets[0].metadata.Captured = '2020:01:01 08:30:00';
  await emit(page, assets[0]);
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-001.jpg，0 星',
  );
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，0 星',
  );
  await settle(page, calls);
  expect(calls.slice(before).filter((call) => call.command === 'asset.list')).toHaveLength(1);
  expect(
    calls
      .slice(before)
      .filter((call) => ['asset.preview', 'asset.histogram'].includes(call.command)),
  ).toEqual([]);
  expect(await nodesUnchanged(page)).toBe(true);
});
test('capture indexing starts explicitly from the library menu, remains independent of navigation, and cancellation preserves results with one catalog reconciliation', async ({
  page,
}) => {
  const { calls, assets, capture } = await fixture(page, 8, 0, false, false, true);
  await expect(page.getByRole('button', { name: '索引拍摄时间', exact: true })).toHaveCount(0);
  expect(calls.filter((call) => call.command === 'library.capture_index.start')).toEqual([]);
  const openMore = () =>
    page.locator('.nl-page-header:visible').getByRole('button', { name: '更多' }).click();
  await openMore();
  await page.getByRole('menuitem', { name: '补全拍摄时间…' }).click();
  const pill = page.getByRole('button', { name: /^后台任务：拍摄时间索引/ });
  await expect(pill).toBeVisible();
  await pill.click();
  await expect(page.getByRole('progressbar', { name: '拍摄时间索引进度' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: '扫描更新', exact: true })).toBeEnabled();
  const nav = page.getByRole('navigation', { name: '主导航' });
  await nav.getByRole('button', { name: '设置', exact: true }).click();
  expect(calls.filter((call) => call.command === 'library.capture_index.cancel')).toEqual([]);
  await nav.getByRole('button', { name: '图片库', exact: true }).click();
  await page.getByRole('button', { name: '打开图片库 同步图库' }).click();
  await expect(pill).toBeVisible();
  // Establish the baseline from this gallery's loaded images, not the previous visit's RPCs.
  await expect(page.locator('.photo-grid .thumbnail')).toHaveCount(8);
  await expect(page.locator('.photo-grid .thumbnail img')).toHaveCount(8);
  await expect
    .poll(() =>
      page
        .locator('.photo-grid .thumbnail img')
        .evaluateAll((images) =>
          images.every(
            (image) =>
              (image as HTMLImageElement).complete && (image as HTMLImageElement).naturalWidth > 0,
          ),
        ),
    )
    .toBe(true);
  await settle(page, calls);
  await page.evaluate(() =>
    Object.assign(window, {
      __captureImages: [...document.querySelectorAll('.photo-grid .thumbnail img')],
    }),
  );
  await rememberNodes(page);
  const selected = await page.locator('.thumbnail.selected').getAttribute('aria-label');
  await pill.click();
  await expect(page.getByRole('progressbar', { name: '拍摄时间索引进度' })).toBeVisible();
  const before = calls.length;
  await page.getByRole('button', { name: '停止拍摄时间索引' }).click();
  await expect(page.getByRole('button', { name: '停止拍摄时间索引' })).toBeDisabled();
  expect(
    calls.filter((call) => call.command === 'library.capture_index.cancel').at(-1)?.params,
  ).toEqual({ library_id: 'library', job_id: 'capture-job' });
  assets[0].captured_at = '2026-10-17T08:30:00';
  assets[0].capture_status = 'available';
  capture.known = 1;
  capture.pending = 7;
  Object.assign(capture.job!, { status: 'cancelled', processed: 1, found: 1 });
  await expect(page.getByText('已停止，已读取的结果已保留。')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，0 星',
  );
  await settle(page, calls);
  expect(calls.slice(before).filter((call) => call.command === 'asset.list')).toHaveLength(1);
  expect(
    calls
      .slice(before)
      .filter((call) => ['asset.preview', 'asset.histogram'].includes(call.command)),
  ).toEqual([]);
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute('aria-label', selected!);
  expect(await nodesUnchanged(page)).toBe(true);
  expect(
    await page.evaluate(() => {
      const current = [...document.querySelectorAll('.photo-grid .thumbnail img')];
      return (window as unknown as { __captureImages: Element[] }).__captureImages.every((image) =>
        current.includes(image),
      );
    }),
  ).toBe(true);
  await openMore();
  await expect(page.getByRole('menuitem', { name: '补全拍摄时间…' })).toBeEnabled();
  await page.keyboard.press('Escape');
  const finished = calls.length;
  await page.waitForTimeout(1200);
  expect(calls.slice(finished)).toEqual([]);
});
test('capture index failure leaves unread photos pending and exposes retry without claiming missing EXIF', async ({
  page,
}) => {
  const { calls, capture } = await fixture(page, 4, 0, false, false, true);
  const more = page.locator('.nl-page-header:visible').getByRole('button', { name: '更多' });
  await more.click();
  await page.getByRole('menuitem', { name: '补全拍摄时间…' }).click();
  const pill = page.getByRole('button', { name: /^后台任务：拍摄时间索引/ });
  await expect(pill).toBeVisible();
  Object.assign(capture.job!, {
    status: 'failed',
    processed: 1,
    failed: 1,
    error: '此远端不支持有界元信息读取。',
  });
  await expect(page.getByRole('alert').filter({ hasText: '此远端不支持有界元信息读取。' })).toBeVisible();
  await more.click();
  const retry = page.getByRole('menuitem', { name: '补全拍摄时间…' });
  await expect(retry).toBeEnabled();
  await expect(retry).toHaveAttribute('title', /未获得 0 · 待索引 4/);
  await retry.click();
  await expect(pill).toBeVisible();
  await pill.click();
  await expect(page.getByRole('progressbar', { name: '拍摄时间索引进度' })).toBeVisible();
  expect(calls.filter((call) => call.command === 'library.capture_index.start')).toHaveLength(2);
});
test('capture indexing completes with known and missing counts, reconciles once and does not repeat work on return', async ({
  page,
}, testInfo) => {
  const { calls, assets, capture } = await fixture(page, 4, 0, false, false, true);
  const more = page.locator('.nl-page-header:visible').getByRole('button', { name: '更多' });
  await more.click();
  await page.getByRole('menuitem', { name: '补全拍摄时间…' }).click();
  const pill = page.getByRole('button', { name: /^后台任务：拍摄时间索引/ });
  await expect(pill).toBeVisible();
  await page.setViewportSize({ width: 1024, height: 768 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );
  await page.screenshot({ path: testInfo.outputPath('capture-index-running.png') });
  await settle(page, calls);
  const before = calls.length;
  assets[0].captured_at = '2026-10-17T08:30:00';
  assets[0].capture_status = 'available';
  assets.slice(1).forEach((asset) => (asset.capture_status = 'missing'));
  Object.assign(capture, { known: 1, missing: 3, pending: 0 });
  Object.assign(capture.job!, { status: 'completed', processed: 4, found: 1, missing: 3 });
  await expect(page.getByText(/拍摄时间索引完成（已知 1 · 未获得 3 · 待索引 0）。/)).toBeVisible();
  await settle(page, calls);
  expect(calls.slice(before).filter((call) => call.command === 'asset.list')).toHaveLength(1);
  await more.click();
  await expect(page.getByRole('menuitem', { name: '补全拍摄时间…' })).toHaveAttribute(
    'title',
    /已知 1 · 未获得 3 · 待索引 0/,
  );
  await page.keyboard.press('Escape');
  await page.screenshot({ path: testInfo.outputPath('capture-index-completed.png') });
  await selectChoice(page.getByLabel('排序字段'), 'filename');
  await expect
    .poll(() => calls.filter((call) => call.command === 'asset.list').at(-1)?.params.sort_by)
    .toBe('filename');
  await settle(page, calls);
  const reenter = calls.length;
  await selectChoice(page.getByLabel('排序字段'), 'captured_at');
  await expect
    .poll(() => calls.slice(reenter).filter((call) => call.command === 'asset.list').length)
    .toBe(1);
  await page.waitForTimeout(250);
  expect(calls.slice(reenter).filter((call) => call.command === 'asset.list')).toHaveLength(1);
  expect(calls.filter((call) => call.command === 'library.capture_index.start')).toHaveLength(1);
});
test('failed listener registration is visible and retryable without a full focus refresh', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 3, 1);
  await expect(page.getByRole('alert')).toContainText('无法监听查看器变更');
  await settle(page, calls);
  const before = calls.length;
  await page.getByRole('button', { name: '重试影像同步' }).click();
  await expect(page.getByText('无法监听查看器变更', { exact: false })).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  expect(calls.slice(before)).toEqual([]);
  assets[0].rating = 3;
  await emit(page, assets[0], 'rating');
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，3 星',
  );
});

test('focus retries only an actual failed asset event, then becomes network silent again', async ({
  page,
}) => {
  const { calls, assets, failRead } = await fixture(page, 3);
  await settle(page, calls);
  failRead();
  assets[0].rating = 2;
  await emit(page, assets[0], 'rating', false);
  await expect(page.getByRole('alert')).toContainText('影像变更尚未同步');
  const before = calls.length;
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(page.locator('.thumbnail.selected')).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，2 星',
  );
  expect(calls.slice(before).map((call) => call.command)).toEqual(['asset.get']);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.waitForTimeout(100);
  expect(calls.slice(before).map((call) => call.command)).toEqual(['asset.get']);
});

test('closing the browser overlay keeps its direct rating update without reloading the collection', async ({
  page,
}) => {
  const { calls } = await fixture(page, 8, 0, false, true);
  await settle(page, calls);
  await rememberNodes(page);
  await page.locator('.thumbnail').first().dblclick();
  await expect(page.locator('.viewer .photo-stage')).toBeVisible();
  await page.keyboard.press('4');
  await expect.poll(() => calls.filter((call) => call.command === 'asset.mark_batch').length).toBe(1);
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    'Photo-000.jpg，4 星',
  );
  await settle(page, calls);
  const before = calls.length;
  await page.keyboard.press('Escape');
  await expect(page.locator('.viewer')).toHaveCount(0);
  await page.waitForTimeout(100);
  expect(calls.slice(before)).toEqual([]);
  expect(await nodesUnchanged(page)).toBe(true);
});

test('failed background membership reconciliation remains retryable after the asset fields were already patched', async ({
  page,
}) => {
  const { calls, assets, failList } = await fixture(page, 1);
  await page.getByLabel('搜索照片').fill('Fixture');
  await expect
    .poll(() => calls.filter((call) => call.command === 'asset.list').at(-1)?.params.query)
    .toBe('Fixture');
  await settle(page, calls);
  failList();
  assets[0].metadata = { Camera: 'Changed' };
  assets[0].preview_revision = 300;
  await emit(page, assets[0], 'refresh');
  await expect(page.getByText('影像变更尚未同步', { exact: false })).toBeVisible();
  await expect(page.locator('.photo-grid .thumbnail')).toHaveCount(1);
  const before = calls.length;
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(page.locator('.photo-grid .thumbnail')).toHaveCount(0);
  expect(calls.slice(before).filter((call) => call.command === 'asset.list')).toHaveLength(1);
  expect(calls.slice(before).filter((call) => call.command === 'asset.get')).toHaveLength(0);
  await expect(page.getByText('影像变更尚未同步', { exact: false })).toHaveCount(0);
});

test('scrolling near the end loads the next page automatically and a failed page stops until retried', async ({
  page,
}) => {
  const { calls, failList } = await fixture(page);
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 200 \/ /);
  const pages = () =>
    calls.filter((call) => call.command === 'asset.list' && Number(call.params.offset) > 0);
  failList();
  await page
    .locator('.collection-scroll')
    .evaluate((element) => (element.scrollTop = element.scrollHeight));
  await expect.poll(() => pages().length).toBe(1);
  await expect(page.getByRole('alert')).toContainText('Synthetic unavailable index');
  await page
    .locator('.collection-scroll')
    .evaluate((element) => (element.scrollTop = element.scrollHeight - 1));
  await page.waitForTimeout(300);
  expect(pages()).toHaveLength(1);
  await page.getByRole('button', { name: '载入更多（200 / 410）' }).click();
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 400 \/ /);
  await page
    .locator('.collection-scroll')
    .evaluate((element) => (element.scrollTop = element.scrollHeight));
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 410 \/ /);
  await expect(page.getByRole('button', { name: /载入更多/ })).toHaveCount(0);
});

test('shift and ctrl clicks build a selection that is rated and flagged in one batch', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 12);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells).toHaveCount(12);
  await cells.nth(1).click();
  await cells.nth(4).click({ modifiers: ['Shift'] });
  await cells.nth(7).click({ modifiers: ['ControlOrMeta'] });
  const bar = page.getByRole('toolbar', { name: '批量操作' });
  await expect(bar).toContainText('已选 5 张');
  await page.keyboard.press('4');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.mark_batch')?.params)
    .toMatchObject({ rating: 4 });
  const batch = calls.find((call) => call.command === 'asset.mark_batch')!;
  expect((batch.params.ids as string[]).sort()).toEqual(
    [1, 2, 3, 4, 7].map((index) => assets[index].id).sort(),
  );
  expect(calls.some((call) => call.command === 'asset.rate')).toBe(false);
  await bar.getByRole('button', { name: '淘汰' }).click();
  await expect
    .poll(() => calls.filter((call) => call.command === 'asset.mark_batch').length)
    .toBe(2);
  expect(calls.filter((call) => call.command === 'asset.mark_batch').at(-1)!.params).toMatchObject({
    flag: 'reject',
  });
  await page.keyboard.press('Escape');
  await expect(bar).toHaveCount(0);
  await expect(page.locator('.photo-grid .thumbnail.selected')).toHaveCount(1);
});

test('select all marks every loaded photo and a plain click returns to one photo', async ({
  page,
}) => {
  const { calls } = await fixture(page, 6);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells).toHaveCount(6);
  await cells.first().click();
  await page.keyboard.press('ControlOrMeta+a');
  await expect(page.getByRole('toolbar', { name: '批量操作' })).toContainText('已选 6 张');
  await page.keyboard.press('p');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.mark_batch')?.params.flag)
    .toBe('pick');
  await cells.nth(2).click();
  await expect(page.getByRole('toolbar', { name: '批量操作' })).toHaveCount(0);
  await page.keyboard.press('3');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.mark_batch' && call.params.rating !== undefined)?.params.rating)
    .toBe(3);
});

test('arrow keys move by photo and row, Home and End jump, and only one thumbnail is tabbable', async ({
  page,
}) => {
  await fixture(page, 24);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells).toHaveCount(24);
  await expect(page.locator('.photo-grid .thumbnail[tabindex="0"]')).toHaveCount(1);
  await cells.first().click();
  await expect(cells.first()).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(cells.nth(1)).toBeFocused();
  await expect(cells.nth(1)).toHaveClass(/focused/);
  // Positions relative to the grid, since moving focus may scroll it.
  const start = await cells.nth(1).evaluate((cell) => {
    const grid = cell.closest('.photo-grid')!.getBoundingClientRect();
    const r = cell.getBoundingClientRect();
    return { bottom: r.bottom - grid.top, center: r.left + r.width / 2 - grid.left };
  });
  await page.keyboard.press('ArrowDown');
  // Focus follows one frame after the grid scrolls the row into view.
  await expect(cells.nth(1)).not.toBeFocused();
  // Rows hold different numbers of photos: Down lands on the next row, on the
  // photo whose center is horizontally nearest the one it left.
  const landed = await page.evaluate((center) => {
    const focused = document.activeElement as HTMLElement;
    const grid = focused.closest('.photo-grid')!.getBoundingClientRect();
    const box = focused.getBoundingClientRect();
    const row = [...document.querySelectorAll<HTMLElement>('.photo-grid .thumbnail')].filter(
      (cell) => Math.abs(cell.getBoundingClientRect().top - box.top) < 1,
    );
    const distance = (cell: HTMLElement) => {
      const r = cell.getBoundingClientRect();
      return Math.abs(r.left + r.width / 2 - grid.left - center);
    };
    return {
      top: box.top - grid.top,
      nearest: row.every((cell) => distance(focused) <= distance(cell)),
    };
  }, start.center);
  expect(landed.top).toBeGreaterThan(start.bottom - 1);
  expect(landed.nearest).toBe(true);
  await page.keyboard.press('ArrowUp');
  await expect(cells.nth(1)).toBeFocused();
  await page.keyboard.press('End');
  await expect(cells.nth(23)).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(cells.nth(23)).toBeFocused();
  await page.keyboard.press('Home');
  await expect(cells.first()).toBeFocused();
  await expect(page.locator('.photo-grid .thumbnail[tabindex="0"]')).toHaveCount(1);
  await page.keyboard.press('Shift+ArrowRight');
  await page.keyboard.press('Shift+ArrowRight');
  await expect(page.getByRole('toolbar', { name: '批量操作' })).toContainText('已选 3 张');
});

test('right-click opens a concise action menu for the photo or selection without flat star clutter', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 8);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells).toHaveCount(8);
  await cells.nth(2).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: `${assets[2].filename} 操作` });
  await expect(menu).toBeVisible();
  await expect(menu.getByRole('menuitem').first()).toBeFocused();
  await expect(cells.nth(2)).toHaveClass(/focused/);
  // Flat star/flag/color options are removed from the right-click menu; primary actions remain.
  await expect(menu.getByRole('menuitem', { name: /评为/ })).toHaveCount(0);
  await expect(menu.getByRole('menuitem', { name: '留用' })).toHaveCount(0);
  for (const label of [
    '在查看器中打开',
    '在新窗口中打开',
    '从此照片开始选图',
    '加入精选集…',
    '导出原片…',
    '导出成片（JPEG）…',
    '移到废纸篓',
  ]) {
    await expect(menu.getByRole('menuitem', { name: label })).toBeVisible();
  }
  await menu.getByRole('menuitem', { name: '在新窗口中打开' }).click();
  await expect(menu).toHaveCount(0);
  await expect
    .poll(() => calls.find((call) => call.command === '$native/open_viewer')?.params)
    .toMatchObject({ assetId: assets[2].id });
  await cells.nth(0).click();
  await cells.nth(3).click({ modifiers: ['Shift'] });
  await cells.nth(1).click({ button: 'right' });
  const batchMenu = page.getByRole('menu', { name: '所选 4 张照片 操作' });
  await expect(batchMenu).toBeVisible();
  await expect(batchMenu.getByRole('menuitem', { name: '导出所选 4 张原片…' })).toBeVisible();
  await expect(batchMenu.getByRole('menuitem', { name: '导出所选 4 张成片（JPEG）…' })).toBeVisible();
  await batchMenu.getByRole('menuitem', { name: '将所选 4 张移到废纸篓' }).click();
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.trash')?.params)
    .toEqual({
      ids: ['photo-0', 'photo-1', 'photo-2', 'photo-3'],
      expected_members: {
        'photo-0': ['photo-0'],
        'photo-1': ['photo-1'],
        'photo-2': ['photo-2'],
        'photo-3': ['photo-3'],
      },
    });
});

test('the context menu opens from the keyboard, closes on Escape and returns focus', async ({
  page,
}) => {
  const { assets } = await fixture(page, 4);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells).toHaveCount(4);
  await cells.nth(1).click();
  await page.keyboard.press('Shift+F10');
  const menu = page.getByRole('menu', { name: `${assets[1].filename} 操作` });
  await expect(menu).toBeVisible();
  await page.keyboard.press('ArrowDown');
  await expect(menu.getByRole('menuitem').nth(1)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await expect(cells.nth(1)).toBeFocused();
  await expect(page.locator('.asset-inspector')).toHaveCount(0);
});

test('the grid mounts only rows near the viewport however many photos are loaded', async ({
  page,
}) => {
  const { images } = await fixture(page, 2000);
  const status = page.locator('.collection-status');
  const scroller = page.locator('.collection-scroll');
  const mounted = () => page.locator('.photo-grid .thumbnail').count();
  const firstLabel = await page
    .locator('.photo-grid .thumbnail')
    .first()
    .getAttribute('aria-label');
  for (const loaded of [400, 600, 800]) {
    await scroller.evaluate((element) => (element.scrollTop = element.scrollHeight));
    await expect(status).toHaveAttribute('title', new RegExp(`^已载入 ${loaded} / `));
  }
  const atEnd = await mounted();
  expect(atEnd).toBeGreaterThan(0);
  expect(atEnd).toBeLessThan(150);
  // The spacer keeps the full scroll height, so the scrollbar spans every loaded row.
  const { scrollHeight, clientHeight } = await scroller.evaluate((element) => ({
    scrollHeight: element.scrollHeight,
    clientHeight: element.clientHeight,
  }));
  expect(scrollHeight).toBeGreaterThan(clientHeight * 10);
  await scroller.evaluate((element) => (element.scrollTop = 0));
  await expect(page.locator('.photo-grid .thumbnail').first()).toHaveAttribute(
    'aria-label',
    firstLabel!,
  );
  expect(await mounted()).toBeLessThan(150);
  // Unmounted cells never requested images.
  expect(new Set(images.map((image) => image.id)).size).toBeLessThan(400);
});

test('keyboard moves past the rendered rows scroll the focused photo into view', async ({
  page,
}) => {
  await fixture(page, 600);
  const cells = page.locator('.photo-grid .thumbnail');
  const firstId = await cells.first().getAttribute('data-asset-id');
  await cells.first().click();
  await page.keyboard.press('End');
  const focused = page.locator('.photo-grid .thumbnail.focused');
  await expect(focused).toBeFocused();
  await expect(focused).toBeInViewport();
  // End reaches the last loaded photo, which was not mounted before the jump.
  expect(await focused.getAttribute('data-asset-id')).not.toBe(firstId);
  await expect(page.locator(`.photo-grid .thumbnail[data-asset-id="${firstId}"]`)).toHaveCount(0);
  await page.keyboard.press('Home');
  const first = page.locator(`.photo-grid .thumbnail[data-asset-id="${firstId}"]`);
  await expect(first).toBeFocused();
  await expect(first).toBeInViewport();
  for (let i = 0; i < 3; i++) await page.keyboard.press('PageDown');
  await expect(focused).toBeFocused();
  await expect(focused).toBeInViewport();
});

async function drag(page: Page, type: 'enter' | 'over' | 'drop' | 'leave', paths: string[] = []) {
  await page.evaluate(
    ({ type, paths }) => {
      const emit = (
        window as unknown as { __emitTauriEvent: (event: string, payload: unknown) => void }
      ).__emitTauriEvent;
      const position = { x: 200, y: 200 };
      emit(`tauri://drag-${type}`, type === 'leave' ? null : { paths, position });
    },
    { type, paths },
  );
}

test('dropping a folder opens the new library dialog with that folder filled in', async ({
  page,
}) => {
  const { calls } = await fixture(page, 4);
  await drag(page, 'enter', ['/Users/me/Pictures/Iceland 2026']);
  await expect(page.locator('.drop-overlay')).toBeVisible();
  await drag(page, 'over');
  await drag(page, 'drop', ['/Users/me/Pictures/Iceland 2026']);
  await expect(page.locator('.drop-overlay')).toHaveCount(0);
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByLabel('本地目录', { exact: true })).toHaveValue(
    '/Users/me/Pictures/Iceland 2026',
  );
  await expect(dialog.getByLabel('图片库名称')).toHaveValue('Iceland 2026');
  expect(calls.some((call) => call.command === 'library.add')).toBe(false);
});

test('dropping images opens them in the viewer and leaving hides the overlay', async ({ page }) => {
  const { calls, assets } = await fixture(page, 4);
  await drag(page, 'enter', [assets[1].path]);
  await expect(page.locator('.drop-overlay')).toBeVisible();
  await drag(page, 'leave');
  await expect(page.locator('.drop-overlay')).toHaveCount(0);
  await drag(page, 'drop', [assets[1].path, assets[2].path, '/tmp/readme.txt']);
  await expect
    .poll(() => calls.find((call) => call.command === '$native/open_viewer')?.params)
    .toMatchObject({ assetId: assets[1].id, assetIds: [assets[1].id, assets[2].id] });
  expect(calls.filter((call) => call.command === 'file.open')).toHaveLength(2);
});

test('dropping only unsupported files explains why nothing happened', async ({ page }) => {
  await fixture(page, 2);
  await drag(page, 'drop', ['/tmp/notes.txt']);
  await expect(page.getByRole('alert')).toContainText('不是文件夹或支持的影像文件');
});

test('camera, lens and date filters are sent with every page and clear with the filters', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 6, 0, false, false, false, (assets) => {
    assets.forEach((asset, index) => {
      asset.metadata = {
        Camera: index < 4 ? 'NIKON Z 6' : 'X-T5',
        Lens: index % 2 ? 'NIKKOR Z 50mm' : 'NIKKOR Z 24-70mm',
      };
      asset.captured_at = `2026-10-${String(10 + index).padStart(2, '0')}T00:00:00`;
    });
  });
  expect(assets).toHaveLength(6);
  const lastList = () => calls.filter((call) => call.command === 'asset.list').at(-1)?.params;
  const camera = page.getByLabel('机身筛选');
  await camera.click();
  const cameraPopover = page.locator('.nl-select-popover[role="listbox"]');
  await expect(cameraPopover.locator('[role="option"] .nl-select-option-label')).toHaveText([
    '所有机身',
    'NIKON Z 6（4）',
    'X-T5（2）',
  ]);
  await cameraPopover.locator('[role="option"][data-value="NIKON Z 6"]').click();
  await expect.poll(lastList).toMatchObject({ camera: 'NIKON Z 6' });
  await selectChoice(page.getByLabel('镜头筛选'), 'NIKKOR Z 50mm');
  await page.getByLabel('拍摄日期起').fill('2026-10-11');
  await page.getByLabel('拍摄日期止').fill('2026-10-13');
  await expect.poll(lastList).toMatchObject({
    camera: 'NIKON Z 6',
    lens: 'NIKKOR Z 50mm',
    captured_from: '2026-10-11',
    captured_to: '2026-10-13',
  });
  await expect(page.locator('.collection-status')).toContainText('2 张');
  await page.getByLabel('拍摄日期起').fill('2026-10-20');
  await expect(page.getByRole('heading', { name: '没有匹配的照片' })).toBeVisible();
  await page.getByRole('button', { name: '清除筛选' }).click();
  await expect.poll(lastList).toEqual(expect.not.objectContaining({ camera: expect.anything() }));
  await expect(camera).toHaveAttribute('data-value', '');
  await expect(page.getByLabel('拍摄日期起')).toHaveValue('');
  await expect(page.locator('.collection-status')).toContainText('6 张');
});

test('active filters show as removable chips and the panel remembers whether it is open', async ({
  page,
}) => {
  const { calls } = await fixture(page, 6);
  const panel = page.getByRole('group', { name: '筛选条件' });
  const toggle = page.getByRole('button', { name: /^筛选/ });
  await expect(panel).toBeVisible();
  await selectChoice(page.getByLabel('文件格式筛选'), 'jpeg');
  await selectChoice(page.getByLabel('旗标筛选'), 'pick');
  await expect(toggle).toContainText('2');
  await toggle.click();
  await expect(panel).toHaveCount(0);
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  const chips = page.getByLabel('当前筛选').locator('.filter-chip, .nl-chip');
  await expect(chips).toHaveText(['留用', 'JPEG']);
  await page.getByRole('button', { name: '移除筛选：留用' }).click();
  await expect(chips).toHaveText(['JPEG']);
  // The earlier JPEG + 留用 request also has format jpeg, so wait for one without the flag.
  await expect
    .poll(() => {
      const params = calls.filter((call) => call.command === 'asset.list').at(-1)?.params;
      return params && { format: params.format, flag: params.flag ?? null };
    })
    .toEqual({ format: 'jpeg', flag: null });
  expect(await page.evaluate(() => localStorage.getItem('nebulume.filters-open'))).toBe('false');
});

test('the inspector shows the selected photo at once and keeps its layout while detail loads', async ({
  page,
}) => {
  await fixture(page);
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/__sync_rpc', async (route) => {
    if ((route.request().postDataJSON() as Call).command === 'asset.get') await held;
    await route.fallback();
  });
  const selected = await page.locator('.thumbnail.selected').getAttribute('aria-label');
  await page.getByRole('button', { name: '影像详情（I）' }).click();
  const inspector = page.getByRole('complementary', { name: '影像详情' });
  await expect(inspector).toHaveAttribute('aria-busy', 'true');
  await expect(inspector.locator('.inspector-heading h2')).toHaveText(selected!.split('，')[0]);
  await expect(inspector.locator('.spinner')).toHaveCount(0);
  release();
  await expect(inspector).not.toHaveAttribute('aria-busy');
});

test('batch export copies originals directly and renders JPEG deliveries without overwriting', async ({
  page,
}) => {
  const { calls } = await fixture(page, 12);
  const cells = page.locator('.photo-grid .thumbnail');
  await cells.nth(1).click();
  await cells.nth(3).click({ modifiers: ['Shift'] });
  const bar = page.getByRole('toolbar', { name: '批量操作' });
  await expect(bar).toContainText('已选 3 张');

  // 1. Single-format selection exports originals directly with collision numbering.
  await bar.getByRole('button', { name: '导出' }).click();
  await bar.getByRole('menuitem', { name: '导出原片…' }).click();
  await expect(page.getByRole('alert')).toContainText('已导出 2 个原片，1 个失败');
  await expect(page.getByRole('alert')).toContainText('Photo-003.jpg');
  const originals = calls
    .filter((call) => call.command === 'asset.export_original')
    .map((call) => call.params.destination);
  expect(originals).toEqual([
    '/Exports/Photo-001.jpg',
    '/Exports/Photo-002.jpg',
    '/Exports/Photo-002-2.jpg',
    '/Exports/Photo-003.jpg',
  ]);

  // 2. Preset JPEG delivery export opens ExportDialog, preserves Escape inside Select, and renders JPEGs.
  await bar.getByRole('button', { name: '导出' }).click();
  await bar.getByRole('menuitem', { name: '导出成片（JPEG）…' }).click();
  const dialog = page.getByRole('dialog', { name: '导出 3 张成片' });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('导出预设').click();
  await expect(page.locator('.nl-select-popover[role="listbox"]')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.nl-select-popover[role="listbox"]')).toHaveCount(0);
  await expect(dialog).toBeVisible();
  await dialog.getByRole('button', { name: '浏览…', exact: true }).click();
  await dialog.getByRole('button', { name: '导出 3 张', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('已导出 2 张，1 张失败');
  const exports = calls
    .filter((call) => call.command === 'asset.export')
    .map((call) => call.params.destination);
  expect(exports).toEqual([
    '/Exports/Photo-001-edited.jpg',
    '/Exports/Photo-002-edited.jpg',
    '/Exports/Photo-002-edited-2.jpg',
    '/Exports/Photo-003-edited.jpg',
  ]);
});

test('sticky day header stays pinned cleanly at the scroll viewport top across multi-screen sections', async ({
  page,
}) => {
  await fixture(page, 200);
  const scroller = page.locator('.collection-scroll');
  for (const offset of [80, 220, 480, 760, 1100]) {
    await scroller.evaluate((el, top) => {
      el.scrollTop = top;
    }, offset);
    await expect
      .poll(() =>
        page.evaluate(() => {
          const scrollEl = document.querySelector('.collection-scroll')!;
          const scrollRect = scrollEl.getBoundingClientRect();
          const heads = [...document.querySelectorAll<HTMLElement>('.day-head')];
          // Find the header whose section currently spans the top edge of the scroll viewport.
          const active = heads.find((head) => {
            const section = head.closest('.day-section') as HTMLElement | null;
            if (!section) return false;
            const sRect = section.getBoundingClientRect();
            return sRect.top <= scrollRect.top + 1 && sRect.bottom >= scrollRect.top + head.offsetHeight;
          });
          if (!active) return null;
          const hRect = active.getBoundingClientRect();
          return {
            position: getComputedStyle(active).position,
            drift: Math.abs(hRect.top - scrollRect.top),
          };
        }),
      )
      .toEqual({ position: 'sticky', drift: expect.any(Number) });
    const drift = await page.evaluate(() => {
      const scrollRect = document.querySelector('.collection-scroll')!.getBoundingClientRect();
      const heads = [...document.querySelectorAll<HTMLElement>('.day-head')];
      const active = heads.find((head) => {
        const sRect = head.closest('.day-section')!.getBoundingClientRect();
        return sRect.top <= scrollRect.top + 1 && sRect.bottom >= scrollRect.top + head.offsetHeight;
      })!;
      return Math.abs(active.getBoundingClientRect().top - scrollRect.top);
    });
    expect(drift).toBeLessThanOrEqual(1.5);
  }
});

test('a change in a watched library folder refreshes the open grid in place', async ({ page }) => {
  const { calls, assets } = await fixture(page, 12);
  await expect(page.locator('.collection-status')).toContainText('12 张');
  await expect
    .poll(() => calls.find((call) => call.command === '$native/watch_libraries')?.params)
    .toEqual({ enabled: true });
  await rememberNodes(page);
  assets.push({
    ...assets[0],
    id: 'photo-new',
    filename: 'Photo-new.jpg',
    path: '/photos/new.jpg',
  });
  await page.evaluate(() =>
    (
      window as unknown as { __emitTauriEvent: (event: string, payload: unknown) => void }
    ).__emitTauriEvent('library-changed', { library_id: 'library', indexed: 1, moved: 0 }),
  );
  await expect(page.locator('.collection-status')).toContainText('13 张');
  // Existing cells are kept, not remounted.
  expect(await nodesUnchanged(page)).toBe(true);
});

test('opening a photo zooms it out of its tile and closing returns to the photo shown', async ({
  page,
}) => {
  await fixture(page, 8, 0, false, true);
  const cells = page.locator('.photo-grid .thumbnail');
  await expect(cells.first().locator('img')).toBeVisible();
  const tile = (await cells.first().boundingBox())!;
  // The ghost lives for a few hundred milliseconds, so record it as it is added, not by polling.
  await page.evaluate(() => {
    const seen: { left: number; top: number; width: number }[] = [];
    Object.assign(window, { __zoomGhosts: seen });
    new MutationObserver((records) => {
      for (const record of records)
        for (const node of record.addedNodes)
          if (node instanceof HTMLElement && node.classList.contains('zoom-ghost'))
            seen.push({
              left: parseFloat(node.style.left),
              top: parseFloat(node.style.top),
              width: parseFloat(node.style.width),
            });
    }).observe(document.body, { childList: true });
  });
  await cells.first().dblclick();
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();
  // A copy of the tile's image starts exactly where the tile is and grows into the stage.
  const ghost = page.locator('.zoom-ghost');
  const ghosts = () =>
    page.evaluate(
      () =>
        (window as unknown as { __zoomGhosts: { left: number; top: number; width: number }[] })
          .__zoomGhosts,
    );
  await expect.poll(async () => (await ghosts()).length).toBe(1);
  const [start] = await ghosts();
  expect(Math.abs(start.left - tile.x)).toBeLessThan(2);
  expect(Math.abs(start.width - tile.width)).toBeLessThan(2);
  await expect(ghost).toHaveCount(0);
  // Move to the next photo, then close: the grid comes back focused on it.
  await page.keyboard.press('ArrowRight');
  await expect(viewer.getByLabel('第 2 张，共 8 张')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(viewer).toHaveCount(0);
  await expect(page.locator('.thumbnail.focused')).toHaveAttribute(
    'aria-label',
    (await cells.nth(1).getAttribute('aria-label'))!,
  );
});

test('the overview counts the filtered library and every figure leads back to its photos', async ({
  page,
}) => {
  const { calls } = await fixture(page, 12, 0, false, false, false, (assets) => {
    assets[0].flag = 'pick';
    assets[0].metadata = { Camera: 'NIKON Z 30' };
    assets[1].flag = 'pick';
    assets[1].metadata = { Camera: 'NIKON Z 30' };
    assets[2].flag = 'reject';
    assets[3].rating = 3;
  });
  await expect(page.locator('.collection-status')).toContainText('12 张');
  await page.getByRole('tab', { name: '概览' }).click();
  const overview = page.getByLabel('图片库概览');
  await expect(overview).toContainText('12 张照片');
  await expect(overview.getByRole('button', { name: '留用 2 张' })).toContainText('16.7%');
  await expect(overview.getByRole('button', { name: '未标记 8 张' })).toBeVisible();
  expect(calls.find((call) => call.command === 'asset.stats')?.params).toMatchObject({
    library_id: 'library',
  });
  // A segment of the culling bar becomes a filter on the photo wall.
  await overview.getByRole('button', { name: '未标记 8 张' }).click();
  await expect(page.getByRole('tab', { name: '照片' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.locator('.filter-chip, .nl-chip').filter({ hasText: '未标记' })).toBeVisible();
  await expect
    .poll(() => calls.filter((call) => call.command === 'asset.list').at(-1)?.params)
    .toMatchObject({ review_state: 'unmarked' });
  await expect(page.locator('.collection-status')).toContainText('8 张');
  // The overview then follows the same filter as the grid and hides grid-only presentation controls.
  await page.keyboard.press('Meta+3');
  await expect(overview).toContainText('8 张照片');
  await expect(page.locator('.library-toolbar').getByLabel('排序字段')).toHaveCount(0);
  await expect(page.locator('.library-toolbar').getByLabel('缩略图大小')).toHaveCount(0);
  // Clearing the filter while staying on Overview immediately updates Overview back to full stats.
  await page.getByRole('button', { name: '移除筛选：未标记' }).click();
  await expect(page.locator('.collection-status')).toContainText('12 张');
  await expect(overview).toContainText('12 张照片');
  await expect(overview.getByRole('button', { name: '留用 2 张' })).toContainText('16.7%');
  // Drilling into a camera syncs the first-class camera filter bar control, and Clear All restores Overview.
  await overview.getByRole('button', { name: /NIKON Z 30/ }).click();
  await expect(page.getByRole('tab', { name: '照片' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByLabel('机身筛选')).toHaveAttribute('data-value', 'NIKON Z 30');
  await page.keyboard.press('Meta+3');
  await expect(overview).toContainText('2 张照片');
  await page.getByRole('button', { name: '清除全部' }).click();
  await expect(overview).toContainText('12 张照片');
});

test('the library toolbar folds view controls into 显示选项 at narrow widths with zero overlap', async ({
  page,
}) => {
  await fixture(page, 8, 0, false, false, true);
  const toolbar = page.locator('.library-toolbar');
  const assertNoToolbarOverlap = async () => {
    const overlaps = await toolbar.evaluate((el) => {
      const bounds = el.getBoundingClientRect();
      const items = [...el.querySelectorAll<HTMLElement>(
        '.library-query, .filter-toggle, .nl-chip, .library-view-tools > *',
      )].map((item) => ({ name: item.className, r: item.getBoundingClientRect() }))
        .filter(({ r }) => r.width && r.height);
      const failures: string[] = [];
      for (const [i, { r, name }] of items.entries()) {
        if (r.left < bounds.left - 0.5 || r.right > bounds.right + 0.5 ||
            r.top < bounds.top - 0.5 || r.bottom > bounds.bottom + 0.5)
          failures.push(name + ' outside toolbar');
        for (const other of items.slice(i+1)) {
          if (Math.min(other.r.right, r.right) - Math.max(other.r.left, r.left) > 0.5 &&
              Math.min(other.r.bottom, r.bottom) - Math.max(other.r.top, r.top) > 0.5)
            failures.push(name + ' vs ' + other.name);
        }
      }
      return failures;
    });
    expect(overlaps).toEqual([]);
  };

  // Wide (1440): controls are flat inline; 显示选项 is absent.
  await expect(toolbar.getByLabel('缩略图大小')).toBeVisible();
  await expect(toolbar.getByRole('button', { name: '显示选项' })).toHaveCount(0);
  await assertNoToolbarOverlap();

  // Medium (960 with 220px sidebar -> 684px toolbar): slider & toggles fold into 显示选项; sort stays inline.
  await page.setViewportSize({ width: 960, height: 640 });
  await expect(toolbar.getByRole('button', { name: '显示选项' })).toBeVisible();
  await expect(toolbar.getByLabel('缩略图大小')).toHaveCount(0);
  await expect(toolbar.getByLabel('排序字段')).toBeVisible();
  await assertNoToolbarOverlap();

  // Interact with controls inside 显示选项 popover and verify Escape returns focus.
  const viewTrigger = toolbar.getByRole('button', { name: '显示选项' });
  await viewTrigger.click();
  const popover = page.getByRole('dialog', { name: '显示选项' });
  await expect(popover).toBeVisible();
  await popover.getByRole('switch', { name: '隐藏淘汰' }).click();
  await expect(page.getByLabel('当前筛选')).toContainText('隐藏淘汰');
  await page.keyboard.press('Escape');
  await expect(popover).toHaveCount(0);
  await expect(viewTrigger).toBeFocused();

  // Narrow (560 drawer mode): sort controls also move into 显示选项 and nothing overlaps.
  await page.setViewportSize({ width: 560, height: 640 });
  await expect(toolbar.getByLabel('排序字段')).toHaveCount(0);
  await assertNoToolbarOverlap();
  await viewTrigger.click();
  await expect(popover.getByLabel('排序字段')).toBeVisible();
});

test('⌘⌫ moves the selected photo to the Trash and the toast puts it back', async ({ page }) => {
  const { calls } = await fixture(page, 6);
  await expect(page.locator('.collection-status')).toContainText('6 张');
  const second = page.locator('.thumbnail').nth(1);
  const name = await second.getAttribute('aria-label');
  await second.click();
  await page.keyboard.press('Meta+Backspace');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.trash')?.params)
    .toEqual({ ids: ['photo-1'], expected_members: { 'photo-1': ['photo-1'] } });
  await expect(page.locator('.collection-status')).toContainText('5 张');
  // Selection moves on to the photo that took its place.
  await expect(page.locator('.thumbnail').nth(1)).toBeFocused();
  await page.getByRole('button', { name: '撤销' }).click();
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.restore')?.params)
    .toEqual({ ids: ['photo-1'] });
  await expect(page.locator('.collection-status')).toContainText('6 张');
  await expect(page.getByRole('button', { name: name! })).toBeVisible();
});

test('a keyboard rating shows the HUD, applies at once and ⌘Z restores the previous value', async ({
  page,
}) => {
  const { calls } = await fixture(page, 6);
  await expect(page.locator('.collection-status')).toContainText('6 张');
  const first = page.locator('.thumbnail').first();
  await first.click();
  await page.keyboard.press('3');
  await expect(page.getByTestId('hud')).toContainText('★★★');
  await expect(first).toHaveAttribute('aria-label', /3 星/);
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.mark_batch')?.params)
    .toEqual({ ids: ['photo-0'], rating: 3, return_changes: true });
  await page.keyboard.press('x');
  await expect(page.getByTestId('hud')).toContainText('淘汰');
  await expect.poll(() => calls.filter((call) => call.command === 'asset.mark_batch' && call.params.flag === 'reject').length).toBe(1);
  // Undo goes back one step at a time: the flag first, then the rating.
  await page.keyboard.press('Meta+z');
  await expect(page.getByTestId('hud')).toContainText('已撤销');
  // Each step restores only the affected field, guarded against a newer change.
  const batches = () => calls.filter((call) => call.command === 'asset.mark_batch');
  await expect
    .poll(() => batches().at(-1)?.params)
    .toEqual({ ids: ['photo-0'], restore:[{id:'photo-0',before:{flag:'none'},after:{flag:'reject'}}] });
  await page.keyboard.press('Meta+z');
  await expect
    .poll(() => batches().at(-1)?.params)
    .toEqual({ ids: ['photo-0'], restore:[{id:'photo-0',before:{rating:0},after:{rating:3}}] });
  await expect(first).toHaveAttribute('aria-label', /0 星/);
});

test('⌘Z puts trashed photos back without clicking the toast', async ({ page }) => {
  const { calls } = await fixture(page, 6);
  await expect(page.locator('.collection-status')).toContainText('6 张');
  await page.locator('.thumbnail').nth(2).click();
  await page.keyboard.press('Meta+Backspace');
  await expect(page.locator('.collection-status')).toContainText('5 张');
  await expect(page.getByRole('button', { name: /撤销/ })).toContainText(/⌘Z|Ctrl\+Z/);
  await page.keyboard.press('Meta+z');
  await expect
    .poll(() => calls.find((call) => call.command === 'asset.restore')?.params)
    .toEqual({ ids: ['photo-2'] });
  await expect(page.locator('.collection-status')).toContainText('6 张');
  await expect(page.getByRole('button', { name: /撤销/ })).toHaveCount(0);
});

test('a failed rating write restores the previous value and explains why', async ({ page }) => {
  await fixture(page, 4);
  await expect(page.locator('.collection-status')).toContainText('4 张');
  await page.route('**/__sync_rpc', async (route) => {
    const body = route.request().postDataJSON() as { command: string };
    if (body.command === 'asset.mark_batch')
      return route.fulfill({ json: { error: { code: 'E_IO', message: '磁盘只读' } } });
    return route.fallback();
  });
  const first = page.locator('.thumbnail').first();
  await first.click();
  await page.keyboard.press('5');
  await expect(page.getByRole('alert')).toContainText('标记未保存');
  await expect(first).toHaveAttribute('aria-label', /0 星/);
});

test('full-filter ⌘A selects unloaded pages via asset.ids, ⌘B toggles sidebar, Space quick-previews, and background scan stays non-blocking', async ({
  page,
}) => {
  const { calls, assets } = await fixture(page, 410);
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 200 \/ 410/);

  // 1. ⌘A selects all 410 matching photos via asset.ids even though only 200 are loaded in DOM
  await page.locator('.photo-grid .thumbnail').first().click();
  await page.keyboard.press('ControlOrMeta+a');
  const dock = page.getByRole('toolbar', { name: '批量操作' });
  await expect(dock).toContainText('已选 410 张');
  await dock.getByRole('button', { name: '留用' }).click();
  await expect.poll(() => assets.filter((a) => a.flag === 'pick').length).toBe(410);
  assets[275].rating = 4;
  await page.keyboard.press('ControlOrMeta+z');
  await expect.poll(() => assets.filter((a) => a.flag === 'pick').length).toBe(0);
  expect(assets[275].rating).toBe(4);
  await page.keyboard.press('Escape');
  await expect(dock).toHaveCount(0);

  // 2. ⌘B collapses and expands the library sidebar
  await expect(page.getByRole('button', { name: /收起图片库侧栏（(?:⌘B|Ctrl\+B)）/ })).toBeVisible();
  await page.keyboard.press('ControlOrMeta+b');
  await expect(page.getByRole('button', { name: /收起图片库侧栏（(?:⌘B|Ctrl\+B)）/ })).toHaveCount(0);
  await expect(page.getByRole('button', { name: /展开图片库侧栏（(?:⌘B|Ctrl\+B)）/ })).toBeVisible();
  await page.keyboard.press('ControlOrMeta+b');
  await expect(page.getByRole('button', { name: /收起图片库侧栏（(?:⌘B|Ctrl\+B)）/ })).toBeVisible();

  // 3. Space opens quick preview on the focused thumbnail and Space closes it cleanly
  await page.locator('.photo-grid .thumbnail').first().focus();
  await page.keyboard.press('Space');
  const viewer = page.getByRole('dialog', { name: '沉浸影像查看器' });
  await expect(viewer).toBeVisible();
  await page.keyboard.press('Space');
  await expect(viewer).toHaveCount(0);

  // 4. Background scan shows TaskPill without locking 选片 tab or grid rating
  let releaseScan!: () => void;
  const scanGate = new Promise<void>((resolve) => (releaseScan = resolve));
  await page.route('**/__sync_rpc', async (route) => {
    const body = route.request().postDataJSON() as { command: string };
    if (body.command === 'library.scan') {
      await scanGate;
      return route.fulfill({ json: { result: { indexed: 0, skipped: 410, errors: [] } } });
    }
    return route.fallback();
  });
  await page.getByRole('button', { name: '扫描更新' }).click();
  await expect(page.locator('.task-pill-trigger')).toContainText('扫描 同步图库');
  await expect(page.getByRole('tab', { name: '选片' })).not.toBeDisabled();
  await page.locator('.photo-grid .thumbnail').first().click();
  await page.keyboard.press('4');
  await expect
    .poll(() => calls.find((c) => c.command === 'asset.mark_batch' && c.params.rating !== undefined)?.params)
    .toEqual({ ids: ['photo-0'], rating: 4, return_changes: true });
  releaseScan();
  await expect(page.locator('.nl-toast').filter({ hasText: '扫描完成' })).toBeVisible();
});

test('an older select-all reply cannot override a newer single selection',async({page})=>{
  await fixture(page,410);
  let release!:()=>void;
  let pending=false;
  const response=new Promise<void>(resolve=>{release=resolve;});
  await page.route('**/__sync_rpc',async(route)=>{
    if(route.request().postDataJSON().command!=='asset.ids') return route.fallback();
    pending=true;
    await response;
    return route.fallback();
  });
  const cells=page.locator('.thumbnail');
  await cells.first().click();
  await page.keyboard.press('ControlOrMeta+a');
  try {
    await expect.poll(()=>pending).toBe(true);
    await cells.nth(3).click();
  } finally { release(); }
  await page.waitForLoadState('networkidle');
  await expect(page.getByRole('toolbar',{name:'批量操作'})).toHaveCount(0);
  await expect(cells.nth(3)).toHaveClass(/selected/);
});

test('a rejected trash moves focus immediately and restores the original selection on failure',async({page})=>{
  await fixture(page,6);
  let release!:()=>void;
  const response=new Promise<void>(resolve=>{release=resolve;});
  await page.route('**/__sync_rpc',async(route)=>{
    if(route.request().postDataJSON().command!=='asset.trash') return route.fallback();
    await response;
    await route.fulfill({json:{error:{message:'回收站不可用'}}});
  });
  const second=page.locator('.thumbnail').nth(1);
  const name=await second.getAttribute('aria-label');
  await second.click();
  await page.keyboard.press('ControlOrMeta+Backspace');
  try {
    await expect(page.locator('.collection-status')).toContainText('5 张');
    await expect(page.getByRole('button',{name:name!})).toHaveCount(0);
    await expect(second).toBeFocused();
  } finally { release(); }
  await expect(page.locator('.collection-status')).toContainText('6 张');
  await expect(page.getByText(/回收站不可用/)).toBeVisible();
  await expect(page.getByRole('button',{name:name!})).toHaveClass(/selected/);
  await expect(page.getByRole('button',{name:'撤销'})).toHaveCount(0);
});

test('at 960px the inspector never covers a photo and the single selection bar follows keyboard and clicks', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 600 });
  const { assets } = await fixture(page, 18);
  const bar = page.getByRole('group', { name: '当前照片' });
  await expect(page.locator('.thumbnail.focused')).toBeVisible();
  await expect(bar).toHaveCount(0);
  await page.keyboard.press('ArrowRight');
  await expect(bar).toContainText('Photo-001.jpg');
  await bar.getByRole('button', { name: '留用当前照片' }).click();
  await expect.poll(() => assets[1].flag).toBe('pick');
  await expect(bar.getByRole('button', { name: '留用当前照片' })).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('4');
  await expect(page.locator('.thumbnail.focused .tile-rating')).toHaveText('★4');
  await page.keyboard.press('i');
  const inspector = page.locator('.asset-inspector');
  await expect(inspector).toBeVisible();
  await expect.poll(async () => {
    const grid = await page.locator('.collection-scroll').boundingBox();
    const aside = await inspector.boundingBox();
    return grid!.x + grid!.width <= aside!.x + 1 && grid!.width >= 300;
  }).toBe(true);
  await page.keyboard.press('Shift+ArrowDown');
  await expect(bar).toHaveCount(0);
  await expect(page.getByRole('toolbar', { name: '批量操作' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(bar).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(bar).toHaveCount(0);
  await page.locator('.thumbnail').first().click();
  await expect(bar).toContainText('Photo-000.jpg');
  await bar.getByRole('button', { name: '收起照片操作栏' }).click();
  await expect(bar).toHaveCount(0);
});

test('a failed new filter never leaves unrelated photos actionable and can be retried in place', async ({ page }) => {
  const { calls, failList } = await fixture(page, 12);
  await page.locator('.thumbnail').first().click();
  failList();
  const search = page.getByLabel('搜索照片');
  await search.fill('Photo-005');
  await search.blur();
  await page.keyboard.press('3');
  await expect(page.getByRole('alert')).toContainText('Synthetic unavailable index');
  await expect(page.locator('.thumbnail')).toHaveCount(0);
  await expect(page.getByText('没有匹配的照片')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+Backspace');
  expect(calls.some((c) => ['asset.trash', 'asset.rate', 'asset.mark_batch'].includes(c.command))).toBe(false);
  await page.getByRole('button', { name: '重新读取' }).click();
  await expect(page.locator('.thumbnail')).toHaveCount(1);
  await expect(page.locator('.thumbnail')).toHaveAttribute('aria-label', 'Photo-005.jpg，0 星');
  await expect(search).toHaveValue('Photo-005');
});

test('returning from settings keeps the same selected photo and loaded window without listing again', async ({ page }) => {
  const { calls } = await fixture(page, 410);
  await loadAllPhotos(page, 410);
  const scroll = page.locator('.collection-scroll');
  await scroll.evaluate((element) => element.scrollTop = 2300);
  await expect.poll(() => scroll.evaluate((element) => element.scrollTop)).toBe(2300);
  const tile = page.locator('.thumbnail').filter({visible:true}).nth(8);
  await tile.click();
  const selected = await page.locator('.thumbnail.focused').getAttribute('data-asset-id');
  const top = await scroll.evaluate((element) => element.scrollTop);
  const reads = () => calls.filter((c) => c.command === 'asset.list').length;
  const before = reads();
  const rail = page.getByRole('navigation', { name: '主导航' });
  await rail.getByRole('button', { name: '设置', exact: true }).click();
  await expect(scroll).toHaveCount(0);
  await rail.getByRole('button', { name: '图片库', exact: true }).click();
  await expect(page.locator('.collection-status')).toHaveAttribute('title', /^已载入 410 \/ 410/);
  await expect.poll(() => scroll.evaluate((element) => element.scrollTop)).toBe(top);
  await expect(page.locator('.thumbnail.focused')).toHaveAttribute('data-asset-id', selected!);
  expect(reads()).toBe(before);
});

for (const succeeds of [true, false]) {
  test(`immediate Ctrl+A and a rating never write a partial page when asset.ids ${succeeds ? 'finishes' : 'fails'}`, async ({ page }) => {
    const { calls, assets } = await fixture(page, 410);
    let release!: () => void;
    const response = new Promise<void>((resolve) => { release = resolve; });
    await page.route('**/__sync_rpc', async (route) => {
      if (route.request().postDataJSON().command !== 'asset.ids') return route.fallback();
      await response;
      if (succeeds) return route.fallback();
      await route.fulfill({ json: { error: { code: 'E_IO', message: 'index unavailable' } } });
    });
    const marked = () => calls.filter((c) => c.command === 'asset.mark_batch' || c.command === 'asset.rate');
    await page.locator('.thumbnail').first().click();
    await page.keyboard.press('ControlOrMeta+a');
    try {
      await expect(page.getByText(/正在全选 410 张匹配照片/)).toBeVisible();
      await page.keyboard.press('4');
      await page.keyboard.press('ControlOrMeta+Backspace');
      await expect(page.getByRole('toolbar', { name: '批量操作' })).toHaveCount(0);
      expect(marked()).toHaveLength(0);
    } finally {
      release();
    }
    if (succeeds) {
      await expect.poll(() => assets.filter((a) => a.rating === 4).length).toBe(410);
      expect(marked()).toHaveLength(1);
    } else {
      await expect(page.getByRole('alert')).toContainText('未能全选');
      expect(marked()).toHaveLength(0);
      await expect(page.locator('.thumbnail.selected')).toHaveCount(1);
    }
    expect(calls.some((c) => c.command === 'asset.trash')).toBe(false);
  });
}

test('undo pressed while a move is in flight restores that move, not the previous rating', async ({page}) => {
  const { calls } = await fixture(page, 6);
  let release!: () => void;
  const paused = new Promise<void>((resolve) => { release = resolve; });
  await page.route('**/__sync_rpc', async (route) => {
    if (route.request().postDataJSON().command === 'asset.trash') await paused;
    return route.fallback();
  });
  const first = page.locator('.photo-grid .thumbnail').first();
  await first.click();
  await page.keyboard.press('4');
  await expect(first).toHaveAttribute('aria-label', /4 星/);
  await page.keyboard.press('ControlOrMeta+Backspace');
  try {
    await expect(page.locator('.collection-status')).toContainText('5 张');
    await page.keyboard.press('ControlOrMeta+z');
    expect(calls.some((call) => call.command === 'asset.restore')).toBe(false);
  } finally { release(); }
  await expect.poll(() => calls.filter((call) => call.command === 'asset.restore').length).toBe(1);
  await expect(page.locator('.collection-status')).toContainText('6 张');
  await expect(first).toHaveAttribute('aria-label', /4 星/);
  await expect(first).toHaveClass(/selected/);
  await expect(page.getByRole('button', { name: /撤销/ })).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+z');
  await expect(first).toHaveAttribute('aria-label', /0 星/);
});

test('the first navigation key removes the zoom layer and advances without waiting for its duration', async ({page}) => {
  await fixture(page, 8, 0, false, true);
  const first = page.locator('.thumbnail').first();
  await expect(first.locator('img')).toBeVisible();
  await page.evaluate(() => {
    new MutationObserver((records, observer) => {
      if (!records.some((record) => [...record.addedNodes].some((node) =>
        node instanceof HTMLElement && node.classList.contains('zoom-ghost')))) return;
      observer.disconnect();
      requestAnimationFrame(() => {
        const hadGhost = !!document.querySelector('.zoom-ghost');
        window.dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowRight', bubbles:true, cancelable:true}));
        const removed = !document.querySelector('.zoom-ghost');
        document.body.dataset.interrupt = [hadGhost, removed].join(',');
      });
    }).observe(document.body, {childList:true});
  });
  await first.dblclick();
  await expect(page.locator('body')).toHaveAttribute('data-interrupt', 'true,true');
  await expect(page.getByLabel('第 2 张，共 8 张')).toBeVisible();
});

test('Ctrl+A protects the shown files from new pairs and records an unloaded companion', async ({ page }) => {
  const { calls, assets } = await fixture(page, 410);
  const cells = page.locator('.photo-grid .thumbnail');
  const first = (await cells.first().getAttribute('data-asset-id'))!;
  const excluded = (await cells.nth(1).getAttribute('data-asset-id'))!;
  let last = '';
  let requested: unknown;
  await page.route('**/__sync_rpc', async (route) => {
    const { command, params } = route.request().postDataJSON();
    if (command !== 'asset.ids') return route.fallback();
    requested = params.include_companions;
    const ordered = browserAssetList(assets, { ...params, limit: 100000, offset: 0 }, false);
    const ids = ordered.items.map(({ id }) => id);
    last = ids.at(-1)!;
    await route.fulfill({
      json: {
        result: {
          ids,
          total: ids.length,
          file_total: ids.length + 2,
          companions: { [first]: 'new-raw', [last]: 'unloaded-raw' },
        },
      },
    });
  });
  await page.locator('.thumbnail').first().click();
  await page.keyboard.press('ControlOrMeta+a');
  const dock = page.getByRole('toolbar', { name: '批量操作' });
  await expect(dock).toContainText('已选 410 张');
  expect(requested).toBe(true);
  await page.locator(`.thumbnail[data-asset-id="${excluded}"]`).click({ modifiers: ['ControlOrMeta'] });
  await expect(dock).toContainText('已选 409 张');
  await page.keyboard.press('ControlOrMeta+Backspace');
  const moved = () => calls.find((call) => call.command === 'asset.trash')?.params;
  await expect.poll(moved).toBeDefined();
  const groups = moved()!.expected_members as Record<string, string[]>;
  expect(Object.keys(groups)).toHaveLength(409);
  expect(groups[first]).toEqual([first]);
  expect(groups[excluded]).toBeUndefined();
  expect(groups[last]).toEqual([last, 'unloaded-raw']);
  expect(moved()!.expected_flag).toBeUndefined();
});

test('a conflicted rating can be deferred to reach a trash receipt, then retried', async ({ page }) => {
  const { assets, calls } = await fixture(page, 6);
  const [first, later] = assets;
  await page.locator(`.thumbnail[data-asset-id="${first.id}"]`).click();
  await page.keyboard.press('ControlOrMeta+Backspace');
  const restoreOffer = page.getByRole('status').filter({ hasText: '已把 1 个文件移到废纸篓' });
  await expect(restoreOffer.getByRole('button')).toHaveAttribute('aria-keyshortcuts', /Z/i);
  await page.locator(`.thumbnail[data-asset-id="${later.id}"]`).click();
  await page.keyboard.press('5');
  await expect.poll(() => later.rating).toBe(5);
  await expect(restoreOffer.getByRole('button')).not.toHaveAttribute('aria-keyshortcuts', /Z/i);
  later.rating = 3;
  await page.keyboard.press('ControlOrMeta+z');
  const failure = page.getByRole('alert').filter({ hasText: /撤销失败/ });
  await expect(failure.getByRole('button', { name: '重试撤销' })).toBeVisible();
  await failure.getByRole('button', { name: '暂时跳过' }).click();
  await expect(failure).toHaveCount(0);
  expect(calls.some((call) => call.command === 'asset.restore')).toBe(false);
  expect(later.rating).toBe(3);
  let release!: () => void;
  let restoring = false;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  await page.route('**/__sync_rpc', async (route) => {
    if (route.request().postDataJSON().command === 'asset.restore') {
      restoring = true;
      await gate;
    }
    await route.fallback();
  });
  try {
    await page.keyboard.press('ControlOrMeta+z');
    await expect.poll(() => restoring).toBe(true);
    await page.keyboard.press('ControlOrMeta+z');
    expect(later.rating).toBe(3);
  } finally { release(); }
  await expect.poll(() => assets.includes(first)).toBe(true);
  await expect(failure).toBeVisible();
  await expect(failure.getByRole('button', { name: '暂时跳过' })).toHaveCount(0);
  later.rating = 5;
  await failure.getByRole('button', { name: '重试撤销' }).click();
  await expect.poll(() => later.rating).toBe(0);
  await expect(failure).toHaveCount(0);
});
