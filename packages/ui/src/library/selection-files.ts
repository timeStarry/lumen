import type { Asset, AssetListOptions, AssetListResult } from '../model';
import type { ExportAsset } from '../photo-actions';

/** asset.get lacks the representative's RAW/JPEG group. Read missing members
 * from the same filtered projection, then retain only the export/edit fields. */
export function createSelectionReader(
  query: () => AssetListOptions,
  current: () => ReadonlyMap<string, Asset>,
  fetch: (params: AssetListOptions) => Promise<AssetListResult>,
) {
  return async (ids: readonly string[]) => {
    const snapshot = query();
    const selected = new Map<string, ExportAsset>();
    const missing = new Set(ids);
    function take(item: ExportAsset) {
      if (!missing.delete(item.id)) return;
      const { id, filename, kind, captured_at, variants } = item;
      selected.set(id, { id, filename, kind, captured_at, variants });
    }
    const known = current();
    for (const id of ids) {
      const item = known.get(id);
      if (item) take(item);
    }
    for (let offset = 0; missing.size; ) {
      const page = await fetch({ ...snapshot, offset, limit: 1000 });
      for (const item of page.items) take(item);
      offset += page.items.length;
      if (!page.items.length || offset >= page.total) break;
    }
    if (missing.size)
      throw new Error(`所选照片中有 ${missing.size} 张不再匹配当前列表。请刷新后重新选择。`);
    if (snapshot.library_id !== query().library_id)
      throw new Error('当前图片库已切换，本次操作已停止。');
    return selected;
  };
}

export function preferredEditIds(ids: string[], selection: ReadonlyMap<string, ExportAsset>) {
  return [
    ...new Set(
      ids.map((id) => {
        const item = selection.get(id);
        if (item?.kind !== 'raw' && item?.variants?.length === 2)
          return item.variants.find((v) => v.kind === 'raw')?.id ?? id;
        return id;
      }),
    ),
  ];
}
