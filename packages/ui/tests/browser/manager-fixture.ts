import { type Page } from '@playwright/test';
import { servePreviewImages } from './fixtures';
import { browserCullMarks } from '../../src/library/cull-snapshot';
import { applyBrowserMarks } from '../../src/library/marks';
import { pregenerateResult } from './pregenerate-fixture';
import type { Asset, Library, StorageConfig } from '../../src/model';

export type Call = { command: string; params: Record<string, unknown> };
export const local: Library = {
  id: 'library-local',
  name: '本地摄影',
  root: 'D:\\Photos',
  created_at: '2026-10-01',
  storage_id: 'local',
  source_kind: 'local',
  source_name: '照片磁盘',
  source_prefix: '',
};
export const remote: Library = {
  ...local,
  id: 'library-nas',
  name: 'NAS 旅行',
  root: 'D:\\Cache\\internal',
  storage_id: 'nas',
  source_kind: 'webdav',
  source_endpoint: 'https://nas.local/dav/',
  source_prefix: 'trips/',
  source_name: '家庭 NAS',
};
export const nas: StorageConfig = {
  id: 'nas',
  name: '家庭 NAS',
  kind: 'webdav',
  endpoint: 'https://nas.local/dav/',
  connected: false,
  remember_credentials: true,
  credential_status: 'system',
};
export const photo: Asset = {
  id: 'photo-a',
  library_id: local.id,
  filename: 'Mountain.png',
  path: 'D:\\Photos\\Mountain.png',
  extension: 'png',
  kind: 'raster',
  size: 12000,
  width: 960,
  height: 640,
  rating: 0,
  metadata: { Camera: 'Fixture camera' },
  availability: 'available',
  modified_at: '2026-10-01T10:00:00Z',
};

export async function fixture(page: Page, handler?: (call: Call) => unknown | Promise<unknown>) {
  const calls: Call[] = [];
  const libs = [local, remote];
  const stored = { ...photo };
  await page.route('**/__management_rpc', async (route) => {
    const call = route.request().postDataJSON() as Call;
    calls.push(call);
    try {
      let result = await handler?.(call);
      if (result === undefined)
        switch (call.command) {
          case 'library.list':
            result = libs;
            break;
          case 'storage.list':
            result = [nas];
            break;
          case 'storage.check':
            result = {
              id: String(call.params.id),
              connected: true,
              availability: 'online',
              credential_status: 'system',
              checked_at: '2026-11-13T00:00:00Z',
              error: null,
            };
            break;
          case 'storage.probe':
            result = {
              id: 'probe',
              connected: true,
              availability: 'online',
              credential_status: 'system',
              checked_at: '2026-11-13T00:00:00Z',
              error: null,
            };
            break;
          case 'storage.write_check':
            result = {
              id: String(call.params.id),
              write_capability: 'verified',
              checked_at: '2026-11-13T00:00:00Z',
            };
            break;
          case 'system.info':
            result = { originals_read_only: true };
            break;
          case 'asset.list':
            result = { items: [{ ...stored, library_id: call.params.library_id }], total: 1 };
            break;
          case 'asset.ids':
            result = { ids: [photo.id], total: 1 };
            break;
          case 'asset.cull_marks':
            result = browserCullMarks(new Map([[stored.id, stored]]), call.params);
            break;
          case 'asset.facets':
            result = { cameras: [], lenses: [], captured: { first: null, last: null } };
            break;
          case 'library.folders':
            result = { total: 1, folders: [] };
            break;
          case '$native/watch_libraries':
            result = null;
            break;
          case 'import.batches':
            result = [];
            break;
          case 'library.capture_index.status':
            result = {
              library_id: call.params.library_id,
              total: 1,
              known: 1,
              missing: 0,
              pending: 0,
              job: null,
            };
            break;
          case 'asset.mark_batch':
            result = applyBrowserMarks([stored], call.params);
            break;
          case 'asset.get':
            result = stored;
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
          case 'asset.preview':
            result = { tier: 'p2560' as const, width: 1, height: 1, source: 'test fixture' };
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
          case '$native/open_viewer':
            result = 'viewer-test';
            break;
          case '$native/viewer_context':
            result = { asset_id: photo.id, asset_ids: [photo.id] };
            break;
          case 'card.list':
          case 'preset.list':
            result = [];
            break;
          case 'library.fingerprint.status':
            result = {
              library_id: call.params.library_id,
              total: 1,
              known: 0,
              pending: 1,
              pending_bytes: 12000,
              remote: call.params.library_id === remote.id,
              job: null,
            };
            break;
          case 'card.identify':
            result = { status: 'unknown', candidates: [] };
            break;
          case '$native/list_volumes':
            result = [
              {
                id: 'card',
                name: 'CAMERA CARD',
                path: 'E:\\',
                kind: 'removable',
                removable: true,
                available_bytes: 100000,
              },
            ];
            break;
          case '$native/plugin:window|theme':
            result = 'dark';
            break;
          case '$native/plugin:window|set_theme':
          case '$native/plugin:window|set_title':
            result = null;
            break;
          case 'import.history':
            result = [];
            break;
          case 'library.scan':
            result = { indexed: 1, skipped: 0, errors: [] };
            break;
          case '$native/pregenerate_previews':
            result = pregenerateResult(call.params);
            break;
          case '$native/take_pending_import':
            result = null;
            break;
          case 'library.add': {
            result = {
              ...remote,
              id: 'new-library',
              name: call.params.name,
              source_prefix: call.params.prefix,
            };
            libs.push(result as Library);
            break;
          }
          default:
            throw new Error(`Unexpected management fixture: ${call.command}`);
        }
      await route.fulfill({ json: { result } });
    } catch (error) {
      await route.fulfill({ json: { error: { code: 'FIXTURE', message: String(error) } } });
    }
  });
  await page.addInitScript(() => {
    let nextCallback = 0;
    const callbacks = new Map<number, (event: unknown) => void>();
    const listeners = new Map<string, number>();
    Object.assign(window, {
      isTauri: true,
      __emitTauriEvent: (event: string, payload: unknown) =>
        callbacks.get(listeners.get(event)!)?.({ event, id: 1, payload }),
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        unregisterListener: (event: string) => listeners.delete(event),
      },
      __TAURI_INTERNALS__: {
        convertFileSrc: (p: string, s: string) =>
          'http://' + s + '.localhost/' + encodeURIComponent(p),
        transformCallback: (callback: (event: unknown) => void) => {
          callbacks.set(++nextCallback, callback);
          return nextCallback;
        },
        unregisterCallback: (id: number) => callbacks.delete(id),
        metadata: {
          currentWindow: { label: 'viewer-test' },
          currentWebview: { label: 'viewer-test' },
        },
        invoke: async (command: string, params: Record<string, unknown>) => {
          if (command === 'plugin:event|listen') {
            listeners.set(String(params.event), Number(params.handler));
            return 1;
          }
          if (command.startsWith('plugin:event|')) return 1;
          const response = await fetch('/__management_rpc', {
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
  await servePreviewImages(page);
  await page.addInitScript(() => localStorage.setItem('nebulume.filters-open', 'true'));
  await page.goto('/');
  // Dynamic imports are not included in the document load event on a cold dev server.
  await page.getByRole('navigation', { name: '主导航' }).waitFor({ state: 'attached' });
  return calls;
}
export const nav = (page: Page, name: string) =>
  page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name, exact: true });
