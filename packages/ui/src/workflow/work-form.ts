import { batch, createSignal, onCleanup } from 'solid-js';
import { batchLabel } from '../library/batch-navigation';
import { errorMessage, type Library, type LibraryFolders } from '../model';
import type { WorkDraft, WorkFormValues } from './types';

const MAX_STAGES = 12;
const QUICK_FOLDERS = 32;
const SEARCH_PAGE = 6;
const control = /[\p{Cc}\u2028\u2029]/u;

function binding(library?: Library) {
  if (!library) return;
  return JSON.stringify([
    library.id,
    library.root,
    library.storage_id,
    library.source_prefix,
    library.source_revision,
  ]);
}

function directories(tree: LibraryFolders) {
  const remaining = tree.folders.slice().reverse();
  const paths = new Set<string>();
  while (remaining.length) {
    const entry = remaining.pop()!;
    if (entry.path && entry.count > 0) paths.add(entry.path);
    for (let i = entry.children.length - 1; i >= 0; i--) remaining.push(entry.children[i]);
  }
  return paths;
}

export function workTextError(text: string, stage = false) {
  const label = stage ? '阶段名称' : '工作名称';
  const limit = stage ? 32 : 100;
  if (!text.trim()) return `请填写${label}。`;
  if (control.test(text)) return `${label}不能包含控制字符。`;
  if (Array.from(text.trim()).length > limit) return `${label}最多 ${limit} 个字符。`;
  return '';
}

export function createWorkForm(
  draft: WorkDraft,
  libraries: () => Library[],
  read: (id: string) => Promise<LibraryFolders>,
) {
  const existing = draft.mode === 'edit' ? draft.work : undefined;
  const source = draft.mode === 'create' ? draft : draft.work;
  const imported = source.batch;
  const fixed = !!(existing || imported);
  const visible = () => libraries().filter((item) => !item.hidden);
  const [libraryId, setLibraryId] = createSignal(
    source.library_id ?? imported?.library_id ?? visible()[0]?.id ?? '',
  );
  const library = () => visible().find((item) => item.id === libraryId());
  const [identity, setIdentity] = createSignal(binding(library()));
  const [folder, setFolder] = createSignal(source.folder ?? '');
  const [paths, setPaths] = createSignal(new Set<string>());
  const [loading, setLoading] = createSignal(false);
  const [failure, setFailure] = createSignal('');
  let version = 0;
  onCleanup(() => ++version);

  async function load(id: string) {
    const request = ++version;
    batch(() => {
      setLoading(true);
      setFailure('');
      setPaths(new Set<string>());
    });
    try {
      const tree = await read(id);
      if (request !== version) return;
      if (tree.library_id !== id) throw new Error('目录与图片库不匹配。');
      if (!(tree.total > 0)) throw new Error('图片库里还没有照片。');
      setPaths(directories(tree));
    } catch (error) {
      if (request === version) setFailure(errorMessage(error) || '无法读取目录。');
    } finally {
      if (request === version) setLoading(false);
    }
  }

  if (!fixed && library()) void load(libraryId());

  function chooseLibrary(id: string) {
    const next = visible().find((item) => item.id === id);
    if (fixed || !next || id === libraryId()) return;
    batch(() => {
      setLibraryId(id);
      setIdentity(binding(next));
      setFolder('');
      void load(id);
    });
  }

  const missing = () => !library() || binding(library()) !== identity();
  function sourceError() {
    if (missing())
      return fixed
        ? '图片库不可用或位置已更改，请重新打开工作。'
        : '图片库不可用或位置已更改，请关闭后重新选择来源。';
    if (existing?.source_unavailable || existing?.archived) return '这项工作暂时无法编辑。';
    if (existing?.import_batch_id && existing.import_batch_id !== imported?.id)
      return '无法核对导入批次，请刷新工作。';
    if (imported) {
      if (
        folder() ||
        !imported.id ||
        imported.library_id !== libraryId() ||
        (!existing && !(imported.asset_count > 0))
      )
        return '导入批次不可用。';
    } else if (!fixed) {
      if (failure()) return failure();
      if (!loading() && folder() && !paths().has(folder())) return '目录已失效，请重新选择。';
    }
    return '';
  }

  const [searching, setSearching] = createSignal(false);
  const [query, setQuery] = createSignal('');
  const [page, setPage] = createSignal(0);
  function search(text: string) {
    batch(() => {
      setPage(0);
      setQuery(text);
    });
  }
  function toggleSearch(open: boolean) {
    batch(() => {
      search('');
      setSearching(open);
    });
  }
  function chooseFolder(path: string) {
    if (fixed || loading() || failure() || missing() || (path && !paths().has(path))) {
      toggleSearch(false);
      return;
    }
    batch(() => {
      setFolder(path);
      toggleSearch(false);
    });
  }
  function quickFolders() {
    const quick: string[] = [];
    for (const path of paths()) {
      if (quick.length === QUICK_FOLDERS) break;
      quick.push(path);
    }
    if (folder() && paths().has(folder()) && !quick.includes(folder())) quick.unshift(folder());
    const options = quick.map((path) => ({ value: '/' + path, label: path }));
    options.unshift({ value: '/', label: '整个图片库' });
    if (paths().size > quick.length) options.push({ value: '__search', label: '查找其他目录…' });
    return options;
  }
  function results() {
    const needle = query().trim().toLowerCase();
    const matches: string[] = [];
    for (const path of paths()) {
      const key = path.toLowerCase();
      if (key === needle) matches.unshift(path);
      else if (key.includes(needle)) matches.push(path);
    }
    const pages = Math.max(1, Math.ceil(matches.length / SEARCH_PAGE));
    const index = Math.max(0, Math.min(pages - 1, page()));
    return {
      paths: matches.slice(index * SEARCH_PAGE, (index + 1) * SEARCH_PAGE),
      index,
      pages,
      total: matches.length,
    };
  }

  const [typed, setTyped] = createSignal(existing?.name);
  function name() {
    const suggestion = imported
      ? `导入 · ${batchLabel(imported)}`
      : folder().split('/').at(-1) || library()?.name || '';
    return (
      typed() ??
      Array.from(suggestion.replace(/\p{Cc}/gu, ' ').trim())
        .slice(0, 100)
        .join('')
    );
  }
  const completed = existing?.completed ?? 0;
  const finished = completed === existing?.stages.length;
  const [stages, setStages] = createSignal(existing?.stages.slice() ?? ['选片', '精修', '交付']);
  const canAdd = () => !finished && stages().length < MAX_STAGES;
  const canEdit = (i: number) => i >= completed && i < stages().length;
  const canRemove = (i: number) => canEdit(i) && stages().length > completed + 1;
  const stageError = () =>
    stages()
      .map((item) => workTextError(item, true))
      .find(Boolean) ?? '';
  function values(): WorkFormValues | undefined {
    if (searching() || loading() || sourceError() || workTextError(name()) || stageError()) return;
    const { root, storage_id, source_prefix } = library()!;
    return {
      expected_binding: { root, storage_id, source_prefix },
      name: name().trim(),
      stages: stages().map((item) => item.trim()),
      library_id: libraryId(),
      folder: folder() || undefined,
      import_batch_id: existing?.import_batch_id ?? imported?.id,
    };
  }
  return {
    existing,
    fixed,
    imported,
    visible,
    library,
    libraryId,
    chooseLibrary,
    folder,
    chooseFolder,
    quickFolders,
    searching,
    toggleSearch,
    search,
    query,
    results,
    setPage,
    loading,
    failure,
    missing,
    retry: () => !fixed && !missing() && !loading() && load(libraryId()),
    sourceError,
    name,
    suggested: () => typed() === undefined,
    rename: (value: string) => setTyped(value),
    completed,
    finished,
    stages,
    canAdd,
    canEdit,
    canRemove,
    add: () => canAdd() && setStages((list) => [...list, '']),
    remove: (i: number) => canRemove(i) && setStages((list) => list.filter((_, j) => j !== i)),
    change: (i: number, value: string) =>
      canEdit(i) && setStages((list) => list.map((entry, j) => (i === j ? value : entry))),
    stageError,
    values,
  };
}
