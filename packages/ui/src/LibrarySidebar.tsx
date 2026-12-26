import { For, Show, createEffect, createSignal, on, onCleanup } from 'solid-js';
import { Portal } from 'solid-js/web';
import Icon from './Icon';
import OverflowMenu from './OverflowMenu';
import { SidebarCollections, SidebarResizer } from './library/SidebarCollections';
import { IconButton, StatusDot } from './ui';
import type { MenuEntry } from './ui';
import type { Collection, FolderNode, Library, LibraryFolders } from './model';

export type FolderAction = 'cull' | 'overview' | 'export-picks' | 'scan' | 'workflow';

const SIDEBAR_COLLAPSED_KEY = 'nebulume.sidebar-collapsed';
const FOLDERS_COLLAPSED_KEY = 'nebulume.folders-collapsed';

function readFoldersCollapsed(): boolean {
  try {
    return localStorage.getItem(FOLDERS_COLLAPSED_KEY) === 'true';
  } catch {
    return false;
  }
}

function writeFoldersCollapsed(collapsed: boolean) {
  try {
    localStorage.setItem(FOLDERS_COLLAPSED_KEY, String(collapsed));
  } catch {
    /* Applies to this session. */
  }
}

export function readSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === 'true';
  } catch {
    return false;
  }
}

export function writeSidebarCollapsed(collapsed: boolean) {
  try {
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, String(collapsed));
  } catch {
    /* Applies to this session. */
  }
}

/** Libraries, virtual collections, and the open library's folders as a clear subordinate tree. */
export default function LibrarySidebar(props: {
  libraries: Library[];
  currentId?: string;
  folder: string;
  batchId?: string;
  folders?: LibraryFolders;
  collections?: Collection[];
  collectionId?: string;
  usable: (library: Library) => boolean;
  unavailableLabel: (library: Library) => string;
  checking?: (library: Library) => boolean;
  location: (library: Library) => string;
  demoLabel?: boolean;
  onLibrary: (library: Library) => void;
  onFolder: (path: string) => void;
  onFolderAction: (action: FolderAction, path: string) => void;
  onCollection?: (collectionId: string) => void;
  onCreateCollection?: (kind: 'manual' | 'smart') => void;
  onEditCollection?: (collection: Collection) => void;
  onDeleteCollection?: (collection: Collection) => void;
  onCommandPalette?: () => void;
  onAddLibrary: () => void;
  libraryMenu: (library: Library) => MenuEntry[];
  overviewOpen?: boolean;
  onOverview: () => void;
  onCollapse?: () => void;
}) {
  let list!: HTMLUListElement;
  const [branches, setBranches] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  const [collapsedLibraries, setCollapsedLibraries] = createSignal<ReadonlySet<string>>(new Set());
  const [foldersCollapsed, setFoldersCollapsed] = createSignal(readFoldersCollapsed());
  const [menu, setMenu] = createSignal<{ path: string; x: number; y: number }>();
  createEffect(on(() => props.currentId, () => setMenu(undefined)));
  const isLibraryExpanded = (id: string) =>
    props.currentId === id && !collapsedLibraries().has(id);
  const setLibraryCollapsed = (id: string, collapsed: boolean) =>
    setCollapsedLibraries((previous) => {
      const next = new Set(previous);
      if (collapsed) next.add(id);
      else next.delete(id);
      return next;
    });
  const toggleLibraryCollapsed = (id: string) =>
    setLibraryCollapsed(id, !collapsedLibraries().has(id));
  createEffect(() => {
    if (!menu()) return;
    const dismiss = () => setMenu(undefined);
    window.addEventListener('resize', dismiss);
    window.addEventListener('blur', dismiss);
    window.addEventListener('scroll', dismiss, true);
    onCleanup(() => {
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('blur', dismiss);
      window.removeEventListener('scroll', dismiss, true);
    });
  });
  // Only a pointer click that would change the scope conflicts with double-clicking
  // the same row to fold it. Keyboard navigation and switching libraries stay immediate.
  let pendingRoot: ReturnType<typeof setTimeout> | undefined;
  const cancelRoot = () => {
    clearTimeout(pendingRoot);
    pendingRoot = undefined;
  };
  createEffect(on(
    [() => props.currentId, () => props.folder, () => props.collectionId, () => props.batchId],
    cancelRoot,
  ));
  onCleanup(cancelRoot);
  function openLibrary(library: Library, clicks: number) {
    cancelRoot();
    if (props.currentId !== library.id) {
      setLibraryCollapsed(library.id, false);
      props.onLibrary(library);
      return;
    }
    if (!props.folder && !props.collectionId && !props.batchId) return;
    if (!clicks) props.onFolder('');
    else if (clicks === 1) pendingRoot = setTimeout(() => props.onFolder(''), 220);
  }
  const toggleFolders = () => {
    const next = !foldersCollapsed();
    setFoldersCollapsed(next);
    writeFoldersCollapsed(next);
  };
  createEffect(on([() => props.currentId, () => props.folder], ([id, path], previous) => {
    if (!id) return;
    setLibraryCollapsed(id, false);
    if (path) setFoldersCollapsed(false);
    setBranches((old) => {
      const next = new Map(id === previous?.[0] ? old : undefined);
      const parts = path.split('/');
      for (let i = 1; i < parts.length; i++) next.set(parts.slice(0, i).join('/'), true);
      return next;
    });
  }));
  // Reveal the active row without moving keyboard focus or scrolling the whole window.
  createEffect(on([() => props.currentId, () => props.folder, () => props.folders?.library_id], () => {
    const frame = requestAnimationFrame(() => {
      const target = list.querySelector<HTMLElement>('.tree-row.current') ??
        list.querySelector<HTMLElement>('.nav-library-item[aria-current="page"]');
      if (!target || !list.isConnected || !list.clientHeight) return;
      const area = list.getBoundingClientRect();
      const row = target.getBoundingClientRect();
      if (row.top < area.top) list.scrollTop += row.top - area.top;
      else if (row.bottom > area.bottom) list.scrollTop += row.bottom - area.bottom;
    });
    onCleanup(() => cancelAnimationFrame(frame));
  }));
  const isOpen = (node: FolderNode, depth: number) =>
    node.children.length > 0 && (branches().get(node.path) ?? depth === 0);
  const toggleNode = (node: FolderNode, depth: number) => {
    const open = isOpen(node, depth);
    setBranches((old) => new Map(old).set(node.path, !open));
  };
  function openMenu(event: MouseEvent, path: string) {
    event.stopPropagation();
    const anchor = (event.currentTarget as HTMLElement).getBoundingClientRect();
    setMenu({ path, x: anchor.right + 4, y: anchor.top - 4 });
    requestAnimationFrame(() =>
      document.querySelector<HTMLButtonElement>('.folder-menu button')?.focus(),
    );
  }
  const Node = (nodeProps: { node: FolderNode; depth: number }) => {
    const node = () => nodeProps.node;
    const open = () => isOpen(node(), nodeProps.depth);
    return (
      <li
        role="treeitem"
        aria-expanded={node().children.length ? open() : undefined}
        aria-selected={props.folder === node().path && !props.collectionId}
      >
        <div
          class="tree-row"
          classList={{ current: props.folder === node().path && !props.collectionId }}
          style={{ '--depth': nodeProps.depth }}
        >
          <button
            class="tree-chevron"
            classList={{ open: open(), none: !node().children.length }}
            tabindex="-1"
            aria-hidden="true"
            onClick={() => toggleNode(node(), nodeProps.depth)}
          >
            <Icon name="right" size={13} />
          </button>
          <button
            class="tree-label"
            onClick={() => props.onFolder(props.folder === node().path ? '' : node().path)}
          >
            <Icon name="folder" size={15} />
            <span class="tree-name" title={node().path}>{node().name}</span>
            <span class="tree-count">{node().count}</span>
          </button>
          <button
            class="tree-more"
            aria-label={`${node().name} 的操作`}
            onClick={(event) => openMenu(event, node().path)}
          >
            <Icon name="more" size={15} />
          </button>
        </div>
        <Show when={open()}>
          <ul role="group">
            <For each={node().children}>
              {(child) => <Node node={child} depth={nodeProps.depth + 1} />}
            </For>
          </ul>
        </Show>
      </li>
    );
  };
  const act = (action: FolderAction) => {
    const target = menu();
    setMenu(undefined);
    if (target) props.onFolderAction(action, target.path);
  };
  return (
    <aside class="library-sidebar" aria-label="图片库与文件夹">
      <SidebarResizer />
      <div class="library-sidebar-head">
        <span>图片库</span>
        <Show when={props.demoLabel}>
          <span class="demo-label">演示</span>
        </Show>
        <span class="library-sidebar-actions">
          <Show when={props.onCommandPalette}>
            <IconButton
              size="xs"
              icon="search"
              tipAlign="end"
              label="打开命令面板（⌘K）"
              shortcut="Meta+K Control+K"
              onClick={() => props.onCommandPalette?.()}
            />
          </Show>
          <IconButton
            size="xs"
            icon="plus"
            tipAlign="end"
            label="添加图片库"
            onClick={() => props.onAddLibrary()}
          />
          <Show when={props.onCollapse}>
            <IconButton
              size="xs"
              icon="chevron-left"
              tipAlign="end"
              label="收起图片库侧栏（⌘B）"
              shortcut="Meta+B Control+B"
              onClick={() => props.onCollapse?.()}
            />
          </Show>
        </span>
      </div>
      <ul ref={list} class="nav-library-list" aria-label="图片库列表">
        <For each={props.libraries}>
          {(library) => (
            <li>
              <div
                class={`nav-library-row ${
                  props.currentId === library.id &&
                  ((!props.folder && !props.collectionId) || !isLibraryExpanded(library.id))
                    ? 'active'
                    : ''
                }`}
              >
                <Show when={props.currentId === library.id}>
                  <button
                    type="button"
                    class="tree-chevron nav-library-chevron"
                    classList={{ open: isLibraryExpanded(library.id) }}
                    aria-expanded={isLibraryExpanded(library.id)}
                    aria-label={
                      isLibraryExpanded(library.id)
                        ? `折叠 ${library.name} 目录树`
                        : `展开 ${library.name} 目录树`
                    }
                    title={isLibraryExpanded(library.id) ? '折叠图片库目录树（也可双击图片库）' : '展开图片库目录树'}
                    onClick={(event) => {
                      event.stopPropagation();
                      toggleLibraryCollapsed(library.id);
                    }}
                  >
                    <Icon name="right" size={12} />
                  </button>
                </Show>
                <button
                  class={`nav-library-item ${props.currentId === library.id ? 'active' : ''}`}
                  aria-current={props.currentId === library.id ? 'page' : undefined}
                  aria-expanded={
                    props.currentId === library.id ? isLibraryExpanded(library.id) : undefined
                  }
                  aria-label={`打开图片库 ${library.name}${library.removable ? `（移动磁盘${library.volume_label ? ` ${library.volume_label}` : ''}）` : ''}，${props.unavailableLabel(library)}`}
                  title={`${library.removable ? `移动磁盘${library.volume_label ? `（${library.volume_label}）` : ''} · ` : ''}${props.location(library)}${props.currentId === library.id ? ' · 双击可折叠或展开' : ''}`}
                  onClick={(event) => openLibrary(library, event.detail)}
                  onDblClick={() => {
                    if (props.currentId === library.id) {
                      toggleLibraryCollapsed(library.id);
                    }
                  }}
                >
                  <Icon
                    name={
                      library.source_kind && library.source_kind !== 'local'
                        ? 'server'
                        : library.removable
                          ? 'usb'
                          : 'device-laptop'
                    }
                    size={16}
                  />
                  <span class="nav-library-name" title={library.name}>
                    {library.name}
                    <Show when={library.removable && library.volume_label}>
                      {(vol) => <span class="nav-library-vol"> · {vol()}</span>}
                    </Show>
                  </span>
                  <StatusDot
                    state={
                      props.checking?.(library)
                        ? 'warn'
                        : props.usable(library)
                          ? library.availability === 'online'
                            ? 'ok'
                            : 'off'
                          : 'bad'
                    }
                    label={
                      props.checking?.(library)
                        ? '正在检测连接…'
                        : props.unavailableLabel(library)
                    }
                  />
                </button>
                <span class="nav-library-more">
                  <OverflowMenu
                    size="xs"
                    label={`${library.name} 更多操作`}
                    items={props.libraryMenu(library)}
                  />
                </span>
              </div>
              <Show when={isLibraryExpanded(library.id)}>
                <div class="library-subnav">
                  <Show when={props.onCollection && props.onCreateCollection}>
                    <SidebarCollections
                      collections={props.collections ?? []}
                      activeCollectionId={props.collectionId ?? ''}
                      onSelect={(id) => props.onCollection?.(id)}
                      onCreate={(kind) => props.onCreateCollection?.(kind)}
                      onEdit={(coll) => props.onEditCollection?.(coll)}
                      onDelete={(coll) => props.onDeleteCollection?.(coll)}
                    />
                  </Show>
                  <Show
                    when={
                      props.folders?.library_id === library.id && props.folders.folders.length > 0
                    }
                  >
                    <div class="sidebar-folders">
                      <div class="library-subnav-head">
                        <button
                          type="button"
                          class="library-subnav-toggle"
                          aria-expanded={!foldersCollapsed()}
                          aria-label={foldersCollapsed() ? '展开文件夹' : '收起文件夹'}
                          onClick={toggleFolders}
                        >
                          <span
                            class="tree-chevron"
                            classList={{ open: !foldersCollapsed() }}
                            aria-hidden="true"
                          >
                            <Icon name="right" size={12} />
                          </span>
                          <span>文件夹</span>
                          <Show when={foldersCollapsed()}>
                            <span class="tree-count">{props.folders!.folders.length}</span>
                          </Show>
                        </button>
                      </div>
                      <Show when={!foldersCollapsed()}>
                        <ul class="folder-tree" role="tree" aria-label={`${library.name} 的文件夹`}>
                          <For each={props.folders!.folders}>
                            {(node) => <Node node={node} depth={0} />}
                          </For>
                        </ul>
                      </Show>
                    </div>
                  </Show>
                </div>
              </Show>
            </li>
          )}
        </For>
      </ul>
      <div class="nav-library-all">
        <button
          type="button"
          class="nav-library-item"
          aria-current={props.overviewOpen ? 'page' : undefined}
          onClick={() => props.onOverview()}
        >
          <Icon name="layout-grid" size={16} />
          <span class="nav-library-name">全部图片库</span>
          <span class="tree-count">{props.libraries.length}</span>
        </button>
      </div>
      <Show when={menu()}>
        {(open) => (
          <Portal>
            <button
              class="menu-scrim"
              aria-label="关闭文件夹操作"
              tabindex="-1"
              onClick={() => setMenu(undefined)}
            />
            <div
              class="folder-menu"
              role="menu"
              style={{
                left: `${Math.max(8, Math.min(open().x, (window.innerWidth || 1024) - 216))}px`,
                top: `${Math.max(8, Math.min(open().y, (window.innerHeight || 768) - 216))}px`,
              }}
              onKeyDown={(event) => event.key === 'Escape' && setMenu(undefined)}
            >
              <button role="menuitem" onClick={() => act('cull')}>
                <Icon name="check" size={15} />
                从这里开始选片
              </button>
              <button role="menuitem" onClick={() => act('workflow')}>
                <Icon name="list-check" size={15} />
                从此文件夹新建工作…
              </button>
              <button role="menuitem" onClick={() => act('overview')}>
                <Icon name="grid" size={15} />
                查看概览
              </button>
              <button role="menuitem" onClick={() => act('export-picks')}>
                <Icon name="export" size={15} />
                导出这里的留用…
              </button>
              <button role="menuitem" onClick={() => act('scan')}>
                <Icon name="refresh" size={15} />
                扫描更新
              </button>
            </div>
          </Portal>
        )}
      </Show>
    </aside>
  );
}
