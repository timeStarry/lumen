import { createSignal } from 'solid-js';
import {
  errorMessage,
  type Collection,
  type CollectionKind,
  type ImportBatch,
  type SmartCollectionRules,
} from '../model';
import { writeLastCollectionId } from '../preferences';
import { createCollectionLists, type CollectionReader } from './collection-lists';

interface Port extends CollectionReader {
  selected: () => string[];
  active: () => boolean;
  afterSelection: (action: () => void) => void;
  clearFolder: (fromBatch?: boolean) => void;
  refreshGrid: () => void;
  notice: (message: string) => void;
  error: (message: string) => void;
}

export interface CollectionForm {
  name: string;
  kind: CollectionKind;
  rules?: SmartCollectionRules;
  includeSelection: boolean;
}

export interface Editor {
  kind: CollectionKind;
  existing?: Collection;
  batch?: ImportBatch;
  count: number;
  save: (form: CollectionForm) => Promise<void>;
  close: () => void;
}

export interface Picker {
  libraryId: string;
  count: number;
  add: (collection: Collection) => Promise<void>;
  create: (name: string) => Promise<void>;
  close: () => void;
}

const receiptError = '服务未返回可核对的精选集结果，请刷新后确认。';

function verify(item: Collection, library: string, kind: CollectionKind, id?: string) {
  if (
    !item?.id ||
    typeof item.name !== 'string' ||
    item.library_id !== library ||
    item.kind !== kind ||
    (id && item.id !== id) ||
    !Number.isSafeInteger(item.item_count) ||
    item.item_count < 0
  )
    throw new Error(receiptError);
}

function fileCount(value: number) {
  if (!Number.isSafeInteger(value) || value < 0) throw new Error(receiptError);
  return value;
}

function checkSize(ids: string[]) {
  if (ids.length > 100_000) throw new Error('一次最多选择 100,000 张照片，请缩小选区后重试。');
}

export function needsRuleRepair(item: Collection | undefined, rules?: SmartCollectionRules) {
  return (
    !!item?.rule_error &&
    !(
      rules?.import_batch_id ||
      rules?.rating ||
      (rules?.flag && rules.flag !== 'any') ||
      (rules?.color_label && rules.color_label !== 'any') ||
      (rules?.format && rules.format !== 'all') ||
      rules?.camera?.trim() ||
      rules?.keyword?.trim() ||
      rules?.query?.trim()
    )
  );
}

export function createCollectionActions(port: Port) {
  const lists = createCollectionLists(port);
  const [collectionId, setCollectionId] = createSignal('');
  const activeCollection = () => lists.collections().find((c) => c.id === collectionId());
  const [editor, setEditor] = createSignal<Editor>();
  const [picker, setPicker] = createSignal<Picker>();
  const pending = new Set<string>();
  let generation = 0;

  async function write<T>(
    id: string | undefined,
    command: string,
    params: Record<string, unknown>,
  ) {
    if (id && pending.has(id)) throw new Error('正在更新这个精选集，请稍后重试。');
    if (id) pending.add(id);
    try {
      return await port.execute<T>(command, params);
    } finally {
      if (id) pending.delete(id);
    }
  }

  function reset() {
    generation++;
    setEditor(undefined);
    setPicker(undefined);
    setCollectionId('');
    lists.reset();
  }

  function snapshot() {
    const session = generation;
    const library = port.library();
    const active = collectionId();
    const ids = port.active() ? [...port.selected()] : [];
    return {
      library,
      active,
      ids,
      current: () => generation === session && library === port.library(),
    };
  }

  function created(item: Collection, count: number) {
    const message = `已创建“${item.name}”，共 ${item.item_count} 张照片。`;
    if (count && !item.item_count) port.error(message + '所选照片未显示在精选集中，请刷新核对。');
    else port.notice(message);
  }

  function edit(kind: CollectionKind, existing?: Collection, batch?: ImportBatch) {
    const selection = snapshot();
    const { library, ids } = selection;
    if (!library || (existing && existing.library_id !== library)) return;
    if (batch && (batch.library_id !== library || !batch.id || !(batch.asset_count > 0))) return;
    const state: Editor = {
      kind,
      batch,
      existing,
      count: existing || batch ? 0 : ids.length,
      close: () => {
        if (editor() === state) setEditor(undefined);
      },
      async save(form) {
        if (editor() !== state || !selection.current()) return;
        const next = batch ? 'smart' : existing?.kind ?? form.kind;
        const rules = batch ? { import_batch_id: batch.id } : form.rules;
        const seed = !existing && next === 'manual' && form.includeSelection ? ids : [];
        checkSize(seed);
        if (needsRuleRepair(existing, form.rules)) throw new Error('请重新指定至少一项筛选条件。');
        const item = await write<Collection>(
          existing?.id,
          existing ? 'collection.update' : 'collection.create',
          {
            ...(existing ? { id: existing.id } : { library_id: library, kind: next }),
            name: form.name,
            ...(next === 'smart' ? { rules } : {}),
            ...(seed.length ? { asset_ids: seed } : {}),
          },
        );
        if (editor() !== state || !selection.current()) return;
        verify(item, library, next, existing?.id);
        if (batch && item.rules?.import_batch_id !== batch.id) throw new Error(receiptError);
        state.close();
        lists.upsert(item);
        // Older services could create the container while dropping its seed.
        // Keep the original grid and selection available for adding them again.
        if (seed.length && !item.item_count) return created(item, seed.length);
        const same = collectionId() === item.id;
        port.clearFolder(!!batch);
        setCollectionId(item.id);
        if (same && next === 'smart') port.refreshGrid();
        if (existing) port.notice(`已保存“${item.name}”，共 ${item.item_count} 张照片。`);
        else created(item, seed.length);
      },
    };
    setEditor(state);
  }

  function pick(selection = snapshot()) {
    const { library, ids } = selection;
    if (!library || !selection.current() || !ids.length) return;
    const current = () => selection.current() && picker() === state;
    const state: Picker = {
      libraryId: library,
      count: ids.length,
      close: () => {
        if (picker() === state) setPicker(undefined);
      },
      async add(target) {
        if (!current()) return;
        checkSize(ids);
        const result = await write<{ added: number; collection: Collection }>(
          target.id,
          'collection.add_assets',
          { id: target.id, asset_ids: ids },
        );
        if (!current()) return;
        const item = result?.collection;
        verify(item, library, 'manual', target.id);
        const added = fileCount(result.added);
        state.close();
        writeLastCollectionId(library, item.id);
        lists.upsert(item);
        if (added && collectionId() === item.id) port.refreshGrid();
        port.notice(
          added
            ? `已将 ${added} 个文件加入“${item.name}”，精选集共 ${item.item_count} 张照片。`
            : `所选照片已在“${item.name}”中，精选集共 ${item.item_count} 张照片。`,
        );
      },
      async create(name) {
        if (!current()) return;
        checkSize(ids);
        const item = await port.execute<Collection>('collection.create', {
          library_id: library,
          name,
          kind: 'manual',
          asset_ids: ids,
        });
        if (!current()) return;
        verify(item, library, 'manual');
        state.close();
        writeLastCollectionId(library, item.id);
        lists.upsert(item);
        created(item, ids.length);
      },
    };
    setPicker(state);
  }

  async function remove(selection = snapshot()) {
    const { library, ids } = selection;
    const target = activeCollection();
    if (
      !library ||
      !selection.current() ||
      !target ||
      target.id !== selection.active ||
      target.kind !== 'manual' ||
      !ids.length ||
      pending.has(target.id)
    )
      return;
    try {
      checkSize(ids);
      const result = await write<{ removed: number; collection: Collection }>(
        target.id,
        'collection.remove_assets',
        { id: target.id, asset_ids: ids },
      );
      if (!selection.current()) return;
      const item = result?.collection;
      verify(item, library, 'manual', target.id);
      const removed = fileCount(result.removed);
      lists.upsert(item);
      // A background refresh prunes only departed members and keeps the user's
      // new focus, the current page span and any later cross-page selection.
      if (collectionId() !== target.id || !port.active()) return;
      port.refreshGrid();
      port.notice(
        removed
          ? `已从“${item.name}”移出 ${removed} 个文件，精选集共 ${item.item_count} 张照片。原片保留不变。`
          : `所选照片已不在“${item.name}”中，精选集共 ${item.item_count} 张照片。`,
      );
    } catch (error) {
      if (selection.current()) port.error(errorMessage(error));
    }
  }

  async function deleteCollection(item: Collection) {
    if (item.library_id !== port.library() || pending.has(item.id)) return;
    const session = generation;
    try {
      const result = await write<{ id: string }>(item.id, 'collection.delete', { id: item.id });
      if (session !== generation || port.library() !== item.library_id) return;
      if (result?.id !== item.id) throw new Error(receiptError);
      lists.drop(item.id);
      if (collectionId() === item.id) setCollectionId('');
      port.notice(`已删除精选集“${item.name}”，原始照片与评分保留不变。`);
    } catch (error) {
      if (session === generation && port.library() === item.library_id)
        port.error(errorMessage(error));
    }
  }

  return {
    ...lists,
    reset,
    collectionId,
    setCollectionId,
    activeCollection,
    editor,
    picker,
    snapshot,
    pick,
    remove,
    deleteCollection,
    fromBatch: (batch: ImportBatch) => edit('smart', undefined, batch),
    edit: (kind: CollectionKind, existing?: Collection) =>
      port.afterSelection(() => edit(kind, existing)),
  };
}
