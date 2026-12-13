// Optional live-history scenario for bench-import-ui. The only write performed by
// the importer is a one-pixel seed image in this trial's private test catalog.
import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, statfsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { benchCamera } from './bench-camera.mjs';

export function repeatCard(source, old, count) {
  const size = 6 * 1024 * 1024;
  const { bsize, bavail } = statfsSync(source);
  assert(bsize * bavail > (count * 2 + 128) * size, 'Insufficient local test space');
  const { name, mockFile } = benchCamera(count, size, false);
  for (let i = 0; i < count; i++) {
    const path = join(source, name(i));
    writeFileSync(path, mockFile(i).subarray(0, size - i), { flag: 'wx' });
    copyFileSync(path, join(old, name(i)));
  }
}

export async function priorImport(rpc, scratch, library, round) {
  const source = join(scratch, 'seed-' + round);
  mkdirSync(source);
  const png = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
    'base64',
  );
  writeFileSync(join(source, 'seed-' + round + '.png'), png, { flag: 'wx' });
  const plan = await rpc('import.plan', {
    source,
    destination: library.root,
    rules: { date_basis: 'preserve' },
    deduplicate: false,
  });
  assert.equal(plan.items.length, 1);
  const result = await rpc('import.execute', { plan_id: plan.id, library_id: library.id });
  assert.equal(result.copied, 1);
  assert.equal(result.batch?.id, result.id);
  assert.equal(result.indexing.indexed, 1);
  return result.id;
}

export async function measureHistory(page, count) {
  return page.evaluate(async (count) => {
    const start = performance.now();
    const ms = (a, b) => +(b - a).toFixed(1);
    const frame = () => new Promise(requestAnimationFrame);
    async function until(check, description) {
      while (performance.now() - start < 90_000) {
        const result = check();
        if (result) return result;
        if (window.planReturned) throw Error('Scan already finished before ' + description);
        await frame();
      }
      throw Error('Timed out waiting for ' + description);
    }
    document.querySelector('.source-tile').click();
    const stage = await until(() => {
      const scan = document.querySelector('.import-scan');
      return scan?.innerText.includes('正在比对文件内容') && scan;
    }, 'byte comparison');
    if (!stage.innerText.includes('来源文件') || !stage.innerText.includes('/ ' + count))
      throw Error('Missing source count during verification');
    if (!stage.innerText.includes('可以离开此页')) throw Error('Missing background notice');
    const history = [...document.querySelectorAll('button')].find(
      (el) => el.textContent.trim() === '历史' && !el.disabled,
    );
    const clicked = performance.now();
    history.click();
    const record = await until(
      () => document.querySelector('.import-history-item > summary'),
      'prior receipt',
    );
    if (!record.innerText.includes('复制 1 项')) throw Error('Wrong prior receipt');
    const receipt = performance.now();
    record.click();
    await until(
      () =>
        [...document.querySelectorAll('.import-history-item button')].some(
          (el) => el.innerText.trim() === '查看本次导入' && el.offsetHeight > 0,
        ),
      'batch action',
    );
    await frame();
    const visible = performance.now();
    if (window.planReturned || !stage.isConnected)
      throw Error('Historical details were not visible during the scan');
    const returned = await until(() => window.planReturned, 'plan result');
    return {
      clickToReceiptMs: ms(clicked, receipt),
      clickToBatchActionMs: ms(clicked, visible),
      remainingScanMs: ms(visible, returned),
      planMs: ms(start, returned),
    };
  }, count);
}
