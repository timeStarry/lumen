import { expect, test, vi } from 'vitest';
import { createScanCompletion } from '../src/library/scan-result';

const library = { id: 'photos', name: '照片', root: '/photos', created_at: '' };
const unchanged = { indexed: 0, skipped: 2, moved: 0, errors: [] };

function setup() {
  const port = {
    current: () => library.id,
    invalidate: vi.fn(),
    refreshLibraries: vi.fn(async () => {}),
    membershipChanged: vi.fn(),
    loadFacets: vi.fn(async () => {}),
    reload: vi.fn(async () => {}),
    pregenerate: vi.fn(),
    notice: vi.fn(),
  };
  return { port, finish: createScanCompletion(port) };
}

test('an unchanged quick scan stays silent, including with an older scan response', async () => {
  const { port, finish } = setup();
  await finish(library, unchanged, 'auto');
  await finish(library, { ...unchanged, missing: 0 }, 'auto');
  expect(port.refreshLibraries).not.toHaveBeenCalled();
  expect(port.notice).not.toHaveBeenCalled();
});

test('a late deletion refreshes counts without reloading a different open library', async () => {
  const { port, finish } = setup();
  port.refreshLibraries.mockImplementation(async () => {
    port.current = () => 'other';
  });
  await finish(library, { ...unchanged, missing: 1 }, 'auto');
  expect(port.invalidate).toHaveBeenCalledOnce();
  expect(port.reload).not.toHaveBeenCalled();
  expect(port.membershipChanged).not.toHaveBeenCalled();
  expect(port.loadFacets).not.toHaveBeenCalled();
});

test('a mixed scan keeps preview generation and reports both additions and absences', async () => {
  const { port, finish } = setup();
  await finish(library, { ...unchanged, indexed: 2, missing: 1 }, 'auto');
  expect(port.reload).toHaveBeenCalledWith(true);
  expect(port.membershipChanged).toHaveBeenCalledOnce();
  expect(port.loadFacets).toHaveBeenCalledWith(library.id);
  expect(port.pregenerate).toHaveBeenCalledWith(library);
  expect(port.notice).toHaveBeenCalledWith(expect.stringMatching(/2 项更新.*1 个原文件缺失/));
});
