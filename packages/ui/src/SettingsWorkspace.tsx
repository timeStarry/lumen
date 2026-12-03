import { createSignal, For, onCleanup, onMount, Show } from 'solid-js';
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
import {
  Button,
  DataTable,
  Group,
  Kbd,
  ListRow,
  PageHeader,
  Segmented,
  Select,
  SinglePage,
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
import { AboutPanel } from './UpdatePanel';
import { SHORTCUT_GROUPS } from './keymap';
import type { WorkspaceSection } from './workspace';

function CullingSettings() {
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
    <Group title="浏览与选片">
      <ListRow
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
      <ListRow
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
      <Show when={desktop}>
        <ListRow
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
const SETTINGS_SECTIONS = [
  { id: 'settings-appearance', label: '外观与浏览' },
  { id: 'settings-edit', label: '编辑与导出' },
  { id: 'settings-cache', label: '缓存与离线' },
  { id: 'settings-ai', label: '智能与 AI' },
  { id: 'settings-shortcuts', label: '快捷键' },
  { id: 'settings-about', label: '关于' },
] as const;
const SETTINGS_HASH_ALIASES: Record<string, string> = {
  '#settings-general': 'settings-appearance',
  '#settings-export': 'settings-edit',
};
/** Settings holds only app-wide preferences and this machine's resources.
 *  Everything owned by a location, library, card or preset is edited where it lives. */
export default function Settings(props: {
  system?: Record<string, unknown>;
  onNavigate?: (section: WorkspaceSection) => void;
}) {
  const fromHash = () =>
    SETTINGS_HASH_ALIASES[location.hash] ??
    SETTINGS_SECTIONS.find((section) => location.hash === `#${section.id}`)?.id ??
    SETTINGS_SECTIONS[0].id;
  const [current, setCurrent] = createSignal<string>(fromHash());
  onMount(() => {
    const syncHash = () => setCurrent(fromHash());
    window.addEventListener('hashchange', syncHash);
    onCleanup(() => window.removeEventListener('hashchange', syncHash));
  });
  function choose(id: string) {
    setCurrent(id);
    history.replaceState(null, '', `#${id}`);
  }
  return (
    <section class="settings-workspace" aria-label="设置工作区">
      <PageHeader
        title="设置"
        center={(narrow) => (
          <Segmented
            size="sm"
            label="设置分组"
            compact={false}
            class={narrow ? 'settings-tabs--narrow' : undefined}
            value={current()}
            onChange={choose}
            options={SETTINGS_SECTIONS.map((section) => ({
              value: section.id,
              label: section.label,
            }))}
          />
        )}
      />
      <SinglePage class="settings-page">
        <Show when={current() === 'settings-appearance'}>
          <div id="settings-appearance" class="settings-group">
            <Group title="外观">
              <ListRow
                title="外观主题"
                labelFor="appearance-theme"
                description={themeNotice() || undefined}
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
            <CullingSettings />
          </div>
        </Show>
        <Show when={current() === 'settings-edit'}>
          <div id="settings-edit" class="settings-group" data-testid="settings-edit-section">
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
              {(group) => (
                <Group title={group.title} plain>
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
      </SinglePage>
    </section>
  );
}
