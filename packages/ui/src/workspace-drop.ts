import { createSignal } from 'solid-js';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { execute } from './api';
import { errorMessage, type Asset, type Library } from './model';
import type { WorkspaceSection } from './workspace';

export interface DroppedPaths {
  folders: string[];
  images: string[];
  ignored: number;
}

export interface DroppedSource {
  path: string;
}

interface DropOptions {
  section: () => WorkspaceSection;
  blocked: () => boolean;
  libraries: () => Library[];
  enter: (library: Library) => void;
  create: (root: string) => void;
  open: (first: string, ids: string[]) => Promise<unknown>;
  action: (title: string, run: () => Promise<void>) => Promise<void>;
  notice: (message: string) => void;
  error: (message: string) => void;
}

export function dropIntent(section: WorkspaceSection, dropped: DroppedPaths) {
  const folder = dropped.folders[0];
  if (section === 'cards') {
    // A mixed drop must never silently widen the selection to an entire parent directory.
    return folder && dropped.folders.length === 1 && !dropped.images.length && !dropped.ignored
      ? ({ type: 'source', folder } as const)
      : ({ type: 'unsupported' } as const);
  }
  if (folder) return { type: 'library', folder } as const;
  if (dropped.images.length) return { type: 'open', images: dropped.images.slice(0, 100) } as const;
  return { type: 'unsupported' } as const;
}

export function createWorkspaceDrop(options: DropOptions) {
  const [active, setActive] = createSignal(false);
  const [source, setSource] = createSignal<DroppedSource>();
  const importing = () => options.section() === 'cards';
  let serial = 0;
  let disposed = false;

  async function accept(paths: string[]) {
    const token = ++serial;
    if (!paths.length || options.blocked()) return;
    const section = options.section();
    const dropped = await invoke<DroppedPaths>('classify_dropped', { paths });
    if (disposed || token !== serial || options.section() !== section || options.blocked()) return;
    const intent = dropIntent(section, dropped);
    switch (intent.type) {
      case 'source':
        setSource({ path: intent.folder });
        return;
      case 'library': {
        const existing = options
          .libraries()
          .find((lib) => !lib.storage_id && lib.root === intent.folder && !lib.hidden);
        if (existing) options.enter(existing);
        else options.create(intent.folder);
        if (dropped.folders.length > 1)
          options.notice(`一次只建立一个图片库，已使用 ${intent.folder}。`);
        return;
      }
      case 'open':
        await options.action('正在打开影像…', async () => {
          const ids: string[] = [];
          for (const path of intent.images)
            ids.push((await execute<Asset>('file.open', { path })).id);
          await options.open(ids[0], ids);
        });
        return;
      case 'unsupported':
        options.error(
          importing()
            ? '请一次拖入一个来源文件夹。扫描后可以按日期或文件挑选。'
            : '拖入的内容不是文件夹或支持的影像文件。',
        );
    }
  }

  function listen() {
    let stop: (() => void) | undefined;
    void getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        if (disposed) return;
        setActive(!options.blocked() && (payload.type === 'enter' || payload.type === 'over'));
        if (payload.type === 'drop')
          void accept(payload.paths).catch((e) => options.error(errorMessage(e)));
      })
      .then((unsubscribe) => {
        if (disposed) unsubscribe();
        else stop = unsubscribe;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      stop?.();
    };
  }

  return {
    active,
    source,
    listen,
    title: () => (importing() ? '松开以扫描来源' : '松开以添加'),
    detail: () =>
      importing() ? '拖入一个文件夹，原片留在原处' : '文件夹建立图片库，影像文件直接打开',
  };
}
