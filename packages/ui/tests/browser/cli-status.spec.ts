import { expect, test } from '@playwright/test';
import { fixture, nav } from './manager-fixture';

test('user CLI registration is distinct from inherited PATH and examples use the active catalog', async ({
  page,
}) => {
  let registered = false;
  const status = () => ({
    bundled: true,
    binary_path: 'D:\\Review build\\lumen-cli.exe',
    bin_dir: 'D:\\Review build',
    command_name: 'lumen-cli',
    data_dir: 'D:\\Review catalog',
    command_prefix: "& 'D:\\Review build\\lumen-cli.exe' --data-dir 'D:\\Review catalog'",
    on_path: true,
    path_registered: registered,
    version: 'test-build',
  });
  const calls = await fixture(page, (call) => {
    if (call.command === '$native/cli_status') return status();
    if (call.command === '$native/cli_install_path') {
      registered = true;
      return status();
    }
    if (call.command === '$native/cli_uninstall_path') {
      registered = false;
      return status();
    }
    if (call.command === '$native/cli_probe')
      return { ok: true, summary: '已验证当前程序', latency_ms: 34 };
  });
  await nav(page, '设置').click();
  await page
    .getByRole('navigation', { name: '设置导航' })
    .getByRole('button', { name: '智能与 AI', exact: true })
    .click();
  const section = page.getByTestId('settings-ai-section');
  await expect(section).toContainText('未注册');
  await expect(section).toContainText('当前进程的 PATH 包含此目录');
  await expect(section.locator('.ai-code-line code').first()).toHaveText(
    status().command_prefix + ' skill',
  );
  await section.getByRole('button', { name: '加入用户 PATH' }).click();
  await expect(section).toContainText('新开终端');
  await section.getByRole('button', { name: '通道自检' }).click();
  await expect(section).toContainText('已验证当前程序');
  await section.getByRole('button', { name: '移除用户注册' }).click();
  await expect(section.getByRole('button', { name: '加入用户 PATH' })).toBeEnabled();
  expect(
    calls.filter((c) => /^[$]native\/cli_(un)?install_path/.test(c.command)).map((c) => c.command),
  ).toEqual(['$native/cli_install_path', '$native/cli_uninstall_path']);
});

test('review builds offer the isolated command and self-check without PATH actions', async ({
  page,
}) => {
  const prefix = "& 'D:\\Review build\\lumen-cli.exe' --data-dir 'D:\\Review catalog'";
  const calls = await fixture(page, (call) => {
    if (call.command === '$native/cli_status')
      return {
        bundled: true,
        binary_path: 'D:\\Review build\\lumen-cli.exe',
        bin_dir: 'D:\\Review build',
        command_name: 'lumen-cli',
        data_dir: 'D:\\Review catalog',
        command_prefix: prefix,
        review_identifier: 'app.nebulume.review.20261212',
        on_path: true,
        path_registered: true,
        version: 'test-build',
      };
    if (call.command === '$native/cli_probe')
      return { ok: true, summary: '已验证预览图库', latency_ms: 34 };
  });
  await nav(page, '设置').click();
  await page
    .getByRole('navigation', { name: '设置导航' })
    .getByRole('button', { name: '智能与 AI', exact: true })
    .click();
  const section = page.getByTestId('settings-ai-section');
  await expect(section).toContainText('独立预览版不修改用户 PATH');
  await expect(
    section.getByRole('button', { name: /加入用户 PATH|创建用户链接|移除用户注册/ }),
  ).toHaveCount(0);
  await expect(section.locator('.ai-code-line code').first()).toHaveText(prefix + ' skill');
  await section.getByRole('button', { name: '通道自检' }).click();
  await expect(section).toContainText('已验证预览图库');
  expect(calls.some((call) => /^[$]native\/cli_(un)?install_path/.test(call.command))).toBe(false);
});
