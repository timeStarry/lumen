import { expect, test } from '@playwright/test';
import { fixture, local, nav } from './manager-fixture';
import { openCard, plan, run, scan } from './import-fixture';

function pauseRequest() {
  let release!: () => void;
  const ready = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { ready, release };
}

for (const source of ['card', 'folder', 'stopped', 'unavailable'] as const) {
  test('locked defaults settle before any import from ' + source, async ({ page }) => {
    const chosen = { ...local, id: 'selected', name: '锁定目标', root: 'D:\\Selected' };
    const preset = {
      id: 'trip',
      name: '旅行',
      deduplicate: true,
      library_id: chosen.id,
      rules: {},
    };
    await page.addInitScript(
      (id) =>
        localStorage.setItem(
          'nebulume.import.prefs',
          JSON.stringify({ targetId: id, defaultPresetMode: 'trip' }),
        ),
      local.id,
    );
    const gate = pauseRequest();
    const calls = await fixture(page, async ({ command, params }) => {
      if (command === 'library.list') return [local, chosen];
      if (command === 'preset.list') {
        await gate.ready;
        if (source === 'unavailable') throw Error('方案读取失败');
        return [preset];
      }
      if (command === '$native/plugin:dialog|open') return 'C:\\DCIM';
      if (command === 'import.plan')
        return {
          ...plan('locked', String(params.source)),
          destination: params.destination,
          deduplicate: true,
        };
    });
    const requests = () =>
      calls.filter((c) => c.command === 'import.plan' || c.command === 'import.execute');
    try {
      if (source === 'folder') {
        await nav(page, '导入').click();
        await page.getByRole('button', { name: '其他文件夹…' }).click();
      } else await openCard(page);
      await expect(page.getByRole('progressbar', { name: '正在读取默认方案' })).toBeVisible();
      const target = page.getByLabel('目标图片库');
      await expect(target).toHaveAttribute('data-value', '');
      await page.keyboard.press('Control+Enter');
      await expect(page.getByRole('button', { name: '扫描后导入新文件' })).toHaveCount(0);
      expect(requests()).toHaveLength(0);
      if (source === 'stopped') await page.getByRole('button', { name: '停止扫描' }).click();
      gate.release();
      if (source === 'unavailable') {
        await expect(page.getByText(/读取默认方案失败/)).toBeVisible();
        await expect(target).toHaveAttribute('data-value', '');
        await expect(scan(page)).toBeDisabled();
        expect(requests()).toHaveLength(0);
        return;
      }
      await expect(target).toHaveAttribute('data-value', chosen.id);
      if (source === 'stopped') {
        await expect(scan(page)).toBeEnabled();
        expect(requests()).toHaveLength(0);
        return;
      }
      await expect(run(page)).toBeEnabled();
      expect(requests().map((c) => [c.command, c.params.destination])).toEqual([
        ['import.plan', chosen.root],
      ]);
    } finally {
      gate.release();
    }
  });
}

test('a failed volume probe remains untrusted until a successful refresh identifies a mapped drive', async ({
  page,
}) => {
  const share = 'Z:\\Photos';
  await page.addInitScript(
    (id) => localStorage.setItem('nebulume.import.prefs', JSON.stringify({ targetId: id })),
    local.id,
  );
  const gate = pauseRequest();
  let attempts = 0;
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'library.list') return [{ ...local, root: share }];
    if (command === '$native/list_volumes') {
      if (++attempts === 1) throw Error('设备枚举失败');
      await gate.ready;
      return [{ id: 'nas', kind: 'network', removable: false, name: '', path: 'Z:\\' }];
    }
    if (command === '$native/plugin:dialog|open') return 'C:\\DCIM';
    if (command === 'import.plan')
      return { ...plan('mapped', String(params.source)), destination: share };
  });
  try {
    await nav(page, '导入').click();
    await expect(page.getByText(/设备检测未完成/)).toBeVisible();
    await page.getByRole('button', { name: '其他文件夹…' }).click();
    await expect(page.getByText(/尚未确认磁盘类型/)).toBeVisible();
    await page.getByRole('button', { name: '刷新设备' }).click();
    await expect.poll(() => attempts).toBe(2);
    await expect(page.getByText(/尚未确认磁盘类型/)).toBeVisible();
    expect(calls.some((c) => c.command === 'import.plan')).toBe(false);
    gate.release();
    await expect(page.getByText(/扫描将核对网络目标/)).toBeVisible();
    expect(calls.some((c) => c.command === 'import.plan')).toBe(false);
    await scan(page).click();
    await expect(run(page)).toBeEnabled();
    expect(
      calls.filter((c) => c.command === 'import.plan').map((c) => c.params.destination),
    ).toEqual([share]);
    expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
  } finally {
    gate.release();
  }
});
