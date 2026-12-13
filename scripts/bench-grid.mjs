/**
 * Run after pnpm build. Exercises the production management view with 10,000
 * already-loaded records. No disk catalog, network, or native codecs involved.
 */
import { chromium } from '@playwright/test';
import { benchPage, traceScroll } from './bench-webview.mjs';
import { readFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';
import { resolve } from 'node:path';
import { strict as assert } from 'node:assert';

const root = resolve(process.argv[2] || 'packages/ui/dist');
const motion = process.env.NEBULUME_GRID_MOTION || 'full';
assert.ok(['full', 'standard', 'reduced'].includes(motion));
const traceFile = process.env.NEBULUME_GRID_TRACE;
const format = process.env.NEBULUME_GRID_IMAGE || 'svg';
assert.ok(['svg', 'jpeg'].includes(format));
const browser = await chromium.launch({ channel: process.env.NEBULUME_BROWSER_CHANNEL });
try {
  const { page, errors, loadedScripts } = await benchPage(browser, root);
  await page.addInitScript(
    ({ mode, format }) => {
      localStorage.setItem('nebulume.motion', mode);
      const library = {
        id: 'bench',
        name: '测试图库',
        root: '/fixture',
        created_at: '2026',
        source_kind: 'local',
        availability: 'online',
        asset_count: 10000,
      };
      const items = Array.from({ length: library.asset_count }, (_, i) => {
        const date = new Date(Date.UTC(2026, 11, 1 - Math.floor(i / 32), 12, i % 32));
        return {
          id: String(i),
          library_id: library.id,
          filename: 'DSC_' + i + '.JPG',
          path: '/fixture/' + i + '.JPG',
          extension: 'jpg',
          kind: 'raster',
          width: [3600, 4200, 1600, 3600, 3600][i % 5],
          height: 2400,
          size: 65536,
          modified_at: date.toISOString(),
          captured_at: date.toISOString(),
          metadata: {},
          rating: i % 6,
          availability: 'available',
        };
      });
      function fixture() {
        if (format === 'jpeg') {
          const canvas = document.createElement('canvas');
          canvas.width = 384;
          canvas.height = 256;
          const context = canvas.getContext('2d');
          context.fillStyle = '#456';
          context.fillRect(0, 0, canvas.width, canvas.height);
          const bytes = atob(canvas.toDataURL('image/jpeg', 0.85).split(',')[1]);
          return new Blob([Uint8Array.from(bytes, (c) => c.charCodeAt(0))], { type: 'image/jpeg' });
        }
        return new Blob(
          [
            '<svg xmlns="http://www.w3.org/2000/svg" width="384" height="256"><rect width="384" height="256" fill="#456"/></svg>',
          ],
          { type: 'image/svg+xml' },
        );
      }
      const preview = URL.createObjectURL(fixture());
      Object.assign(window, {
        isTauri: true,
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
        __TAURI_INTERNALS__: {
          metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
          transformCallback: () => 1,
          unregisterCallback() {},
          convertFileSrc: () => preview,
          invoke: async (name, { command, params } = {}) => {
            if (name === 'plugin:event|listen') return 1;
            if (name === 'plugin:window|theme') return 'dark';
            if (name !== 'execute') return null;
            switch (command) {
              case 'system.info':
                return {};
              case 'library.list':
                return [library];
              case 'asset.list':
                return { items, total: items.length };
              case 'asset.ids':
                return { ids: items.map((item) => item.id), total: items.length };
              case 'asset.get':
                return items[Number(params.id)];
              case 'asset.facets':
                return { cameras: [], lenses: [], captured: {} };
              case 'library.folders':
                return { total: items.length, folders: [] };
              case 'library.capture_index.status':
                return { pending: 0, total: items.length };
              default:
                return [];
            }
          },
        },
      });
    },
    { mode: motion, format },
  );
  await page.goto('http://lumen.test/');
  await page.locator('.collection-status[data-loaded="10000"]').waitFor();
  const first = page.locator('.thumbnail img').first();
  await first.waitFor();
  const size = await first.evaluate(async (img) => {
    await img.decode();
    return [img.naturalWidth, img.naturalHeight];
  });
  assert.deepEqual(size, [384, 256]);
  const scripts = await Promise.all([...loadedScripts].map((file) => readFile(file)));
  const js = {
    count: scripts.length,
    bytes: scripts.reduce((total, script) => total + script.byteLength, 0),
    gzipBytes: scripts.reduce((total, script) => total + gzipSync(script).byteLength, 0),
  };
  const stopTrace = await traceScroll(page, traceFile);
  const data = await page.evaluate(async () => {
    const scroller = document.querySelector('.collection-scroll');
    const sample = () => document.querySelectorAll('.photo-grid .thumbnail').length;
    const nextFrame = () => new Promise(requestAnimationFrame);
    const longTasks = [];
    const observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) longTasks.push(entry);
    });
    observer.observe({ type: 'longtask' });
    for (let i = 0; i < 8; i++) await nextFrame();
    const gaps = [];
    let peak = sample();
    let streak = 0;
    let worstStreak = 0;
    const maxTop = scroller.scrollHeight - scroller.clientHeight;
    const start = await nextFrame();
    performance.mark('lumen-scroll-start');
    let now = start;
    // Scroll through 20 screens, then jump to the end to exercise virtualization.
    while (now - start < 5000) {
      scroller.scrollTop = Math.min(maxTop, ((now - start) / 5000) * scroller.clientHeight * 20);
      const t = await nextFrame();
      gaps.push(t - now);
      streak = t - now > 34 ? streak + 1 : 0;
      worstStreak = Math.max(worstStreak, streak);
      now = t;
      peak = Math.max(peak, sample());
    }
    performance.mark('lumen-scroll-end');
    scroller.scrollTop = maxTop;
    for (let i = 0; i < 6; i++) await nextFrame();
    observer.disconnect();
    gaps.sort((a, b) => a - b);
    return {
      motion: document.documentElement.dataset.motion,
      worstConsecutiveFramesOver34ms: worstStreak,
      count: Number(document.querySelector('.collection-status').dataset.loaded),
      peakNodes: peak,
      atEnd: document.querySelector('.thumbnail[data-asset-id="9999"]') !== null,
      tabStopsAtEnd: document.querySelectorAll('.photo-grid .thumbnail[tabindex="0"]').length,
      frames: gaps.length,
      p95FrameMs: +gaps[Math.floor(gaps.length * 0.95)].toFixed(1),
      maxFrameMs: +gaps.at(-1).toFixed(1),
      longTasksMs: longTasks
        .filter((entry) => entry.startTime >= start && entry.startTime < now)
        .map((entry) => entry.duration),
    };
  });
  await stopTrace();
  console.log(JSON.stringify({ browser: browser.version(), format, js, ...data, errors }));
  assert.equal(data.motion, motion);
  assert.deepEqual(errors, []);
  assert.equal(data.count, 10000);
  assert.ok(data.atEnd && data.peakNodes > 0 && data.peakNodes < 180);
  assert.equal(data.tabStopsAtEnd, 1);
  if (process.env.NEBULUME_STRICT_PERF === '1') assert.deepEqual(data.longTasksMs, []);
} finally {
  await browser.close();
}
