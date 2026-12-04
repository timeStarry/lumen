import { createMemo, createSignal, For, onCleanup, onMount, Show } from 'solid-js';
import {
  chooseDirectory,
  desktop,
  execute,
  readPregenerate,
  writePregenerate,
  readWatchLibraries,
  watchLibraries,
  writeWatchLibraries,
} from './api';
import {
  EDIT_PREFS_CHANGED_EVENT,
  PAIR_EDIT_TARGET_OPTIONS,
  SAVE_DESTINATION_MODE_OPTIONS,
  readEditSavePreferences,
  writeEditSavePreferences,
  type EditSavePreferences,
  type PairEditTarget,
  type SaveDestinationMode,
} from './edit-preferences';
import type { XmpPolicy } from './model';
import Icon from './Icon';
import {
  Button,
  DataTable,
  Group,
  Kbd,
  ListRow,
  Select,
  Switch,
  TextInput,
} from './ui';
import {
  AUTO_ADVANCE_OPTIONS,
  readAutoAdvanceMode,
  writeAutoAdvanceMode,
  type AutoAdvanceMode,
} from './culling';
import {
  DEFAULT_SORT_CHANGED_EVENT,
  SORT_DIRECTION_OPTIONS,
  SORT_FIELD_OPTIONS,
  readDefaultLibrarySort,
  writeDefaultLibrarySort,
  type LibrarySortDirection,
  type LibrarySortField,
  type LibrarySortPreference,
} from './sort-preferences';
import {
  readOverlayFades,
  readToolbarAutoHide,
  writeOverlayFades,
  writeToolbarAutoHide,
} from './overlay-layout';
import {
  VIEWER_PREFETCH_CHANGED_EVENT,
  VIEWER_PREFETCH_OPTIONS,
  readViewerPrefetchMode,
  writeViewerPrefetchMode,
  type ViewerPrefetchMode,
} from './prefetch-preferences';
import { setThemePreference, themeNotice, themePreference, type ThemePreference } from './theme';
import { motionPreference, setMotionPreference, type MotionPreference } from './motion';
import CacheSettings from './CacheSettings';
import AiWorkspaceSection from './settings/AiWorkspaceSection';
import {
  SETTINGS_NAV_GROUPS,
  SETTINGS_SECTION_MAP,
  SETTINGS_SECTIONS,
  resolveSettingsHash,
  searchSettings,
  type SettingsSectionId,
} from './settings/settings-search';
import { AboutPanel, useHasPendingUpdate } from './UpdatePanel';
import { SHORTCUT_GROUPS } from './keymap';
import type { WorkspaceSection } from './workspace';
import './settings/SettingsWorkspace.css';

function BrowsingSettings() {
  const [defaultSort, setDefaultSort] = createSignal<LibrarySortPreference>(
    readDefaultLibrarySort(),
  );
  const [autoMode, setAutoMode] = createSignal<AutoAdvanceMode>(readAutoAdvanceMode());
  const [prefetchMode, setPrefetchMode] = createSignal<ViewerPrefetchMode>(
    readViewerPrefetchMode(),
  );
  const [pregenerate, setPregenerate] = createSignal(readPregenerate());
  const [watching, setWatching] = createSignal(readWatchLibraries());
  const [toolbarAutoHide, setToolbarAutoHide] = createSignal(readToolbarAutoHide(localStorage));
  const [fades, setFades] = createSignal(readOverlayFades(localStorage));
  onMount(() => {
    const syncPrefs = () => {
      setAutoMode(readAutoAdvanceMode());
      setDefaultSort(readDefaultLibrarySort());
      setPrefetchMode(readViewerPrefetchMode());
    };
    window.addEventListener('storage', syncPrefs);
    window.addEventListener(DEFAULT_SORT_CHANGED_EVENT, syncPrefs);
    window.addEventListener(VIEWER_PREFETCH_CHANGED_EVENT, syncPrefs);
    onCleanup(() => {
      window.removeEventListener('storage', syncPrefs);
      window.removeEventListener(DEFAULT_SORT_CHANGED_EVENT, syncPrefs);
      window.removeEventListener(VIEWER_PREFETCH_CHANGED_EVENT, syncPrefs);
    });
  });
  return (
    <>
      <Group title="查看与选片">
        <ListRow
          data-setting-id="browsing-prefetch"
          title="查看器预加载"
          labelFor="viewer-prefetch-mode"
          description="看图与选片时沿翻页方向提前解码后续照片（远端库仅预取轻量预览帧），切换几乎零等待。"
          control={
            <Select
              id="viewer-prefetch-mode"
              size="sm"
              value={prefetchMode()}
              onChange={(value) => {
                setPrefetchMode(writeViewerPrefetchMode(value as ViewerPrefetchMode));
              }}
              options={VIEWER_PREFETCH_OPTIONS}
            />
          }
        />
        <ListRow
          data-setting-id="browsing-auto-advance"
          title="打标后自动下一张"
          labelFor="cull-auto-advance"
          description="选片打星、打旗或标色后，无后续操作满设定时长即自动翻到下一张；查看器顶栏可随时一键暂停或恢复。"
          control={
            <Select
              id="cull-auto-advance"
              size="sm"
              value={autoMode()}
              onChange={(value) => {
                const next = value as AutoAdvanceMode;
                setAutoMode(next);
                writeAutoAdvanceMode(next);
              }}
              options={AUTO_ADVANCE_OPTIONS}
            />
          }
        />
        <ListRow
          data-setting-id="browsing-toolbar-autohide"
          title="自动隐藏查看器顶栏"
          description="开启后窄顶栏半透明悬浮于画面顶部，鼠标离开顶部区域后自动隐去，靠近顶部即唤出；关闭时固定常驻且绝不遮挡图像。"
          control={
            <Switch
              label="自动隐藏查看器顶栏"
              checked={toolbarAutoHide()}
              onChange={(value) => {
                setToolbarAutoHide(value);
                writeToolbarAutoHide(localStorage, value);
              }}
            />
          }
        />
        <ListRow
          data-setting-id="browsing-overlay-fades"
          title="叠加信息随工具栏淡出"
          description="关闭时四角信息一直显示，按 D 隐藏或显示。"
          control={
            <Switch
              label="叠加信息随工具栏淡出"
              checked={fades()}
              onChange={(value) => {
                setFades(value);
                writeOverlayFades(localStorage, value);
              }}
            />
          }
        />
      </Group>

      <Group title="图片库与索引">
        <ListRow
          data-setting-id="browsing-default-sort"
          title="图片库默认排序"
          labelFor="library-default-sort"
          description="进入任一图片库或点击“重置视图”时默认应用的排序方式；浏览时在工具栏切换排序仅作用于当前会话。"
          control={
            <>
              <Select
                id="library-default-sort"
                size="sm"
                value={defaultSort().sortBy}
                onChange={(value) => {
                  setDefaultSort(writeDefaultLibrarySort({ sortBy: value as LibrarySortField }));
                }}
                options={SORT_FIELD_OPTIONS}
              />
              <Select
                aria-label="默认排序方向"
                size="sm"
                value={defaultSort().direction}
                onChange={(value) => {
                  setDefaultSort(
                    writeDefaultLibrarySort({ direction: value as LibrarySortDirection }),
                  );
                }}
                options={SORT_DIRECTION_OPTIONS}
              />
            </>
          }
        />
        <Show when={desktop}>
          <ListRow
            data-setting-id="browsing-pregenerate"
            title="扫描后预生成缩略图"
            description="扫描本地图片库后在后台按当前网格尺寸渲染缩略图，首次浏览更快。不下载远端照片，空间计入缓存上限。"
            control={
              <Switch
                label="扫描后预生成缩略图"
                checked={pregenerate()}
                onChange={(value) => {
                  setPregenerate(value);
                  writePregenerate(value);
                }}
              />
            }
          />
          <ListRow
            data-setting-id="browsing-watch"
            title="自动更新本地图片库"
            description="文件新增、删除、移动或改名后约 3 秒重新索引，评级与裁剪随照片保留。网络存储不受影响。"
            control={
              <Switch
                label="自动更新本地图片库"
                checked={watching()}
                onChange={(value) => {
                  setWatching(value);
                  writeWatchLibraries(value);
                  void watchLibraries(value).catch(() => undefined);
                }}
              />
            }
          />
        </Show>
      </Group>
    </>
  );
}

function EditAndExportSettings() {
  const [prefs, setPrefs] = createSignal<EditSavePreferences>(readEditSavePreferences());
  const [xmpAutoWrite, setXmpAutoWrite] = createSignal(true);
  onMount(() => {
    void execute<XmpPolicy>('xmp.policy.get')
      .then((res) => setXmpAutoWrite(res?.auto_write ?? true))
      .catch(() => undefined);
    const sync = () => setPrefs(readEditSavePreferences());
    window.addEventListener('storage', sync);
    window.addEventListener(EDIT_PREFS_CHANGED_EVENT, sync);
    onCleanup(() => {
      window.removeEventListener('storage', sync);
      window.removeEventListener(EDIT_PREFS_CHANGED_EVENT, sync);
    });
  });
  function update(patch: Partial<EditSavePreferences>) {
    setPrefs(writeEditSavePreferences(patch));
  }
  async function pickFixedDir() {
    const chosen = await chooseDirectory('选择作品默认导出文件夹');
    if (chosen) update({ fixedDirectory: chosen });
  }
  return (
    <>
      <Group title="编辑与元数据">
        <ListRow
          data-setting-id="edit-pair-target"
          title="配对 RAW + JPG 编辑目标"
          labelFor="edit-pair-target"
          description="开启同目录 RAW + JPG 合并显示时，按 E 进入编辑的默认源文件。两份文件的非破坏配方彼此独立，也可随时在编辑面板顶栏徽标中切换。"
          control={
            <Select
              id="edit-pair-target"
              size="sm"
              value={prefs().pairTarget}
              onChange={(value) => update({ pairTarget: value as PairEditTarget })}
              options={PAIR_EDIT_TARGET_OPTIONS}
            />
          }
        />
        <ListRow
          data-setting-id="edit-xmp-sync"
          title="自动同步 .xmp 伴随文件"
          description="修改本地或远端存储（WebDAV / S3）照片的星级、旗标或裁剪时自动无损更新同名 .xmp（完整保留 Lightroom / Camera Raw 原有显影参数，绝不改动原片）。"
          control={
            <Switch
              label="自动同步 .xmp 伴随文件"
              checked={xmpAutoWrite()}
              onChange={(value) => {
                setXmpAutoWrite(value);
                void execute('xmp.policy.set', { auto_write: value }).catch(() =>
                  setXmpAutoWrite(!value),
                );
              }}
            />
          }
        />
      </Group>
      <Group title="导出成片（JPEG）">
        <ListRow
          data-setting-id="edit-save-mode"
          title="成片默认导出位置"
          labelFor="edit-save-mode"
          description="点击「导出成片」或按 Ctrl+Shift+E 导出成片（JPEG）时的默认保存目录（自动防重名，绝不覆盖原片）。"
          control={
            <Select
              id="edit-save-mode"
              size="sm"
              value={prefs().saveMode}
              onChange={(value) => update({ saveMode: value as SaveDestinationMode })}
              options={SAVE_DESTINATION_MODE_OPTIONS}
            />
          }
        />
        <Show when={prefs().saveMode === 'subfolder'}>
          <ListRow
            data-setting-id="edit-save-subfolder"
            title="导出子文件夹名称"
            labelFor="edit-save-subfolder"
            description="首次导出成片时将在原片所在目录下自动创建此子文件夹，保持原片目录整洁。"
            control={
              <TextInput
                id="edit-save-subfolder"
                size="sm"
                aria-label="导出子文件夹名称"
                value={prefs().subfolderName}
                onInput={(e) => update({ subfolderName: e.currentTarget.value })}
                placeholder="Lumen 导出"
              />
            }
          />
        </Show>
        <Show when={prefs().saveMode === 'fixed'}>
          <ListRow
            data-setting-id="edit-save-fixed-dir"
            title="固定导出文件夹"
            labelFor="edit-save-fixed-dir"
            description={prefs().fixedDirectory || '尚未指定固定目录，导出成片时将自动提示选择。'}
            control={
              <>
                <TextInput
                  id="edit-save-fixed-dir"
                  size="sm"
                  aria-label="固定导出文件夹"
                  value={prefs().fixedDirectory}
                  onInput={(e) => update({ fixedDirectory: e.currentTarget.value })}
                  placeholder="例如 D:\Photos\Exports"
                />
                <Show when={desktop}>
                  <Button size="sm" variant="secondary" onClick={() => void pickFixedDir()}>
                    浏览…
                  </Button>
                </Show>
              </>
            }
          />
        </Show>
        <ListRow
          data-setting-id="edit-save-ask"
          title="导出成片前每次询问"
          description="开启时点击「导出成片」会打开导出弹窗并预填默认目录；关闭后将按上次导出预设直接静默出片，绝不覆盖原片。"
          control={
            <Switch
              label="导出成片前每次询问"
              checked={prefs().askBeforeSave}
              onChange={(value) => update({ askBeforeSave: value })}
            />
          }
        />
      </Group>
    </>
  );
}

function isEditableElement(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  if (el.isContentEditable) return true;
  const tag = el.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

function prefersReducedMotion(): boolean {
  if (document.documentElement.getAttribute('data-motion') === 'reduced') return true;
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Settings holds only app-wide preferences and this machine's resources.
 *  Everything owned by a location, library, card or preset is edited where it lives. */
export default function Settings(props: {
  system?: Record<string, unknown>;
  onNavigate?: (section: WorkspaceSection) => void;
}) {
  const [current, setCurrent] = createSignal<SettingsSectionId>(resolveSettingsHash(location.hash));
  const [query, setQuery] = createSignal('');
  const [showAllShortcuts, setShowAllShortcuts] = createSignal(false);
  const [rovingId, setRovingId] = createSignal<SettingsSectionId>(current());
  const hasPendingUpdate = useHasPendingUpdate();

  let stageRef: HTMLDivElement | undefined;
  let searchInputRef: HTMLInputElement | undefined;
  let resultsContainerRef: HTMLDivElement | undefined;
  const navRefs = new Map<SettingsSectionId, HTMLButtonElement>();
  let highlightTimer: ReturnType<typeof setTimeout> | undefined;
  let highlightedEl: HTMLElement | null = null;
  let pendingFocusFrame: number | undefined;
  let pendingObserver: MutationObserver | undefined;
  let pendingObserverTimer: ReturnType<typeof setTimeout> | undefined;

  const isSearching = createMemo(() => query().trim().length > 0);
  const searchResult = createMemo(() =>
    searchSettings(query(), {
      desktop,
      maxShortcuts: showAllShortcuts() ? Infinity : 6,
    }),
  );
  const activeMeta = createMemo(() => SETTINGS_SECTION_MAP[current()]);

  function updateQuery(next: string) {
    setQuery(next);
    setShowAllShortcuts(false);
    if (next.trim().length > 0 && stageRef) {
      stageRef.scrollTop = 0;
    }
  }

  function clearHighlight() {
    if (highlightTimer) {
      clearTimeout(highlightTimer);
      highlightTimer = undefined;
    }
    if (pendingFocusFrame) {
      cancelAnimationFrame(pendingFocusFrame);
      pendingFocusFrame = undefined;
    }
    if (pendingObserver) {
      pendingObserver.disconnect();
      pendingObserver = undefined;
    }
    if (pendingObserverTimer) {
      clearTimeout(pendingObserverTimer);
      pendingObserverTimer = undefined;
    }
    if (highlightedEl) {
      highlightedEl.classList.remove('settings-row-target');
      highlightedEl.removeAttribute('data-highlighted');
      highlightedEl = null;
    }
  }

  function scrollNavItemIntoView(id: SettingsSectionId) {
    const btn = navRefs.get(id);
    if (!btn) return;
    if (typeof matchMedia === 'function' && matchMedia('(max-width: 859px)').matches) {
      btn.scrollIntoView({ inline: 'nearest', block: 'nearest' });
    }
  }

  function choose(id: SettingsSectionId, options?: { keepScroll?: boolean }) {
    clearHighlight();
    updateQuery('');
    setCurrent(id);
    setRovingId(id);
    history.replaceState(null, '', `#${id}`);
    if (!options?.keepScroll && stageRef) {
      stageRef.scrollTop = 0;
    }
    scrollNavItemIntoView(id);
  }

  function applySettingHighlight(target: HTMLElement) {
    target.scrollIntoView({
      block: target.classList.contains('nl-group') ? 'start' : 'center',
      behavior: prefersReducedMotion() ? 'auto' : 'smooth',
    });
    target.classList.add('settings-row-target');
    target.setAttribute('data-highlighted', 'true');
    highlightedEl = target;
    const focusable = target.querySelector<HTMLElement>(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex="0"]',
    );
    if (focusable) {
      focusable.focus({ preventScroll: true });
    } else {
      if (!target.hasAttribute('tabindex')) target.setAttribute('tabindex', '-1');
      target.focus({ preventScroll: true });
    }
    highlightTimer = setTimeout(() => {
      target.classList.remove('settings-row-target');
      target.removeAttribute('data-highlighted');
      if (highlightedEl === target) highlightedEl = null;
    }, 1600);
  }

  function findSettingTarget(settingId: string): HTMLElement | null {
    return stageRef?.querySelector<HTMLElement>(`[data-setting-id="${CSS.escape(settingId)}"]`) ?? null;
  }

  function focusAndHighlightSetting(settingId: string, fallbackSettingId?: string) {
    const primary = findSettingTarget(settingId);
    if (primary) {
      applySettingHighlight(primary);
      return;
    }

    // For synchronous sections where a conditional row isn't rendered, immediately fall back
    // if the fallback target is already mounted and no async section is pending.
    const isAsyncSection = current() === 'settings-cache' || current() === 'settings-ai';
    if (!isAsyncSection && fallbackSettingId) {
      const fb = findSettingTarget(fallbackSettingId);
      if (fb) {
        applySettingHighlight(fb);
        return;
      }
    }

    if (!stageRef) return;
    const resolveFallbackOrReset = () => {
      if (pendingObserver) {
        pendingObserver.disconnect();
        pendingObserver = undefined;
      }
      if (pendingObserverTimer) {
        clearTimeout(pendingObserverTimer);
        pendingObserverTimer = undefined;
      }
      const fallbackEl = fallbackSettingId ? findSettingTarget(fallbackSettingId) : null;
      if (fallbackEl) {
        applySettingHighlight(fallbackEl);
      } else if (stageRef) {
        stageRef.scrollTop = 0;
      }
    };

    pendingObserver = new MutationObserver(() => {
      const hit = findSettingTarget(settingId);
      if (hit) {
        if (pendingObserver) {
          pendingObserver.disconnect();
          pendingObserver = undefined;
        }
        if (pendingObserverTimer) {
          clearTimeout(pendingObserverTimer);
          pendingObserverTimer = undefined;
        }
        applySettingHighlight(hit);
      }
    });
    pendingObserver.observe(stageRef, { childList: true, subtree: true });
    pendingObserverTimer = setTimeout(resolveFallbackOrReset, isAsyncSection ? 1200 : 120);
  }

  function jumpToSetting(
    sectionId: SettingsSectionId,
    settingId?: string,
    fallbackSettingId?: string,
  ) {
    choose(sectionId, { keepScroll: Boolean(settingId) });
    if (!settingId) return;
    pendingFocusFrame = requestAnimationFrame(() =>
      focusAndHighlightSetting(settingId, fallbackSettingId),
    );
  }

  function clearSearch(refocus = true) {
    updateQuery('');
    if (refocus) searchInputRef?.focus();
  }

  function handleNavKeyDown(event: KeyboardEvent, currentId: SettingsSectionId) {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const isNarrow =
      typeof matchMedia === 'function' && matchMedia('(max-width: 859px)').matches;
    const nextKey = event.key === 'ArrowDown' || (isNarrow && event.key === 'ArrowRight');
    const prevKey = event.key === 'ArrowUp' || (isNarrow && event.key === 'ArrowLeft');
    if (!nextKey && !prevKey && event.key !== 'Home' && event.key !== 'End') return;
    event.preventDefault();
    const idx = SETTINGS_SECTIONS.findIndex((s) => s.id === currentId);
    if (idx < 0) return;
    let targetIdx = idx;
    if (nextKey) targetIdx = (idx + 1) % SETTINGS_SECTIONS.length;
    else if (prevKey) targetIdx = (idx - 1 + SETTINGS_SECTIONS.length) % SETTINGS_SECTIONS.length;
    else if (event.key === 'Home') targetIdx = 0;
    else if (event.key === 'End') targetIdx = SETTINGS_SECTIONS.length - 1;
    const nextId = SETTINGS_SECTIONS[targetIdx].id;
    setRovingId(nextId);
    navRefs.get(nextId)?.focus();
    scrollNavItemIntoView(nextId);
  }

  function handleSearchInputKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === 'Escape') {
      event.stopPropagation();
      if (query().length > 0) {
        event.preventDefault();
        updateQuery('');
      } else {
        searchInputRef?.blur();
      }
      return;
    }
    if (event.key === 'Enter' && isSearching()) {
      const firstEntry = searchResult().groups[0]?.items[0];
      if (firstEntry) {
        event.preventDefault();
        jumpToSetting(firstEntry.sectionId, firstEntry.settingId, firstEntry.fallbackSettingId);
      }
      return;
    }
    if (event.key === 'ArrowDown' && isSearching()) {
      const firstResult = resultsContainerRef?.querySelector<HTMLButtonElement>('.nl-row--nav');
      if (firstResult) {
        event.preventDefault();
        firstResult.focus();
      }
    }
  }

  function handleResultsKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      clearSearch(true);
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const buttons = Array.from(
      resultsContainerRef?.querySelectorAll<HTMLButtonElement>('.nl-row--nav') ?? [],
    );
    if (buttons.length === 0) return;
    const currentIdx = buttons.findIndex((btn) => btn === document.activeElement);
    if (currentIdx < 0) return;
    event.preventDefault();
    if (event.key === 'ArrowDown') {
      const next = buttons[currentIdx + 1];
      if (next) next.focus();
    } else if (currentIdx === 0) {
      searchInputRef?.focus();
    } else {
      buttons[currentIdx - 1].focus();
    }
  }

  onMount(() => {
    const syncHash = () => {
      const next = resolveSettingsHash(location.hash);
      clearHighlight();
      updateQuery('');
      setCurrent(next);
      setRovingId(next);
      if (stageRef) stageRef.scrollTop = 0;
      scrollNavItemIntoView(next);
    };
    const handleWindowKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      if (
        (event.ctrlKey || event.metaKey) &&
        !event.shiftKey &&
        !event.altKey &&
        event.key.toLowerCase() === 'f'
      ) {
        event.preventDefault();
        searchInputRef?.focus();
        searchInputRef?.select();
        return;
      }
      if (
        event.key === '/' &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        !isEditableElement(event.target)
      ) {
        event.preventDefault();
        searchInputRef?.focus();
      }
    };
    window.addEventListener('hashchange', syncHash);
    window.addEventListener('keydown', handleWindowKeyDown);
    onCleanup(() => {
      window.removeEventListener('hashchange', syncHash);
      window.removeEventListener('keydown', handleWindowKeyDown);
      clearHighlight();
    });
  });

  return (
    <section class="settings-workspace" aria-label="设置工作区">
      <aside class="settings-nav">
        <div class="settings-nav-top">
          <h2 class="settings-nav-title">设置</h2>
          <div class="settings-search">
            <span class="settings-search-icon" aria-hidden="true">
              <Icon name="search" size={14} />
            </span>
            <input
              ref={searchInputRef}
              type="search"
              class="settings-search-input"
              aria-label="搜索设置"
              placeholder="搜索设置…"
              value={query()}
              onInput={(e) => updateQuery(e.currentTarget.value)}
              onKeyDown={handleSearchInputKeyDown}
            />
            <Show when={query().length > 0}>
              <button
                type="button"
                class="settings-search-clear"
                aria-label="清除搜索"
                onClick={() => clearSearch(true)}
              >
                <Icon name="x" size={13} />
              </button>
            </Show>
          </div>
        </div>

        <nav class="settings-nav-scroll" aria-label="设置导航">
          <For each={SETTINGS_NAV_GROUPS}>
            {(group) => {
              const headingId = `settings-nav-group-${group.id}`;
              return (
                <div class="settings-nav-section" role="group" aria-labelledby={headingId}>
                  <span id={headingId} class="settings-nav-heading">
                    {group.label}
                  </span>
                  <For each={group.items}>
                    {(item) => {
                      const active = () => !isSearching() && current() === item.id;
                      const matchCount = () =>
                        isSearching() ? (searchResult().sectionCounts[item.id] ?? 0) : null;
                      const showUpdateDot = () =>
                        item.id === 'settings-about' && hasPendingUpdate() && !isSearching();
                      return (
                        <button
                          ref={(el) => navRefs.set(item.id, el)}
                          type="button"
                          class="settings-nav-item"
                          classList={{
                            'settings-nav-item--dim': isSearching() && matchCount() === 0,
                          }}
                          aria-current={active() ? 'page' : undefined}
                          tabIndex={rovingId() === item.id ? 0 : -1}
                          onFocus={() => setRovingId(item.id)}
                          onClick={() => choose(item.id)}
                          onKeyDown={(e) => handleNavKeyDown(e, item.id)}
                        >
                          <span class="settings-nav-item-icon" aria-hidden="true">
                            <Icon name={item.icon} size={16} />
                          </span>
                          <span class="settings-nav-item-label">{item.label}</span>
                          <Show when={matchCount() !== null && matchCount()! > 0}>
                            <span class="settings-nav-count" aria-hidden="true">
                              {matchCount()}
                            </span>
                            <span class="visually-hidden">，{matchCount()} 项匹配</span>
                          </Show>
                          <Show when={showUpdateDot()}>
                            <span class="settings-nav-badge" aria-hidden="true" />
                            <span class="visually-hidden">，有新版本可用</span>
                          </Show>
                        </button>
                      );
                    }}
                  </For>
                </div>
              );
            }}
          </For>
        </nav>
      </aside>

      <div class="settings-stage" ref={stageRef}>
        <div
          class="settings-sheet"
          role="region"
          aria-label={isSearching() ? '设置搜索结果' : activeMeta().title}
        >
          <Show
            when={!isSearching()}
            fallback={
              <div
                ref={resultsContainerRef}
                class="settings-group"
                onKeyDown={handleResultsKeyDown}
              >
                <header class="settings-sheet-head">
                  <h1 class="settings-sheet-title">搜索结果</h1>
                  <p class="settings-sheet-subtitle" role="status" aria-live="polite">
                    找到 {searchResult().totalMatches} 项与「{searchResult().query}」相关的设置
                  </p>
                </header>

                <Show
                  when={searchResult().totalMatches > 0}
                  fallback={
                    <div class="settings-search-empty">
                      <p class="settings-search-empty-title">没有匹配的设置项</p>
                      <p class="settings-search-empty-hint">
                        试试搜索「主题」「排序」「XMP」「缓存」「ONNX」「快捷键」或「更新」。
                      </p>
                      <Button size="sm" variant="secondary" onClick={() => clearSearch(true)}>
                        清除搜索
                      </Button>
                    </div>
                  }
                >
                  <For each={searchResult().groups}>
                    {(group) => (
                      <Group title={group.sectionLabel}>
                        <For each={group.items}>
                          {(entry) => (
                            <ListRow
                              nav
                              title={entry.title}
                              description={
                                entry.summary
                                  ? `${entry.groupTitle} · ${entry.summary}`
                                  : entry.groupTitle
                              }
                              control={
                                entry.shortcut ? <Kbd>{entry.shortcut}</Kbd> : undefined
                              }
                              onClick={() =>
                                jumpToSetting(
                                  entry.sectionId,
                                  entry.settingId,
                                  entry.fallbackSettingId,
                                )
                              }
                            />
                          )}
                        </For>
                        <Show when={group.overflowCount > 0}>
                          <ListRow
                            nav
                            class="settings-search-overflow"
                            title={`展开全部 ${group.totalInSection} 项快捷键匹配`}
                            onClick={() => setShowAllShortcuts(true)}
                          />
                        </Show>
                      </Group>
                    )}
                  </For>
                </Show>
              </div>
            }
          >
            <header class="settings-sheet-head">
              <h1 class="settings-sheet-title">{activeMeta().title}</h1>
              <p class="settings-sheet-subtitle">{activeMeta().subtitle}</p>
            </header>

            <Show when={current() === 'settings-appearance'}>
              <div id="settings-appearance" class="settings-group">
                <Group title="主题与动效">
                  <ListRow
                    data-setting-id="appearance-theme"
                    title="外观主题"
                    labelFor="appearance-theme"
                    description={themeNotice() || '选择深色、浅色或自动跟随系统主题色。'}
                    control={
                      <Select
                        id="appearance-theme"
                        size="sm"
                        value={themePreference()}
                        onChange={(value) => setThemePreference(value as ThemePreference)}
                        options={[
                          { value: 'dark', label: '深色' },
                          { value: 'light', label: '浅色' },
                          { value: 'system', label: '跟随系统' },
                        ]}
                      />
                    }
                  />
                  <ListRow
                    data-setting-id="appearance-motion"
                    title="界面动效"
                    labelFor="appearance-motion"
                    description="完整包含弹簧回弹与照片放大转场；标准只保留淡入与滑动；减少则全部即时切换。动效只作用于少量元素，不影响网格滚动。"
                    control={
                      <Select
                        id="appearance-motion"
                        size="sm"
                        value={motionPreference()}
                        onChange={(value) => setMotionPreference(value as MotionPreference)}
                        options={[
                          { value: 'system', label: '跟随系统' },
                          { value: 'full', label: '完整' },
                          { value: 'standard', label: '标准' },
                          { value: 'reduced', label: '减少' },
                        ]}
                      />
                    }
                  />
                </Group>
              </div>
            </Show>

            <Show when={current() === 'settings-browsing'}>
              <div id="settings-browsing" class="settings-group">
                <BrowsingSettings />
              </div>
            </Show>

            <Show when={current() === 'settings-edit'}>
              <div
                id="settings-edit"
                class="settings-group"
                data-testid="settings-edit-section"
              >
                <EditAndExportSettings />
              </div>
            </Show>

            <Show when={current() === 'settings-cache'}>
              <div id="settings-cache" class="settings-group">
                <CacheSettings />
              </div>
            </Show>

            <Show when={current() === 'settings-ai'}>
              <AiWorkspaceSection />
            </Show>

            <Show when={current() === 'settings-shortcuts'}>
              <div id="settings-shortcuts" class="settings-group">
                <For each={SHORTCUT_GROUPS}>
                  {(group, idx) => (
                    <Group
                      title={group.title}
                      plain
                      data-setting-id={`shortcuts-group-${idx()}`}
                    >
                      <DataTable
                        label={group.title}
                        columns={[
                          { key: 'what', label: '操作', render: (row: [string, string]) => row[0] },
                          {
                            key: 'keys',
                            label: '按键',
                            align: 'end',
                            render: (row: [string, string]) => <Kbd>{row[1]}</Kbd>,
                          },
                        ]}
                        rows={group.rows}
                      />
                    </Group>
                  )}
                </For>
              </div>
            </Show>

            <Show when={current() === 'settings-about'}>
              <div id="settings-about" class="settings-group">
                <AboutPanel system={props.system} />
              </div>
            </Show>
          </Show>
        </div>
      </div>
    </section>
  );
}
