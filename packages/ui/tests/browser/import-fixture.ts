import type { Page } from '@playwright/test';
import { local, nav } from './manager-fixture';

export function plan(id: string, source: string, names = ['IMG.NEF', 'IMG.jpg', 'IMG.xmp']) {
  return {
    id,
    source,
    destination: local.root,
    duplicate_count: 0,
    total_bytes: names.length * 10,
    warnings: [],
    items: names.map((name) => ({
      source: source + name,
      relative_path: '2026-10-22/' + name,
      size: 10,
      status: 'pending',
    })),
  };
}
export const run = (page: Page) => page.getByRole('button', { name: /开始导入/ });
export const scan = (page: Page) =>
  page
    .getByRole('complementary', { name: '导入设置与操作' })
    .getByRole('button', { name: '扫描来源' });
export async function openCard(page: Page) {
  await nav(page, '导入').click();
  await page.getByRole('button', { name: /CAMERA CARD/ }).click();
}
