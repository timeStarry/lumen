/**
 * Local, disposable, header-only camera fixtures. No photo decoder, album index,
 * connection or real card. Times include stdio transfer and JSON parsing.
 * node scripts/bench-import.mjs [--pairs 200] [--existing 3000] [--kib 64]
 *   [--rounds 3] [--duplicates 0] [--varied] [--copy] [--live] path/to/lumen-cli [other-cli...]
 */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';
import { benchCamera } from './bench-camera.mjs';

const { values, positionals } = parseArgs({
  options: {
    pairs: { type: 'string', default: '200' },
    existing: { type: 'string', default: '3000' },
    kib: { type: 'string', default: '64' },
    rounds: { type: 'string', default: '3' },
    duplicates: { type: 'string', default: '0' },
    copy: { type: 'boolean' },
    varied: { type: 'boolean' },
    live: { type: 'boolean' },
  },
  allowPositionals: true,
});
assert(positionals.length, 'Pass an absolute or relative path to a built lumen-cli');
const executables = positionals.map((p) => realpathSync(resolve(p)));
const pairs = Number(values.pairs);
const count = pairs * 2;
const existing = Number(values.existing);
const size = Number(values.kib) * 1024;
const rounds = Number(values.rounds);
const duplicates = Number(values.duplicates);
for (const n of [pairs, existing, size, rounds, duplicates])
  assert(Number.isSafeInteger(n) && n >= 0);
assert(pairs && rounds && count <= 20000 && size >= 1024 && size <= 64 * 1024 ** 2);
assert(duplicates <= count && existing <= 100000 && rounds <= 15);
assert((existing + duplicates + count * (values.copy ? 2 : 1)) * size <= 4 * 1024 ** 3);
const temp = realpathSync(tmpdir());
const root = mkdtempSync(join(temp, 'lumen-ingest-bench-'));
const source = join(root, 'card', 'DCIM');
const library = join(root, 'library');
const old = join(library, 'prior');
const elapsed = (start) => Math.round((performance.now() - start) * 10) / 10;
const digest = (p) => createHash('sha256').update(readFileSync(p)).digest('hex');
const { name, mockFile } = benchCamera(count, size, values.varied);

async function measure(exe, label, round) {
  const dataDir = join(root, label);
  const args = ['--data-dir', dataDir, 'stdio'];
  if (values.live) args.push('--live-import');
  const cli = spawn(exe, args, {
    cwd: root,
    stdio: ['pipe', 'pipe', 'inherit'],
    windowsHide: true,
  });
  const closed = new Promise((ok, fail) => {
    cli.once('error', fail);
    cli.once('close', (code) => (code === 0 ? ok() : fail(Error('CLI exit ' + code))));
  });
  const lines = createInterface({ input: cli.stdout })[Symbol.asyncIterator]();
  let id = 0;
  function send(command, params) {
    cli.stdin.write(JSON.stringify({ id: ++id, command, params }) + '\n');
    return id;
  }
  async function rpc(command, params = {}) {
    const start = performance.now();
    const target = send(command, params);
    const live = values.live && command === 'import.plan';
    let pending, timer, response, ms, found;
    // Match the desktop cadence. At most one in-flight poll. Drain a late reply
    // before starting the next RPC, without charging it to plan completion.
    function poll() {
      pending = send('import.plan.status', { scan_id: params.scan_id });
    }
    if (live) timer = setTimeout(poll, 80);
    try {
      while (!response || pending) {
        const line = await lines.next();
        assert(!line.done, 'CLI closed the session before replying');
        const reply = JSON.parse(line.value);
        assert(!reply.error, JSON.stringify(reply.error));
        if (reply.id === target) {
          assert(!response);
          clearTimeout(timer);
          response = reply;
          ms = elapsed(start);
          if (live) found ??= ms;
        } else {
          assert(pending && reply.id === pending);
          pending = undefined;
          assert.equal(reply.result.scan_id, params.scan_id);
          if (reply.result.progress?.source_files) found ??= elapsed(start);
          if (!response) timer = setTimeout(poll, 180);
        }
      }
      return [response.result, ms, found];
    } finally {
      clearTimeout(timer);
    }
  }
  try {
    assert.deepEqual((await rpc('library.list'))[0], []);
    const [plan, ms, found] = await rpc('import.plan', {
      source,
      destination: library,
      deduplicate: true,
      rules: { date_basis: 'capture' },
      scan_id: 'bench_' + round,
    });
    assert.equal(plan.items.length, count);
    assert.equal(plan.duplicate_count, duplicates);
    assert(plan.items.every((item) => item.relative_path.startsWith('2026-12-06/')));
    const times = {
      round,
      label,
      first_files_ms: found,
      plan_ms: ms,
      duplicates,
      warnings: plan.warnings.length,
    };
    if (values.copy) {
      const [result, runtime] = await rpc('import.execute', { plan_id: plan.id });
      assert.equal(result.failed, 0);
      assert.equal(result.copied, count - duplicates);
      assert.equal(result.duplicates, duplicates);
      assert.equal(result.originals_retained, true);
      times.execute_ms = runtime;
      for (const item of result.items) {
        assert.equal(digest(item.source), item.sha256);
        assert.equal(digest(item.destination), item.sha256);
      }
    }
    console.log(JSON.stringify(times));
    return times;
  } finally {
    cli.stdin.end();
    await closed;
    if (values.copy) {
      const copied = join(library, '2026-12-06');
      // This path is constant and lives only in the newly created scratch library.
      if (
        duplicates < count &&
        existsSync(copied) &&
        realpathSync(copied) === copied &&
        realpathSync(root) === root
      )
        rmSync(copied, { recursive: true, maxRetries: 3 });
    }
  }
}

function copySample(round) {
  const dest = join(root, 'direct');
  mkdirSync(dest);
  const start = performance.now();
  for (let i = duplicates; i < count; i++) copyFileSync(join(source, name(i)), join(dest, name(i)));
  const times = { round, label: 'copyFile', copy_ms: elapsed(start) };
  for (let i = duplicates; i < count; i++)
    assert.equal(digest(join(source, name(i))), digest(join(dest, name(i))));
  assert.equal(realpathSync(dest), dest);
  rmSync(dest, { recursive: true, maxRetries: 3 });
  console.log(JSON.stringify(times));
  return times;
}

try {
  mkdirSync(source, { recursive: true });
  mkdirSync(old, { recursive: true });
  for (let i = 0; i < count; i++) writeFileSync(join(source, name(i)), mockFile(i));
  for (let i = 0; i < existing; i++)
    writeFileSync(join(old, 'prior_' + name(i)), mockFile(i + count));
  for (let i = 0; i < duplicates; i++)
    copyFileSync(join(source, name(i)), join(old, 'moved_' + name(i)));
  console.log(
    JSON.stringify({
      count,
      size,
      existing,
      duplicates,
      rounds,
      varied: !!values.varied,
      mode: 'capture',
    }),
  );
  const samples = [];
  for (let round = 1; round <= rounds; round++) {
    const order = [...executables.keys()];
    if (round % 2 === 0) order.reverse();
    if (values.copy && round % 2 === 1) samples.push(copySample(round));
    for (const i of order) samples.push(await measure(executables[i], 'app-' + i, round));
    if (values.copy && round % 2 === 0) samples.push(copySample(round));
  }
  for (const label of new Set(samples.map((row) => row.label))) {
    const result = { label };
    for (const field of ['first_files_ms', 'plan_ms', 'execute_ms', 'copy_ms']) {
      const v = samples.filter((s) => s.label === label && s[field] != null).map((s) => s[field]);
      if (!v.length) continue;
      v.sort((a, b) => a - b);
      result[field] = (v[Math.floor((v.length - 1) / 2)] + v[Math.floor(v.length / 2)]) / 2;
    }
    console.log('median', JSON.stringify(result));
  }
} finally {
  assert(dirname(root) === temp && basename(root).startsWith('lumen-ingest-bench-'));
  assert.equal(realpathSync(root), root);
  rmSync(root, { recursive: true, maxRetries: 3 });
}
