// End-to-end preview benchmark through lumen-cli, including process startup and file output.
// Usage: node scripts/bench-preview.mjs --data-dir DIR --library ID [--tier t512] [--count 200]
//        [--bin target/release/lumen-cli] [--session]
// --session keeps one stdio service alive and times asset.preview RPCs without writing JPEGs.
// Prints one JSON line: {tier,count,cold_total_ms,warm_total_ms,cold_p50_ms,cold_p95_ms,...}.
// The cold pass is only cold if the preview cache for this tier is empty.
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm, stat, unlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { parseArgs, promisify } from 'node:util';

const run = promisify(execFile);
const { values } = parseArgs({
  options: {
    'data-dir': { type: 'string' },
    library: { type: 'string' },
    tier: { type: 'string', default: 't512' },
    count: { type: 'string', default: '200' },
    session: { type: 'boolean', default: false },
    bin: {
      type: 'string',
      default:
        process.platform === 'win32' ? 'target/release/lumen-cli.exe' : 'target/release/lumen-cli',
    },
  },
});
if (!values['data-dir'] || !values.library) {
  console.error(
    'Usage: bench-preview.mjs --data-dir DIR --library ID [--tier t512] [--count 200] [--bin PATH] [--session]',
  );
  process.exit(2);
}
const bin = resolve(values.bin);
const dataDir = resolve(values['data-dir']);
const count = Number(values.count);
if (!/^\d+$/.test(values.count) || !Number.isSafeInteger(count) || count < 1) {
  console.error('--count must be a positive integer');
  process.exit(2);
}
if (!['t256', 't512', 't1024', 'p2560', 'full'].includes(values.tier)) {
  console.error('--tier must be t256, t512, t1024, p2560 or full');
  process.exit(2);
}

async function runCli(args) {
  try {
    return await run(bin, ['--data-dir', dataDir, ...args], {
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
    });
  } catch (error) {
    throw new Error(`lumen-cli ${args[0]} failed: ${error.stderr?.trim() || error.message}`);
  }
}

async function openSession() {
  const child = spawn(bin, ['--data-dir', dataDir, 'stdio'], { windowsHide: true });
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (s) => (stderr = (stderr + s).slice(-4096)));
  const closed = new Promise((done) => child.once('close', done));
  await once(child, 'spawn');
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const responses = lines[Symbol.asyncIterator]();
  let sequence = 0;
  let failure;
  child.on('error', (e) => (failure = e));
  child.stdin.on('error', (e) => (failure = e));
  return {
    async rpc(command, params) {
      if (failure) throw failure;
      const id = ++sequence;
      const request = JSON.stringify({ id, command, params }) + '\n';
      await new Promise((done, reject) => {
        child.stdin.write(request, (err) => (err ? reject(err) : done()));
      });
      const line = await responses.next();
      if (line.done) throw failure || new Error(`No reply for ${command}: ${stderr.trim()}`);
      const response = JSON.parse(line.value);
      if (response.id !== id) throw new Error(`Unexpected response ID for ${command}`);
      if (response.error) throw new Error(`${command} failed: ${response.error.message}`);
      return response.result;
    },
    async close() {
      child.stdin.end();
      const code = await closed;
      if (code !== 0) throw new Error(`lumen-cli stdio exited ${code}: ${stderr.trim()}`);
    },
  };
}

function percentile(sorted, p) {
  return sorted[Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1)];
}

const round = (ms) => Math.round(ms * 10) / 10;

async function pass(ids, session, out) {
  const times = [];
  let bytes = session ? null : 0;
  for (const id of ids) {
    const start = performance.now();
    if (session) {
      const result = await session.rpc('asset.preview', { id, tier: values.tier });
      times.push(performance.now() - start);
      if (result.tier !== values.tier || !(result.width > 0 && result.height > 0)) {
        throw new Error(`No usable ${values.tier} preview for ${id}`);
      }
      continue;
    }
    await runCli(['preview', '--id', id, '--tier', values.tier, '--out', out]);
    times.push(performance.now() - start);
    bytes += (await stat(out)).size;
    // The CLI never replaces an output file. Remove our own disposable JPEG
    // outside the measured interval and keep disk usage bounded to one image.
    await unlink(out);
  }
  const sorted = [...times].sort((a, b) => a - b);
  return {
    total: round(times.reduce((sum, t) => sum + t, 0)),
    p50: round(percentile(sorted, 50)),
    p95: round(percentile(sorted, 95)),
    bytes,
  };
}

async function benchmark() {
  // Opening a brand-new directory would silently create an unrelated catalog
  // when a benchmark path is mistyped.
  const database = join(dataDir, 'catalog', 'catalog.sqlite3');
  const existing = await stat(database).catch((error) => {
    if (error.code !== 'ENOENT') throw error;
    return null;
  });
  if (!existing?.isFile()) throw new Error('Expected --data-dir to point to an existing catalog');
  const session = values.session ? await openSession() : null;
  const scratch = session ? null : await mkdtemp(join(tmpdir(), 'neb-bench-'));
  try {
    const query = { library_id: values.library };
    const listed = session
      ? await session.rpc('asset.ids', query)
      : JSON.parse((await runCli(['run', 'asset.ids', '--json', JSON.stringify(query)])).stdout);
    const ids = listed.ids.slice(0, count);
    if (ids.length === 0) throw new Error('Library has no assets; run library.scan first');
    const out = scratch && join(scratch, 'preview.jpg');
    const cold = await pass(ids, session, out);
    const warm = await pass(ids, session, out);
    return {
      mode: session ? 'stdio' : 'process',
      tier: values.tier,
      count: ids.length,
      cold_total_ms: cold.total,
      warm_total_ms: warm.total,
      cold_p50_ms: cold.p50,
      cold_p95_ms: cold.p95,
      warm_p50_ms: warm.p50,
      warm_p95_ms: warm.p95,
      bytes: cold.bytes,
    };
  } finally {
    if (session) await session.close();
    if (scratch) await rm(scratch, { recursive: true, force: true });
  }
}

try {
  console.log(JSON.stringify(await benchmark()));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
