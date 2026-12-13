import { createSignal } from 'solid-js';
import { readEditSavePreferences } from '../edit-preferences';
import { readRecipeClipboard } from '../edit/recipe';
import { errorMessage } from '../model';
import { chunkIds } from '../selection';
import type { UndoHistory } from '../undo';
import { type createSelectionReader, preferredEditIds } from './selection-files';

type Operation = 'auto' | 'paste' | 'reset';
interface EditResult {
  batch_id: string | null;
  updated: number;
  skipped: string[];
}
interface Options {
  selected: () => string[];
  library: () => string | undefined;
  files: ReturnType<typeof createSelectionReader>;
  execute: <T>(command: string, params: Record<string, unknown>) => Promise<T>;
  history: UndoHistory;
  refresh: () => Promise<void>;
  error: (message: string) => void;
  notice: (message: string) => void;
}

function editRequest(operation: Operation) {
  if (operation === 'auto')
    return {
      label: '批量一键优化',
      command: 'edit.batch_auto',
      suffix: '',
      params: { actions: ['all'], style: 'natural', strength: 80, source: 'auto' },
    };
  if (operation === 'reset')
    return {
      label: '批量重置编辑',
      command: 'edit.batch_apply',
      suffix: '',
      params: { recipe: null, source: 'user' },
    };
  const clip = readRecipeClipboard();
  if (!clip) throw new Error('剪贴板中暂无已复制的调色参数，请先在编辑面板点击“复制”。');
  const sections = clip.sections.filter((s) => s !== 'super_res');
  if (!sections.length) throw new Error('超分辨率放大不能批量粘贴，请复制其他调色参数。');
  const skip = clip.sections.includes('super_res') || (clip.recipe.super_res?.scale ?? 1) > 1;
  return {
    label: '批量粘贴调色',
    command: 'edit.batch_apply',
    suffix: skip ? '（已跳过超分辨率放大）' : '',
    params: { recipe: clip.recipe, sections, source: 'user' },
  };
}

/** One user action can span multiple service transactions. Undo each receipt
 * once; retain the outstanding receipts on failure for a safe retry. */
export function createBatchEdits(options: Options) {
  const [busy, setBusy] = createSignal(false);
  async function apply(operation: Operation) {
    const selection = options.selected();
    if (!selection.length || busy()) return;
    const library = options.library();
    const committed: string[] = [];
    const current = () => library === options.library();
    const refresh = async () => {
      if (current())
        await options
          .refresh()
          .catch((error) => options.error(`索引刷新未完成。${errorMessage(error)}`));
    };
    const restore = async () => {
      try {
        while (committed.length) {
          await options.execute('edit.batch_undo', { batch_id: committed.at(-1) });
          committed.pop();
        }
      } finally {
        await refresh();
      }
    };

    setBusy(true);
    try {
      const request = editRequest(operation);
      const ids =
        readEditSavePreferences().pairTarget === 'prefer_raw'
          ? preferredEditIds(selection, await options.files(selection))
          : selection;
      let count = 0;
      let skipped = 0;
      try {
        for (const group of chunkIds(ids)) {
          const result = await options.execute<EditResult>(request.command, {
            ids: group,
            ...request.params,
            label: `${request.label}（${group.length} 张）`,
          });
          if (result.batch_id && result.updated) committed.push(result.batch_id);
          count += result.updated;
          skipped += result.skipped?.length ?? 0;
        }
      } catch (error) {
        try {
          await restore();
        } catch (rollback) {
          options.history.push({
            label: `恢复${request.label}`,
            ids,
            revert: restore,
            toast: true,
          });
          throw new Error(
            `部分编辑未能回滚，请再次撤销。${errorMessage(error)} · ${errorMessage(rollback)}`,
          );
        }
        throw error;
      }
      const summary = `${request.label} · ${count} 张${skipped ? `，跳过 ${skipped} 张` : ''}${request.suffix}`;
      if (committed.length)
        options.history.push({ label: summary, toast: true, ids, revert: restore });
      else options.notice(summary);
      await refresh();
    } catch (error) {
      options.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }
  return {
    batchAutoBusy: busy,
    batchAutoEdits: () => apply('auto'),
    batchPasteEdits: () => apply('paste'),
    batchResetEdits: () => apply('reset'),
  };
}
