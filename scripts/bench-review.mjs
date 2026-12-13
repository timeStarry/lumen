/**
 * Production review performance, separate from card and disk timings.
 * Call after pnpm build with no competing builds. Uses no catalog or photos.
 */
import { strict as assert } from 'node:assert';
import { resolve } from 'node:path';
import { chromium } from '@playwright/test';
import { benchPage, traceScroll } from './bench-webview.mjs';

const root = resolve(process.argv[2] || 'packages/ui/dist');
const browser = await chromium.launch({ channel: process.env.NEBULUME_BROWSER_CHANNEL });
try {
  const { page, errors } = await benchPage(browser, root);
  await page.addInitScript(() => {
    const library = {
      id: 'test',
      root: '/library',
      name: '存储卡测试',
      source_kind: 'local',
      asset_count: 0,
      availability: 'online',
      created_at: '2026',
    };
    const items = Array.from({ length: 10000 }, (_, i) => {
      const date = '2026-12-' + String(14 - Math.floor(i / 1000)).padStart(2, '0');
      const file = 'TEST_' + String(i >> 1).padStart(5, '0') + (i % 2 ? '.NEF' : '.JPG');
      return {
        source: '/card/DCIM/' + file,
        relative_path: date + '/' + file,
        status: i < 2 ? 'duplicate' : 'pending',
        size: i % 2 ? 30200000 : 12000000,
        date_source: 'exif',
      };
    });
    Object.assign(window, {
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
        transformCallback: () => 1,
        unregisterCallback() {},
        invoke: async (name, { command, params } = {}) => {
          if (name === 'plugin:event|listen') return 1;
          if (name === 'plugin:window|theme') return 'dark';
          if (name === 'list_volumes')
            return [
              { id: 'card', name: 'TEST CARD', path: '/card', kind: 'removable', removable: true },
            ];
          if (name !== 'execute') return null;
          switch (command) {
            case 'system.info':
              return {};
            case 'library.list':
              return [library];
            case 'asset.list':
              return { items: [], total: 0 };
            case 'asset.ids':
              return { ids: [], total: 0 };
            case 'asset.facets':
              return { cameras: [], lenses: [], captured: {} };
            case 'library.folders':
              return { folders: [], total: 0, library_id: library.id };
            case 'library.capture_index.status':
              return { pending: 0, total: 0 };
            case 'card.identify':
              return { status: 'unknown', candidates: [] };
            case 'import.plan.status':
              return { scan_id: params.scan_id, status: 'running', progress: null };
            case 'import.plan':
              await new Promise((resolve) => {
                window.planSent = performance.now();
                window.finishScan = resolve;
              });
              return {
                id: 'p',
                source: '/card',
                destination: library.root,
                deduplicate: true,
                duplicate_count: 2,
                total_bytes: 210957800000,
                warnings: [],
                items,
              };
            default:
              return [];
          }
        },
      },
    });
  });
  await page.goto('http://lumen.test/');
  await page
    .getByRole('navigation', { name: '主导航' })
    .getByRole('button', { name: '导入', exact: true })
    .click();
  await page.getByRole('button', { name: /TEST CARD/ }).waitFor();
  const stop = await traceScroll(page, process.env.NEBULUME_REVIEW_TRACE);
  const result = await page.evaluate(async () => {
    const phases = {};
    const long = [];
    const observer = new PerformanceObserver((list) => long.push(...list.getEntries()));
    observer.observe({ type: 'longtask' });
    const frame = () => new Promise(requestAnimationFrame);
    const rows = () => document.querySelectorAll('.import-item-card').length;
    const button = (title) =>
      [...document.querySelectorAll('button')].find((b) => b.innerText.trim() === title);
    async function time(name, action, ready) {
      const start = performance.now();
      action();
      while (!ready()) {
        if (performance.now() - start > 10000) throw Error('Missing state: ' + name);
        await frame();
      }
      // Give the browser a presentation opportunity after the DOM update.
      await frame();
      await frame();
      phases[name] = +(performance.now() - start).toFixed(1);
    }
    for (let i = 0; i < 6; i++) await frame();
    const clicked = performance.now();
    await time(
      'firstFeedback',
      () => document.querySelector('.source-tile').click(),
      () => document.querySelector('.import-scan'),
    );
    while (!window.finishScan) {
      if (performance.now() - clicked > 10000) throw Error('No planning request');
      await frame();
    }
    phases.planSent = +(window.planSent - clicked).toFixed(1);
    await time(
      'planToReview',
      () => window.finishScan(),
      () => button('开始导入（9998 项）') && rows(),
    );
    const firstRows = rows();
    await time(
      'clear',
      () => button('取消全选').click(),
      () => !document.querySelector('.import-item-card.is-selected'),
    );
    await time(
      'all',
      () => button('全选待导入').click(),
      () => button('开始导入（9998 项）'),
    );
    await time(
      'single',
      () => document.querySelector('.import-item-card.is-selected input').click(),
      () => button('开始导入（9997 项）'),
    );
    const pane = document.querySelector('.import-workbench .nl-split-main');
    let peak = rows(),
      blankFrames = 0;
    const gaps = [];
    const start = await frame();
    performance.mark('lumen-review-start');
    let now = start;
    while (now - start < 5000) {
      pane.scrollTop = ((now - start) / 5000) * pane.clientHeight * 30;
      const next = await frame();
      gaps.push(next - now);
      now = next;
      peak = Math.max(peak, rows());
      if (!rows()) blankFrames++;
    }
    performance.mark('lumen-review-end');
    pane.scrollTop = pane.scrollHeight;
    for (let i = 0; i < 6; i++) await frame();
    const last = [...document.querySelectorAll('.import-item-name')].at(-1);
    const endVisible =
      last?.innerText === 'TEST_04999.NEF' &&
      last.getBoundingClientRect().bottom <= pane.getBoundingClientRect().bottom + 1;
    pane.scrollTop = 0;
    for (let i = 0; i < 6; i++) await frame();
    const persisted =
      !document.querySelector('.import-item-card input').checked && !!button('开始导入（9997 项）');
    long.push(...observer.takeRecords());
    observer.disconnect();
    gaps.sort((a, b) => a - b);
    return {
      phasesMs: phases,
      firstRows,
      peak,
      blankFrames,
      endVisible,
      persisted,
      frames: gaps.length,
      p95FrameMs: +gaps[Math.floor(gaps.length * 0.95)].toFixed(1),
      maxFrameMs: +gaps.at(-1).toFixed(1),
      scrollLongTasksMs: long
        .filter((e) => e.startTime >= start && e.startTime < now)
        .map((e) => e.duration),
      allLongTasksMs: long.map((e) => e.duration),
    };
  });
  await stop();
  console.log(JSON.stringify({ browser: browser.version(), ...result, errors }));
  assert.deepEqual(errors, []);
  assert(result.endVisible && result.persisted);
  assert(result.firstRows > 0 && result.peak < 36);
  assert.equal(result.blankFrames, 0);
  if (process.env.NEBULUME_STRICT_PERF === '1') assert.deepEqual(result.scrollLongTasksMs, []);
} finally {
  await browser.close();
}
