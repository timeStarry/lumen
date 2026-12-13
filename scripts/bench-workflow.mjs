/**
 * Run after pnpm build. Measures the production work list with 10,000 indexed
 * jobs, half from folders and half from batches. No files or real catalog.
 */
import { chromium } from '@playwright/test';
import { strict as assert } from 'node:assert';
import { resolve } from 'node:path';
import { benchPage, traceScroll } from './bench-webview.mjs';

const root = resolve(process.argv[2] || 'packages/ui/dist');
const browser = await chromium.launch({ channel: process.env.NEBULUME_BROWSER_CHANNEL });
try {
  const { page, errors } = await benchPage(browser, root);
  await page.addInitScript(() => {
    localStorage.setItem('nebulume.motion', 'standard');
    const library = {
      id: 'bench',
      name: '测试图库',
      root: '/fixture',
      created_at: '2026',
      source_kind: 'local',
      availability: 'online',
      asset_count: 10000,
    };
    const jobs = Array.from({ length: 10000 }, (_, i) => {
      const date = new Date(Date.UTC(2026, 10, 1, 8, i)).toISOString();
      const batch = {
        id: 'batch-' + i,
        library_id: library.id,
        source: 'SD',
        started_at: date,
        status: 'completed',
        copied: 10000,
        duplicates: 0,
        failed: 0,
        asset_count: 10000,
      };
      return {
        id: 'job-' + i,
        name: '旅行项目 ' + i,
        library_id: library.id,
        library_name: library.name,
        ...(i % 2 ? { import_batch_id: batch.id, batch } : { folder: '秋日/海边' }),
        stages: ['选片', '精修', '交付'],
        completed: i % 3,
        archived: false,
        revision: 1,
        source_unavailable: false,
        created_at: date,
        updated_at: date,
      };
    });
    const stats = {
      photos: 10000,
      files: 10000,
      bytes: 655360000,
      unprocessed: 6000,
      rated: 1900,
      picks: 1800,
      rejects: 300,
      days: [],
      undated: 10000,
      cameras: [],
      lenses: [],
      focal: [],
      iso: [],
    };
    const preview = URL.createObjectURL(
      new Blob(
        [
          '<svg xmlns="http://www.w3.org/2000/svg" width="384" height="256"><rect width="384" height="256" fill="#456"/></svg>',
        ],
        { type: 'image/svg+xml' },
      ),
    );
    const items = jobs.slice(0, 12).map((job, i) => ({
      id: String(i),
      library_id: library.id,
      filename: i + '.JPG',
      path: '/fixture/' + i + '.JPG',
      extension: 'jpg',
      kind: 'raster',
      width: 3600,
      height: 2400,
      size: 65536,
      modified_at: job.created_at,
      metadata: {},
      rating: 0,
      availability: 'available',
    }));
    const counters = { lists: 0, stats: 0, covers: 0, ids: 0, maxLimit: 0 };
    Object.assign(window, {
      isTauri: true,
      counters,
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
            case 'library.folders':
              return { library_id: library.id, total: 10000, folders: [] };
            case 'library.capture_index.status':
              return { pending: 0, total: 10000 };
            case 'workflow.list':
              counters.lists++;
              return { items: jobs };
            case 'asset.stats':
              if (params.workflow_id) counters.stats++;
              return stats;
            case 'asset.list':
              if (!params.workflow_id) return { items: [], total: 0 };
              counters.covers++;
              counters.maxLimit = Math.max(counters.maxLimit, params.limit);
              return { items, total: 10000 };
            case 'asset.ids':
              if (params.workflow_id) counters.ids++;
              return { ids: [], total: 0 };
            case 'asset.facets':
              return { cameras: [], lenses: [], captured: {} };
            default:
              return [];
          }
        },
      },
    });
  });
  await page.goto('http://lumen.test/');
  await page.getByRole('button', { name: '工作流', exact: true }).click();
  const list = page.getByRole('listbox', { name: '选择工作' });
  await list.getByRole('option', { selected: true }).waitFor();
  await page.locator('.wf-contact button').nth(4).waitFor();
  const stop = await traceScroll(page, process.env.NEBULUME_WORKFLOW_TRACE);
  const results = await list.evaluate(async (el) => {
    const frame = () => new Promise(requestAnimationFrame);
    const options = () => el.querySelectorAll('[role="option"]');
    const times = [];
    const tasks = [];
    const observer = new PerformanceObserver((entries) => tasks.push(...entries.getEntries()));
    observer.observe({ type: 'longtask' });
    for (let i = 0; i < 8; i++) await frame();
    let peakNodes = options().length;
    let missing = 0;
    const start = await frame();
    performance.mark('work-scroll-start');
    let previous = start;
    const endTop = el.scrollHeight - el.clientHeight;
    while (previous - start < 5000) {
      el.scrollTop = ((previous - start) / 5000) * 30 * el.clientHeight;
      const now = await frame();
      times.push(now - previous);
      previous = now;
      peakNodes = Math.max(peakNodes, options().length);
      const rect = el.getBoundingClientRect();
      const mid = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
      if (!mid?.closest('[role="option"]')) missing++;
    }
    performance.mark('work-scroll-end');
    el.scrollTop = endTop;
    for (let i = 0; i < 6; i++) await frame();
    observer.disconnect();
    times.sort((a, b) => a - b);
    return {
      total: Number(options()[0].getAttribute('aria-setsize')),
      last: options()[options().length - 1].getAttribute('aria-posinset'),
      frames: times.length,
      peakNodes,
      missing,
      p95FrameMs: +times[Math.floor(times.length * 0.95)].toFixed(1),
      maxFrameMs: +times.at(-1).toFixed(1),
      longTasksMs: tasks
        .filter((t) => t.startTime >= start && t.startTime < previous)
        .map((t) => t.duration),
      duringScroll: window.counters,
    };
  });
  await stop();
  await list.press('End');
  await page.getByRole('heading', { name: '旅行项目 9999' }).waitFor();
  const search = page.getByRole('searchbox', { name: '搜索工作' });
  const timings = await search.evaluate(async (input) => {
    const samples = [];
    for (const query of ['导入', '导入 ·', '2026/11', '目 9', '目 99', '目 999', '目 9999']) {
      const start = performance.now();
      input.value = query;
      input.dispatchEvent(new InputEvent('input', { bubbles: true }));
      const option = document.querySelector('.wf-rows [role="option"]');
      samples.push({
        query,
        matches: Number(option?.getAttribute('aria-setsize')),
        syncMs: +(performance.now() - start).toFixed(1),
      });
      await new Promise(requestAnimationFrame);
    }
    return samples;
  });
  console.log(JSON.stringify({ browser: browser.version(), ...results, timings, errors }));
  assert.deepEqual(errors, []);
  assert.equal(results.total, 10000);
  assert.equal(results.last, '10000');
  assert.ok(results.peakNodes > 0 && results.peakNodes < 25);
  assert.equal(results.missing, 0);
  assert.deepEqual(results.duringScroll, { lists: 1, stats: 1, covers: 1, ids: 0, maxLimit: 12 });
  assert.equal(timings[0].matches, 5000);
  assert.equal(timings.at(-1).matches, 1);
  assert.equal(await list.getByRole('option').count(), 1);
  if (process.env.NEBULUME_STRICT_PERF === '1') {
    assert.deepEqual(results.longTasksMs, []);
    assert.ok(timings.every((sample) => sample.syncMs < 50));
  }
} finally {
  await browser.close();
}
