import { createRoot } from 'solid-js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FolderNode, ImportBatch, Library, LibraryFolders } from '../src/model';
import type { WorkDraft, Workflow } from '../src/workflow/types';
import { createWorkForm, workTextError } from '../src/workflow/work-form';

const libraries: Library[] = [
  { id: 'hidden', name: '隐藏', hidden: true, root: '/hidden', created_at: '' },
  { id: 'a', name: '照片库', root: '/a', created_at: '' },
  { id: 'b', name: '作品库', root: '/b', created_at: '' },
];
const batch: ImportBatch = {
  id: 'batch',
  library_id: 'b',
  source: 'private-source',
  started_at: '2026-12-10T12:34:56Z',
  status: 'completed',
  copied: 3,
  duplicates: 0,
  failed: 0,
  asset_count: 3,
};
const work: Workflow = {
  id: 'one',
  name: '客户交付',
  library_id: 'a',
  library_name: '照片库',
  folder: '2026/河岸',
  source_unavailable: false,
  stages: ['初筛', '精修', '交付'],
  completed: 1,
  archived: false,
  revision: 2,
  created_at: '',
  updated_at: '',
};
const entry = (path: string, children: FolderNode[] = []) => ({
  path,
  children,
  name: path.split('/').at(-1)!,
  count: 3,
});
function tree(library_id: string, folders = [entry('2026', [entry('2026/河岸')])]) {
  return { library_id, total: 3, folders };
}
const cleanup: (() => void)[] = [];
afterEach(() => cleanup.splice(0).forEach((dispose) => dispose()));
function setup(
  draft: WorkDraft = { mode: 'create' },
  read: (id: string) => Promise<LibraryFolders> = async (id) => tree(id),
  available = () => libraries,
) {
  return createRoot((dispose) => {
    cleanup.push(dispose);
    return createWorkForm(draft, available, read);
  });
}

describe('workflow sources', () => {
  it('only proposes a name until a user edits it, keeping the exact folder scope', async () => {
    const form = setup();
    expect(form.values()).toBeUndefined();
    await Promise.resolve();
    expect(form.visible().map((item) => item.id)).toEqual(['a', 'b']);
    expect(form.name()).toBe('照片库');
    form.chooseFolder('2026/河岸');
    expect(form.values()).toMatchObject({
      folder: '2026/河岸',
      name: '河岸',
      stages: ['选片', '精修', '交付'],
    });
    form.rename('  城市系列  ');
    form.chooseLibrary('b');
    expect(form.values()).toBeUndefined();
    await Promise.resolve();
    expect(form.values()).toMatchObject({ library_id: 'b', name: '城市系列', folder: undefined });
    form.chooseLibrary('hidden');
    expect(form.libraryId()).toBe('b');
    form.rename('');
    form.chooseFolder('2026');
    expect(form.name()).toBe('');
    expect(form.values()).toBeUndefined();
  });

  it('does not widen missing, failed, hidden or rebound sources', async () => {
    const read = vi.fn(async (id: string) => tree(id));
    read.mockRejectedValueOnce(new Error('busy')).mockResolvedValueOnce(tree('b'));
    let current = libraries;
    const form = setup(
      { mode: 'create', library_id: 'a', folder: '2026/丢失' },
      read,
      () => current,
    );
    await Promise.resolve();
    expect(form.failure()).toBe('busy');
    expect(form.values()).toBeUndefined();
    await form.retry();
    expect(form.failure()).toContain('不匹配');
    await form.retry();
    expect(form.folder()).toBe('2026/丢失');
    expect(form.sourceError()).toContain('目录已失效');
    expect(form.values()).toBeUndefined();
    form.chooseFolder('2026');
    expect(form.values()?.folder).toBe('2026');
    current = current.map((item) => ({ ...item, root: '/replacement' }));
    expect(form.values()).toBeUndefined();
    expect(setup({ mode: 'create', library_id: 'hidden' }).values()).toBeUndefined();
    expect(setup({ mode: 'create' }, read, () => []).values()).toBeUndefined();
  });

  it('ignores late responses, even for a previous request to the same library', async () => {
    const pending: ((data: LibraryFolders) => void)[] = [];
    const form = setup(undefined, () => new Promise((accept) => pending.push(accept)));
    form.chooseLibrary('b');
    form.chooseLibrary('a');
    pending[2](tree('a', [entry('新')]));
    pending[1](tree('b'));
    pending[0](tree('a'));
    await Promise.resolve();
    expect(form.results().paths).toEqual(['新']);
    expect(form.values()?.library_id).toBe('a');
  });

  it('bounds the list at ten thousand paths and makes late exact matches selectable', async () => {
    const many = Array.from({ length: 10000 }, (_, index) => entry('Work/' + index));
    const form = setup(undefined, async (id) => tree(id, many));
    await Promise.resolve();
    expect(form.quickFolders()).toHaveLength(34);
    form.toggleSearch(true);
    expect(form.values()).toBeUndefined();
    expect(form.results().paths).toHaveLength(6);
    form.setPage(1666);
    expect(form.results().paths.at(-1)).toBe('Work/9999');
    form.search('work/99');
    expect(form.results().paths[0]).toBe('Work/99');
    form.chooseFolder('Work/9999');
    expect(form.values()?.folder).toBe('Work/9999');
    expect(form.quickFolders().some((item) => item.label === 'Work/9999')).toBe(true);
    form.toggleSearch(true);
    form.search('no match');
    expect(form.results().total).toBe(0);
    form.toggleSearch(false);
    expect(form.values()?.folder).toBe('Work/9999');
  });

  it('locks a batch to its indexed library without using the private source', () => {
    const read = vi.fn();
    const form = setup({ mode: 'create', batch }, read);
    form.chooseLibrary('a');
    form.chooseFolder('2026');
    expect(form.values()).toMatchObject({ library_id: 'b', import_batch_id: 'batch' });
    expect(form.name()).not.toContain(batch.source);
    expect(setup({ mode: 'create', library_id: 'a', batch }, read).values()).toBeUndefined();
    expect(setup({ mode: 'create', folder: '2026', batch }, read).values()).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
  });

  it('keeps an empty but identifiable existing batch distinct from a vanished one', () => {
    const existing = {
      ...work,
      import_batch_id: batch.id,
      library_id: batch.library_id,
      folder: undefined,
      batch: { ...batch, asset_count: 0 },
    };
    const edit = setup({ mode: 'edit', work: existing });
    expect(edit.values()?.import_batch_id).toBe(batch.id);
    expect(setup({ mode: 'create', batch: existing.batch }).values()).toBeUndefined();
    const vanished = setup({ mode: 'edit', work: { ...existing, batch: undefined } });
    expect(vanished.values()).toBeUndefined();
    expect(vanished.sourceError()).toContain('导入批次');
  });
});

describe('workflow stages', () => {
  it('protects the completed prefix and keeps one pending stage without changing the source', () => {
    const read = vi.fn();
    const form = setup({ mode: 'edit', work }, read);
    form.chooseLibrary('b');
    form.chooseFolder('');
    form.change(0, '重写');
    form.remove(0);
    form.remove(1);
    form.remove(1);
    expect(form.stages()).toEqual(['初筛', '交付']);
    form.change(1, '  打印  ');
    expect(form.values()).toMatchObject({
      stages: ['初筛', '打印'],
      library_id: 'a',
      folder: '2026/河岸',
    });
    expect(work.stages).toEqual(['初筛', '精修', '交付']);
    expect(read).not.toHaveBeenCalled();
  });

  it('allows only renaming after the last confirmation', () => {
    const form = setup({ mode: 'edit', work: { ...work, completed: 3 } });
    form.add();
    form.remove(1);
    form.change(2, '归档');
    form.rename('新的工作名');
    expect(form.values()).toMatchObject({ name: '新的工作名', stages: work.stages });
  });

  it('enforces stage count and validates controls and Unicode code point limits', async () => {
    const form = setup();
    await Promise.resolve();
    form.remove(0);
    form.remove(0);
    form.remove(0);
    expect(form.stages()).toHaveLength(1);
    for (let i = 0; i < 13; i++) form.add();
    expect(form.stages()).toHaveLength(12);
    expect(form.values()).toBeUndefined();
    for (const i of form.stages().keys()) form.change(i, '阶段 ' + i);
    expect(form.values()?.stages).toHaveLength(12);
    expect(workTextError('𠮷'.repeat(100))).toBe('');
    expect(workTextError('𠮷'.repeat(101))).toContain('100');
    expect(workTextError('𠮷'.repeat(32), true)).toBe('');
    expect(workTextError('𠮷'.repeat(33), true)).toContain('32');
    expect(workTextError('   ')).toContain('填写');
    expect(workTextError('A\u007f')).toContain('控制字符');
  });
});
