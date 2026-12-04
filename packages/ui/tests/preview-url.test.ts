import { afterEach, describe, expect, it } from 'vitest';
import {
  TIER_PIXELS,
  gridTier,
  loadImage,
  mediaUrl,
  previewTier,
  previewUrl,
  resetMediaBaseCache,
  watchDevicePixelRatio,
} from '../src/preview-url';

const runtime = globalThis as unknown as Record<string, unknown>;

describe('preview tiers', () => {
  it('picks the smallest tier covering css pixels at the device ratio', () => {
    expect(previewTier(150, 1)).toBe('t256');
    expect(previewTier(256, 1)).toBe('t256');
    expect(previewTier(257, 1)).toBe('t512');
    expect(previewTier(320, 2)).toBe('t1024');
    expect(previewTier(1200, 2)).toBe('p2560');
    expect(previewTier(4000, 2)).toBe('p2560');
    expect(TIER_PIXELS).toEqual({
      t256: 256,
      t512: 512,
      t1024: 1024,
      p2560: 2560,
      full: 9600,
    });
  });
  it('gridTier caps at t1024', () => {
    expect(gridTier(320, 3)).toBe('t1024');
    expect(gridTier(150, 2)).toBe('t512');
  });
});

describe('previewUrl', () => {
  afterEach(() => {
    resetMediaBaseCache();
    delete runtime.window;
    delete runtime.isTauri;
  });
  it('builds neb protocol paths through convertFileSrc on desktop', () => {
    runtime.isTauri = true;
    runtime.window = {
      __TAURI_INTERNALS__: {
        convertFileSrc: (p: string, proto: string) =>
          proto + '://localhost/' + encodeURIComponent(p),
      },
    };
    expect(previewUrl({ id: 'a1', preview_revision: 7 }, 't512')).toBe(
      'neb://localhost/' + encodeURIComponent('a1/t512/0/7'),
    );
    expect(previewUrl({ id: 'a1' }, 'p2560', true)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/p2560/1/0'),
    );
    expect(previewUrl({ id: 'a1', preview_revision: 3 }, 'full', false, true)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/full/0/3/raw'),
    );
    // Uncropped Darkroom base URL uses source_revision so edit auto-saves never reload the base image
    expect(previewUrl({ id: 'a1', preview_revision: 99, source_revision: 3 }, 'p2560', true, true, 2)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/p2560/1/3/raw/sr2'),
    );
    expect(previewUrl({ id: 'a1', preview_revision: 99, source_revision: 3 }, 'full', true, false, 4, 8192)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/full/1/3/sr4/max8192'),
    );
    expect(previewUrl({ id: 'a1', preview_revision: 99 }, 'p2560', true, true, 2)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/p2560/1/0/raw/sr2'),
    );
    // Super-res suffix is ignored for non-uncropped grid/viewer previews
    expect(previewUrl({ id: 'a1', preview_revision: 3 }, 'p2560', false, false, 2)).toBe(
      'neb://localhost/' + encodeURIComponent('a1/p2560/0/3'),
    );
  });

  it('uses loopback media_stream_base for desktop video streaming and falls back cleanly', async () => {
    runtime.isTauri = true;
    runtime.window = {
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string) =>
          cmd === 'media_stream_base' ? 'http://127.0.0.1:49152/media/secret-tok' : null,
        convertFileSrc: (p: string, proto: string) =>
          proto + '://localhost/' + encodeURIComponent(p),
      },
    };
    await expect(mediaUrl({ id: 'vid-1', preview_revision: 4 })).resolves.toBe(
      'http://127.0.0.1:49152/media/secret-tok/vid-1/4',
    );

    resetMediaBaseCache();
    runtime.window = {
      __TAURI_INTERNALS__: {
        invoke: async () => null,
        convertFileSrc: (p: string, proto: string) =>
          proto + '://localhost/' + encodeURIComponent(p),
      },
    };
    await expect(mediaUrl({ id: 'vid-1', preview_revision: 2 })).resolves.toBe(
      'neb://localhost/' + encodeURIComponent('media/vid-1/2'),
    );
  });
});

describe('watchDevicePixelRatio', () => {
  it('reports ratio changes and re-registers a query for the new ratio', () => {
    const queries: Array<{ media: string; listeners: Set<() => void> }> = [];
    const win = {
      devicePixelRatio: 1,
      matchMedia(media: string) {
        const query = { media, listeners: new Set<() => void>() };
        queries.push(query);
        return {
          addEventListener: (_: string, listener: () => void) => query.listeners.add(listener),
          removeEventListener: (_: string, listener: () => void) =>
            query.listeners.delete(listener),
        } as unknown as MediaQueryList;
      },
    };
    const seen: number[] = [];
    const stop = watchDevicePixelRatio((ratio) => seen.push(ratio), win);
    expect(queries.map((query) => query.media)).toEqual(['(resolution: 1dppx)']);
    win.devicePixelRatio = 2;
    [...queries[0].listeners].forEach((listener) => listener());
    expect(seen).toEqual([2]);
    expect(queries[0].listeners.size).toBe(0);
    expect(queries[1].media).toBe('(resolution: 2dppx)');
    expect(queries[1].listeners.size).toBe(1);
    stop();
    expect(queries[1].listeners.size).toBe(0);
  });
});

describe('loadImage CORS policy', () => {
  it('sets anonymous crossOrigin for desktop neb protocol URLs so WebGL2 texImage2D never taints', async () => {
    const mkImg = () => {
      const img = {
        crossOrigin: null as string | null,
        decoding: '',
        src: '',
        decode: async () => undefined,
      };
      return img as unknown as HTMLImageElement;
    };
    const winImg = mkImg();
    await loadImage('http://neb.localhost/a1/p2560/1/0', winImg);
    expect(winImg.crossOrigin).toBe('anonymous');

    const macImg = mkImg();
    await loadImage('neb://localhost/a1/p2560/1/0', macImg);
    expect(macImg.crossOrigin).toBe('anonymous');

    const blobImg = mkImg();
    await loadImage('blob:http://localhost/123', blobImg);
    expect(blobImg.crossOrigin).toBeNull();
  });
});
