import { open, readFile } from 'node:fs/promises';
import { resolve, sep } from 'node:path';

export async function benchPage(browser, root) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  const loadedScripts = new Set();
  page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    const file = resolve(root, url.pathname.slice(1) || 'index.html');
    if (url.origin !== 'http://lumen.test' || !file.startsWith(root + sep)) return route.abort();
    if (file.endsWith('.js')) loadedScripts.add(file);
    return route.fulfill({ path: file });
  });
  await readFile(resolve(root, 'index.html'));
  return { page, errors, loadedScripts };
}

export async function traceScroll(page, traceFile) {
  if (!traceFile) return async () => {};
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Tracing.start', {
    categories: 'devtools.timeline,blink.user_timing',
    transferMode: 'ReturnAsStream',
  });
  return async () => {
    const complete = new Promise((resolve) => cdp.once('Tracing.tracingComplete', resolve));
    await cdp.send('Tracing.end');
    const { stream } = await complete;
    const destination = await open(traceFile, 'wx');
    try {
      for (;;) {
        const { data, base64Encoded, eof } = await cdp.send('IO.read', { handle: stream });
        if (data) await destination.writeFile(data, base64Encoded ? 'base64' : 'utf8');
        if (eof) break;
      }
    } finally {
      await destination.close();
      await cdp.send('IO.close', { handle: stream });
      await cdp.detach();
    }
  };
}
