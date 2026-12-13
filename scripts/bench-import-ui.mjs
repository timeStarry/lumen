/**
 * Time an explicit card click through the production import UI and the real
 * local Rust planner. Only volume discovery and unrelated shell APIs are mocked.
 * Run after pnpm build: node scripts/bench-import-ui.mjs path/to/lumen-cli
 * Add --history for a real past receipt during a repeat-card scan (~2 GiB plus reserve).
 * An alternate local production bundle can be supplied with --dist=path.
 */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, realpathSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { chromium } from '@playwright/test';
import { benchCamera } from './bench-camera.mjs';
import { benchPage } from './bench-webview.mjs';
import { measureHistory, priorImport, repeatCard } from './bench-import-history.mjs';

assert(process.argv[2], 'Pass the candidate lumen-cli executable');
const binary = realpathSync(resolve(process.argv[2]));
// Resolve Windows short names to the spelling used by the native catalog.
const temp = realpathSync.native(tmpdir());
const scratch = mkdtempSync(join(temp, 'lumen-ui-card-'));
const card = join(scratch, 'card');
const library = join(scratch, 'library');
const source = join(card, 'DCIM');
const old = join(library, 'prior');
const history = process.argv.includes('--history');
const bundle = resolve(
  process.argv.find((arg) => arg.startsWith('--dist='))?.slice(7) || 'packages/ui/dist',
);
const count = history ? 166 : 400;
const existing = history ? count : 3000;
const { name, mockFile } = benchCamera(count, 64 * 1024, true);

async function trial(browser, round) {
  const data = join(scratch, 'catalog-' + round);
  const child = spawn(binary, ['--data-dir', data, 'stdio', '--live-import'], {
    cwd: scratch,
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const queue = new Map();
  let id = 0;
  let failure;
  function failed(error) {
    failure = error;
    for (const request of queue.values()) request.reject(error);
    queue.clear();
  }
  const closed = new Promise((done) => {
    child.on('error', failed);
    child.on('close', (code) => {
      if (code !== 0 || queue.size) failed(new Error('CLI ended early (' + code + ')'));
      done();
    });
  });
  createInterface({ input: child.stdout }).on('line', (line) => {
    try {
      const reply = JSON.parse(line);
      const request = queue.get(reply.id);
      assert(request);
      queue.delete(reply.id);
      if (reply.error) request.reject(Error(reply.error.code + ': ' + reply.error.message));
      else request.resolve(reply.result);
    } catch (error) {
      failed(error);
    }
  });
  function rpc(command, params = {}) {
    if (failure) throw failure;
    return new Promise((resolve, reject) => {
      queue.set(++id, { resolve, reject });
      child.stdin.write(JSON.stringify({ id, command, params }) + '\n');
    });
  }
  let page;
  let plans = 0;
  const calls = [];
  try {
    assert.deepEqual(await rpc('library.list'), []);
    const lib = await rpc('library.add', { root: library, name: 'Test target' });
    assert.equal(realpathSync.native(lib.root), realpathSync.native(library));
    const previous = history ? await priorImport(rpc, scratch, lib, round) : undefined;
    let scanning = false;
    const session = await benchPage(browser, bundle);
    page = session.page;
    await page.exposeFunction('benchRpc', async (command, params) => {
      calls.push(command);
      if (command === 'card.identify') assert.equal(params.mount_path, card);
      if (command === 'import.plan') {
        plans++;
        scanning = true;
        assert.equal(params.source, card);
        assert.equal(params.destination, lib.root);
        assert.equal(params.deduplicate, true);
        assert(!params.backup_destination);
      }
      if (history && command === 'import.history') {
        assert(scanning);
        assert.equal(params.summary, true);
        const rows = await rpc(command, params);
        assert(scanning);
        assert.equal(rows.length, 1);
        assert.equal(rows[0].batch?.id, previous);
        assert.equal(rows[0].receipt_counts?.copied, 1);
        assert.deepEqual(rows[0].items, []);
        return rows;
      }
      if (
        ![
          'library.list',
          'card.list',
          'card.identify',
          'preset.list',
          'import.plan',
          'import.plan.status',
          'import.plan.cancel',
        ].includes(command)
      )
        throw Error('Unexpected backend call ' + command);
      const value = await rpc(command, params);
      if (command === 'import.plan') {
        scanning = false;
        assert.equal(value.items.length, count);
        assert.equal(value.duplicate_count, history ? count : 0);
        assert.equal(value.warnings.length, 0);
      }
      return value;
    });
    await page.addInitScript((card) => {
      Object.assign(window, {
        isTauri: true,
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
        __TAURI_INTERNALS__: {
          metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
          transformCallback: () => 1,
          unregisterCallback() {},
          async invoke(name, { command, params } = {}) {
            if (name === 'plugin:event|listen') return 1;
            if (name === 'plugin:window|theme') return 'dark';
            if (name === 'list_volumes')
              return [
                { id: 'card', name: 'TEST CARD', path: card, kind: 'removable', removable: true },
              ];
            if (name !== 'execute') return null;
            if (
              ['card.identify', 'card.list', 'library.list', 'preset.list'].includes(command) ||
              command.startsWith('import.')
            ) {
              const value = await window.benchRpc(command, params || {});
              if (command === 'import.plan') window.planReturned = performance.now();
              return value;
            }
            switch (command) {
              case 'system.info':
                return {};
              case 'asset.list':
                return { items: [], total: 0 };
              case 'asset.ids':
                return { ids: [], total: 0 };
              case 'asset.facets':
                return { cameras: [], lenses: [], captured: {} };
              case 'library.folders':
                return { folders: [], total: 0, library_id: params.library_id };
              case 'library.capture_index.status':
                return { pending: 0, total: 0 };
              default:
                return [];
            }
          },
        },
      });
    }, card);
    await page.goto('http://lumen.test/');
    await page
      .getByRole('navigation', { name: '主导航' })
      .getByRole('button', { name: '导入', exact: true })
      .click();
    await page.getByRole('button', { name: /TEST CARD/ }).waitFor();
    if (history) {
      const metrics = await measureHistory(page, count);
      assert.equal(plans, 1);
      assert.equal(calls.filter((c) => c === 'import.history').length, 1);
      assert(!calls.includes('import.execute'));
      assert.deepEqual(session.errors, []);
      assert.equal(readdirSync(source).length, count);
      assert.equal(readdirSync(old).length, count);
      console.log(JSON.stringify({ round, ...metrics }));
      return metrics;
    }
    const metrics = await page.evaluate(async (count) => {
      const frame = () => new Promise(requestAnimationFrame);
      const button = (prefix) =>
        [...document.querySelectorAll('button')].find(
          (b) => !b.disabled && b.textContent.trim().startsWith(prefix),
        );
      for (let i = 0; i < 4; i++) await frame();
      const start = performance.now();
      const elapsed = () => +(performance.now() - start).toFixed(1);
      const result = {};
      document.querySelector('.source-tile').click();
      while (elapsed() < 60000) {
        await frame();
        if (document.querySelector('.import-scan')) result.feedbackMs ??= elapsed();
        if (button('扫描后导入新文件')) result.actionMs ??= elapsed();
        if (document.querySelector('.import-scan-count')) result.firstCountMs ??= elapsed();
        const ready = button('开始导入');
        if (
          ready?.innerText.includes(String(count)) &&
          document.querySelector('.import-item-card')
        ) {
          result.receivedMs = +(window.planReturned - start).toFixed(1);
          // Include a presentation opportunity after the review rows exist.
          await frame();
          result.reviewMs = elapsed();
          // Do not report the review time as a substitute for an unseen scan
          // or shortcut. A plan that wins that race needs a larger fixture.
          return result;
        }
        const error = document.querySelector('[role=alert]')?.innerText;
        if (error) throw Error(error);
      }
      throw Error('Card plan did not reach review');
    }, count);
    assert.equal(plans, 1);
    assert(calls.includes('card.identify') && !calls.includes('import.execute'));
    assert.deepEqual(session.errors, []);
    for (const key of ['feedbackMs', 'actionMs', 'firstCountMs', 'receivedMs']) {
      assert(
        metrics[key] > 0 && metrics[key] <= metrics.reviewMs,
        `Missing or late ${key} in card trial ${round}`,
      );
    }
    assert.deepEqual(readdirSync(library), ['prior']);
    assert.equal(readdirSync(source).length, count);
    console.log(JSON.stringify({ round, ...metrics }));
    return metrics;
  } finally {
    await page?.close();
    child.stdin.end();
    await closed;
    if (failure) throw failure;
  }
}

let browser;
try {
  mkdirSync(source, { recursive: true });
  mkdirSync(old, { recursive: true });
  if (history) repeatCard(source, old, count);
  else {
    for (let i = 0; i < count; i++) writeFileSync(join(source, name(i)), mockFile(i));
    for (let i = 0; i < existing; i++) writeFileSync(join(old, name(i)), mockFile(count + i));
  }
  browser = await chromium.launch({ channel: process.env.NEBULUME_BROWSER_CHANNEL });
  const runs = [];
  for (let round = 1; round <= 3; round++) runs.push(await trial(browser, round));
  const median = Object.fromEntries(
    Object.keys(runs[0]).map((key) => [key, runs.map((r) => r[key]).sort((a, b) => a - b)[1]]),
  );
  console.log(JSON.stringify({ browser: browser.version(), count, existing, median }));
} finally {
  await browser?.close();
  assert(dirname(scratch) === temp && basename(scratch).startsWith('lumen-ui-card-'));
  assert.equal(realpathSync.native(scratch), scratch);
  rmSync(scratch, { recursive: true, maxRetries: 3 });
}
