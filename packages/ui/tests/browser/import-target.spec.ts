import { expect, test } from '@playwright/test';
import { fixture, local } from './manager-fixture';
import { openCard, plan, run, scan } from './import-fixture';

const cardA = { id: 'a', name: '风景卡', default_preset_id: 'trip' };
const cardB = { id: 'b', name: '人像卡', default_preset_id: null };
const preset = { id: 'trip', name: '旅行方案', deduplicate: true, library_id: local.id, rules: {} };
const cardVolume = {
  id: 'a',
  name: 'CAMERA CARD',
  path: 'E:\\',
  kind: 'removable',
  removable: true,
};
const cardVolumeB = { ...cardVolume, id: 'b', name: 'SECOND CARD', path: 'F:\\' };

for (const failure of ['missing', 'unreadable', 'unrecognized'] as const) {
  test('card setup does not silently pick another library when ' + failure, async ({ page }) => {
    const calls = await fixture(page, ({ command, params }) => {
      if (command === 'library.list') return [local];
      if (command === 'preset.list') {
        if (failure === 'unreadable') throw Error('读取方案失败');
        return [{ ...preset, library_id: 'unavailable' }];
      }
      if (command === 'card.identify') {
        if (failure === 'unrecognized') throw Error('无法识别');
        return { status: 'known', card: cardA };
      }
      if (command === 'import.plan') return plan('manual', String(params.source));
    });
    await openCard(page);
    const target = page.getByLabel('目标图片库');
    await expect(
      page.getByText(
        failure === 'missing'
          ? /原定图片库不可用/
          : failure === 'unreadable'
            ? /没有读到默认方案/
            : /没有识别出这张卡/,
      ),
    ).toBeVisible();
    await expect(target).toHaveAttribute('data-value', '');
    await expect(scan(page)).toBeDisabled();
    expect(
      calls.filter((c) => c.command === 'import.plan' || c.command === 'import.execute'),
    ).toHaveLength(0);
    await target.click();
    await page.getByRole('option', { name: /本地摄影/ }).click();
    if (failure === 'unrecognized') await scan(page).click();
    await expect(run(page)).toBeEnabled();
    expect(
      calls.filter((c) => c.command === 'import.plan').map((c) => c.params.destination),
    ).toEqual([local.root]);
    expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
  });
}

test('a late default update from one card cannot claim the next import', async ({ page }) => {
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  let returned = false;
  const calls = await fixture(page, async ({ command, params }) => {
    if (command === 'library.list') return [local];
    if (command === '$native/list_volumes') return [cardVolume, cardVolumeB];
    if (command === 'preset.list') return [preset];
    if (command === 'card.identify')
      return { status: 'known', card: params.mount_path === cardVolume.path ? cardA : cardB };
    if (command === 'card.update') {
      await delayed;
      returned = true;
      return { ...cardA, default_preset_id: null };
    }
    if (command === 'import.plan') return plan('for-' + params.source, String(params.source));
    if (command === 'import.execute') throw Error('Stop after inspecting the request');
  });
  try {
    await openCard(page);
    await expect(run(page)).toBeEnabled();
    const picker = page.getByLabel('导入方案', { exact: true });
    await picker.click();
    await page.getByRole('option', { name: '手动设置' }).click();
    await picker.click();
    await page.getByRole('option', { name: /清除这张卡的默认方案/ }).click();
    await expect.poll(() => calls.some((c) => c.command === 'card.update')).toBe(true);
    await page.getByRole('button', { name: '更换来源' }).click();
    await page.getByRole('button', { name: /SECOND CARD/ }).click();
    await expect(page.locator('.import-route')).toContainText(cardB.name);
    release();
    await expect.poll(() => returned).toBe(true);
    await page.waitForLoadState('networkidle');
    await expect(page.locator('.import-route')).toContainText(cardB.name);
    await run(page).click();
    await expect
      .poll(() => calls.find((c) => c.command === 'import.execute')?.params.card_id)
      .toBe('b');
  } finally {
    release();
  }
});

for (const backingUp of [false, true]) {
  test(
    'a mapped ' +
      (backingUp ? 'backup disk' : 'library') +
      ' needs an explicit scan and no automatic copy',
    async ({ page }) => {
      const share = 'Z:\\Photos';
      await page.addInitScript(
        ({ share, backingUp, id }) =>
          localStorage.setItem(
            'nebulume.import.prefs',
            JSON.stringify({ targetId: id, backupEnabled: backingUp, backupPath: share }),
          ),
        { share, backingUp, id: local.id },
      );
      let finish!: () => void;
      const gate = new Promise<void>((resolve) => {
        finish = resolve;
      });
      const calls = await fixture(page, async ({ command, params }) => {
        if (command === 'library.list') return [backingUp ? local : { ...local, root: share }];
        if (command === '$native/list_volumes')
          return [
            cardVolume,
            { id: 'share', name: '', path: 'Z:\\', kind: 'network', removable: false },
          ];
        if (command === 'import.plan') {
          await gate;
          return {
            ...plan('review', String(params.source)),
            destination: backingUp ? local.root : share,
            deduplicate: true,
          };
        }
      });
      try {
        await openCard(page);
        await expect(
          page.getByText(backingUp ? /将核对目标图片库和网络备份目录/ : /扫描将核对网络目标/),
        ).toBeVisible();
        expect(calls.some((c) => c.command === 'import.plan')).toBe(false);
        if (!backingUp)
          await expect(page.locator('.import-target-status')).toContainText('网络文件夹');
        await scan(page).click();
        await expect(page.getByRole('button', { name: '停止扫描' })).toBeVisible();
        await expect(page.getByRole('button', { name: '扫描后导入新文件' })).toHaveCount(0);
        await page.keyboard.press('Control+Enter');
        finish();
        await expect(run(page)).toBeEnabled();
        expect(
          calls
            .filter((c) => c.command === 'import.plan')
            .map((c) => c.params[backingUp ? 'backup_destination' : 'destination']),
        ).toEqual([share]);
        expect(calls.some((c) => c.command === 'import.execute')).toBe(false);
      } finally {
        finish();
      }
    },
  );
}
