import type { Asset, Flag } from '../model';

export type CullFlag = Exclude<Flag, 'none'>;
export type CullResponse = {
  checked: number;
  missing: string[];
  marks: { id: string; flag: CullFlag }[];
  items?: Asset[];
};
export type CullRead = (ids: string[], details: boolean) => Promise<CullResponse>;
export const CULL_MARK_PAGE = 1000;

export function browserCullMarks(
  assets: ReadonlyMap<string, Asset>,
  params: Record<string, unknown>,
): CullResponse {
  const ids = params.ids;
  if (
    !Array.isArray(ids) ||
    !ids.length ||
    ids.length > CULL_MARK_PAGE ||
    new Set(ids).size !== ids.length ||
    ids.some((id) => typeof id !== 'string' || !id.trim())
  )
    throw new Error('选片清单无效。');
  const rows: CullResponse = { checked: ids.length, missing: [], marks: [] };
  if (params.include_items === true) rows.items = [];
  for (const id of ids) {
    const item = assets.get(id);
    if (!item) rows.missing.push(id);
    else if (item.flag === 'pick' || item.flag === 'reject') {
      rows.marks.push({ id, flag: item.flag });
      rows.items?.push({ ...item });
    }
  }
  return rows;
}

/** Reject partial, out-of-scope or ambiguous responses before publishing a single row.
 * A missing original that still has a catalog row can be reviewed offline. A missing
 * row means the original selection itself changed and must be opened again. */
export function validateCullPage(ids: string[], res: CullResponse, details: boolean) {
  const invalid = () => new Error('标记核对结果不完整，请重试。');
  if (res?.checked !== ids.length || !Array.isArray(res.missing) || !Array.isArray(res.marks))
    throw invalid();
  const remaining = new Set(ids);
  if (remaining.size !== ids.length) throw invalid();
  for (const id of res.missing) if (!remaining.delete(id)) throw invalid();
  const flags = new Map<string, CullFlag>();
  for (const item of res.marks) {
    if (!remaining.delete(item?.id) || (item.flag !== 'pick' && item.flag !== 'reject'))
      throw invalid();
    flags.set(item.id, item.flag);
  }
  const items = new Map<string, Asset>();
  if (!details && res.items !== undefined) throw invalid();
  if (details) {
    if (!Array.isArray(res.items) || flags.size !== res.items.length) throw invalid();
    for (const item of res.items) {
      if (
        !item ||
        !flags.has(item.id) ||
        flags.get(item.id) !== item.flag ||
        items.has(item.id) ||
        typeof item.filename !== 'string' ||
        !item.filename ||
        typeof item.path !== 'string' ||
        !item.path ||
        !Number.isSafeInteger(item.size) ||
        item.size < 0
      )
        throw invalid();
      items.set(item.id, item);
    }
  }
  if (res.missing.length) throw new Error('有照片已移出图库或进入废纸篓，请返回图库重新选片。');
  return { flags, items };
}

export async function readCullPages(
  ids: string[],
  details: boolean,
  read: CullRead,
  current: () => boolean,
  progress: (count: number) => void,
) {
  const flags = new Map<string, CullFlag>();
  const items = new Map<string, Asset>();
  for (let offset = 0; offset < ids.length; offset += CULL_MARK_PAGE) {
    if (!current()) return;
    const chunk = ids.slice(offset, offset + CULL_MARK_PAGE);
    const result = await read(chunk, details);
    if (!current()) return;
    const page = validateCullPage(chunk, result, details);
    for (const [id, flag] of page.flags) flags.set(id, flag);
    for (const [id, item] of page.items) items.set(id, item);
    progress(offset + chunk.length);
  }
  return { flags, items };
}
