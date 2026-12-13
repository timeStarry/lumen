import { expect, test } from '@playwright/test';
import { fixture, nas, nav } from './manager-fixture';

test('legacy account confirmation is tied to the current identity and cannot silently carry over', async ({
  page,
}) => {
  const source = { ...nas, revision: '', remember_credentials: false as const };
  const calls = await fixture(page, ({ command, params }) => {
    if (command === 'storage.list') return [source];
    if (command === 'storage.add') {
      if (!params.confirm_same_account)
        throw new Error('E_CONFIRM_ACCOUNT: Cannot identify the previous library account');
      return { ...source, revision: 'saved' };
    }
  });
  await nav(page, '位置').click();
  await page
    .locator('.source-row')
    .getByRole('button', { name: /连接设置$/ })
    .click();
  const form = page.getByRole('dialog', { name: '连接设置' });
  const save = form.getByRole('button', { name: '保存设置' });
  const confirm = form.getByRole('checkbox', { name: /同一账号/ });
  const user = form.getByLabel('用户名', { exact: true });
  await user.fill('fixture-first');
  await form.getByLabel('密码', { exact: true }).fill('synthetic-secret');
  await expect(confirm).toHaveCount(0);
  await save.click();
  await expect(form).toContainText('旧连接没有可核对的账号记录');
  await expect(save).toBeDisabled();
  await confirm.check();
  await expect(save).toBeEnabled();
  await user.fill('fixture-edited');
  await expect(confirm).toHaveCount(0);
  await save.click();
  await expect(confirm).not.toBeChecked();
  await expect(save).toBeDisabled();
  await confirm.check();
  await save.click();
  await expect(form).toHaveCount(0);
  const edits = calls.filter(({ command }) => command === 'storage.add');
  expect(edits.map((call) => Boolean(call.params.confirm_same_account))).toEqual([
    false,
    false,
    true,
  ]);
  expect(edits[2].params).toMatchObject({ expected_id: source.id, expected_revision: '' });
});

test('a known account mismatch cannot be bypassed using the legacy confirmation', async ({
  page,
}) => {
  await fixture(page, ({ command }) => {
    if (command === 'storage.list') return [{ ...nas, revision: 'current' }];
    if (command === 'storage.add')
      throw new Error('E_CONFLICT: Cannot change the account of a linked library');
  });
  await nav(page, '位置').click();
  await page
    .locator('.source-row')
    .getByRole('button', { name: /连接设置$/ })
    .click();
  const form = page.getByRole('dialog', { name: '连接设置' });
  await form.getByLabel('用户名', { exact: true }).fill('fixture-other');
  await form.getByLabel('密码', { exact: true }).fill('synthetic-secret');
  await form.getByRole('button', { name: '保存设置' }).click();
  await expect(form.getByRole('alert')).toContainText('请继续使用原账号');
  await expect(form.getByRole('checkbox', { name: /同一账号/ })).toHaveCount(0);
  await expect(form).not.toContainText('synthetic-secret');
});
