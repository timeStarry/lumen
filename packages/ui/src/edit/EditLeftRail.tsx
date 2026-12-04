import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from 'solid-js';
import { execute } from '../api';
import Icon from '../Icon';
import { errorMessage, type Asset } from '../model';
import { decodedThumbnail, type PhotoViewportState } from '../PhotoView';
import { previewCrossOrigin, previewUrl } from '../preview-url';
import { Button, Checkbox, IconButton, TextInput } from '../ui';
import {
  DEFAULT_SYNC_SECTIONS,
  EDIT_SECTION_LABELS,
  RECIPE_CLIPBOARD_EVENT,
  activeRecipeSections,
  applySections,
  clearRecipeClipboard,
  extractSections,
  isIdentityRecipe,
  normalizeRecipe,
  readRecipeClipboard,
  writeRecipeClipboard,
  type EditHistoryEntry,
  type EditPreset,
  type EditRecipe,
  type EditSection,
  type EditSnapshot,
  type RecipeClipboardPayload,
} from './recipe';
import './EditLeftRail.css';

interface BuiltinPreset {
  id: string;
  name: string;
  sections: EditSection[];
  recipe: EditRecipe;
}

const BUILTIN_PRESETS: BuiltinPreset[] = [
  {
    id: 'builtin-soft-film',
    name: '柔和胶片',
    sections: ['tone', 'curve', 'color'],
    recipe: normalizeRecipe({
      tone: { exposure: 0.1, contrast: -8, highlights: -18, shadows: 14, whites: -6, blacks: 8 },
      curve: { rgb: [[0, 0.04], [0.25, 0.24], [0.75, 0.77], [1, 0.96]], red: [], green: [], blue: [] },
      color: { vibrance: 8, saturation: -8 },
    }),
  },
  {
    id: 'builtin-clean-daylight',
    name: '通透日光',
    sections: ['tone', 'curve', 'color'],
    recipe: normalizeRecipe({
      tone: { exposure: 0.2, contrast: 10, highlights: -20, shadows: 18, whites: 12, blacks: -6 },
      color: { vibrance: 14, saturation: 2 },
    }),
  },
  {
    id: 'builtin-doc-muted',
    name: '低饱和纪实',
    sections: ['tone', 'curve', 'color'],
    recipe: normalizeRecipe({
      tone: { exposure: 0, contrast: 14, highlights: -14, shadows: 10, whites: 6, blacks: -8 },
      curve: { rgb: [[0, 0.02], [0.25, 0.22], [0.75, 0.78], [1, 0.98]], red: [], green: [], blue: [] },
      color: { vibrance: -10, saturation: -24 },
    }),
  },
  {
    id: 'builtin-warm-dusk',
    name: '暖调黄昏',
    sections: ['wb', 'tone', 'curve', 'color'],
    recipe: normalizeRecipe({
      wb: { mode: 'custom', temp: 6350, tint: 6 },
      tone: { exposure: 0.05, contrast: 8, highlights: -24, shadows: 16, whites: 4, blacks: -4 },
      color: { vibrance: 16, saturation: 4 },
    }),
  },
  {
    id: 'builtin-classic-bw',
    name: '经典黑白',
    sections: ['tone', 'curve', 'color'],
    recipe: normalizeRecipe({
      tone: { exposure: 0.05, contrast: 24, highlights: -12, shadows: 8, whites: 16, blacks: -14 },
      curve: { rgb: [[0, 0], [0.25, 0.2], [0.75, 0.81], [1, 1]], red: [], green: [], blue: [] },
      color: { vibrance: 0, saturation: -100 },
    }),
  },
];

function formatStepTime(ts: number): string {
  return new Date(ts).toLocaleTimeString('zh-CN', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
}

export default function EditLeftRail(props: {
  asset: Asset;
  recipe: EditRecipe;
  viewport: PhotoViewportState | null;
  history: EditHistoryEntry[];
  historyIndex: number;
  onJumpHistory: (index: number) => void;
  onFitZoom: () => void;
  onSetActualScale: (scale: number) => void;
  onNavigateCenter: (nx: number, ny: number) => void;
  onApplyRecipe: (
    next: EditRecipe,
    opts?: { commit?: boolean; label?: string; detail?: string; autoMeta?: null },
  ) => void;
  onSnapshotRestored?: (updated: Asset, name: string) => void;
  onEnsureSaved?: () => Promise<void>;
  onNotify?: (msg: string) => void;
  onError?: (msg: string) => void;
  onCollapse: () => void;
}) {
  const [historyOpen, setHistoryOpen] = createSignal(true);
  const [clipboardOpen, setClipboardOpen] = createSignal(true);
  const [clipboardSelective, setClipboardSelective] = createSignal(false);
  const [clipboard, setClipboard] = createSignal<RecipeClipboardPayload | null>(
    readRecipeClipboard(),
  );
  const [pasteSections, setPasteSections] = createSignal<EditSection[]>([...DEFAULT_SYNC_SECTIONS]);
  const [presetsOpen, setPresetsOpen] = createSignal(false);
  const [snapshotsOpen, setSnapshotsOpen] = createSignal(false);
  const [thumbSrc, setThumbSrc] = createSignal<string>('');
  const [presets, setPresets] = createSignal<EditPreset[]>([]);
  const [snapshots, setSnapshots] = createSignal<EditSnapshot[]>([]);
  const [newPresetName, setNewPresetName] = createSignal('');
  const [newSnapshotName, setNewSnapshotName] = createSignal('');
  let navFrame!: HTMLDivElement;
  let historyListEl!: HTMLDivElement;

  onMount(() => {
    const syncClip = () => setClipboard(readRecipeClipboard());
    window.addEventListener(RECIPE_CLIPBOARD_EVENT, syncClip);
    window.addEventListener('storage', syncClip);
    onCleanup(() => {
      window.removeEventListener(RECIPE_CLIPBOARD_EVENT, syncClip);
      window.removeEventListener('storage', syncClip);
    });
  });

  const copiedSummary = createMemo(() => {
    const clip = clipboard();
    if (!clip) return [];
    const secs = clip.sections.filter((s) => s !== 'super_res');
    return secs.map((s) => EDIT_SECTION_LABELS[s] || s);
  });

  const copyableSections = createMemo(() =>
    activeRecipeSections(props.recipe).filter((s) => s !== 'super_res'),
  );
  const canCopy = createMemo(() => copyableSections().length > 0);

  function copyCurrentRecipe() {
    const active = copyableSections();
    if (!active.length) {
      props.onNotify?.('当前仅启用了超分辨率放大，暂无其他可复制的调色参数');
      return;
    }
    const payload: RecipeClipboardPayload = {
      recipe: props.recipe,
      sections: active,
      sourceFilename: props.asset.filename,
    };
    writeRecipeClipboard(payload);
    setClipboard(payload);
    setPasteSections([...active]);
    props.onNotify?.(`已复制「${props.asset.filename}」的调色参数`);
  }

  function pasteSavedRecipe() {
    const clip = clipboard();
    if (!clip) return;
    const secs = (clipboardSelective() ? pasteSections() : clip.sections).filter(
      (s) => s !== 'super_res',
    );
    if (!secs.length) {
      props.onNotify?.('未选择可粘贴的调色模块');
      return;
    }
    const merged = applySections(props.recipe, clip.recipe, secs);
    props.onApplyRecipe(merged, {
      commit: true,
      label: '粘贴调色参数',
      detail: clip.sourceFilename || `${secs.length} 项`,
      autoMeta: null,
    });
    props.onNotify?.('已粘贴调色参数');
  }

  const assetId = createMemo(() => props.asset.id);
  const thumbKey = createMemo(() => `${props.asset.id}:${props.asset.source_revision ?? 0}`);

  createEffect(
    on(thumbKey, () => {
      const id = props.asset.id;
      const rev = props.asset.preview_revision;
      const srcRev = props.asset.source_revision;
      const cached = decodedThumbnail({ id, preview_revision: rev });
      if (cached) setThumbSrc(cached);
      let alive = true;
      void Promise.resolve(
        previewUrl({ id, preview_revision: rev, source_revision: srcRev }, 't512', true),
      ).then(
        (url) => {
          if (alive) setThumbSrc(url);
        },
        () => undefined,
      );
      onCleanup(() => {
        alive = false;
      });
    }),
  );

  createEffect(
    on(assetId, () => {
      if (snapshotsOpen()) void loadSnapshots();
    }),
  );

  createEffect(
    on(
      () => props.historyIndex,
      () => {
        queueMicrotask(() => {
          historyListEl
            ?.querySelector<HTMLElement>('.edit-history-row.is-current')
            ?.scrollIntoView({ block: 'nearest' });
        });
      },
    ),
  );

  const zoomMode = createMemo<'fit' | '1:1' | '2:1' | 'custom'>(() => {
    const vp = props.viewport;
    if (!vp) return 'fit';
    if (Math.abs(vp.zoom - 1) < 0.02) return 'fit';
    if (Math.abs(vp.actualScale - 1) < 0.04) return '1:1';
    if (Math.abs(vp.actualScale - 2) < 0.08) return '2:1';
    return 'custom';
  });

  function panFromPointer(event: PointerEvent) {
    if (!navFrame) return;
    const rect = navFrame.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const nx = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    const ny = Math.max(0, Math.min(1, (event.clientY - rect.top) / rect.height));
    props.onNavigateCenter(nx, ny);
  }

  function onNavPointerDown(event: PointerEvent) {
    if (event.button !== 0 || !props.viewport?.pannable) return;
    event.preventDefault();
    navFrame.setPointerCapture(event.pointerId);
    panFromPointer(event);
    const onMove = (e: PointerEvent) => panFromPointer(e);
    const onUp = () => {
      navFrame.removeEventListener('pointermove', onMove);
      navFrame.removeEventListener('pointerup', onUp);
      navFrame.removeEventListener('pointercancel', onUp);
    };
    navFrame.addEventListener('pointermove', onMove);
    navFrame.addEventListener('pointerup', onUp);
    navFrame.addEventListener('pointercancel', onUp);
  }

  async function loadPresets() {
    try {
      const list = await execute<EditPreset[]>('edit.preset.list', {});
      setPresets(list.map((p) => ({ ...p, recipe: normalizeRecipe(p.recipe) })));
    } catch {
      setPresets([]);
    }
  }

  async function loadSnapshots() {
    try {
      const list = await execute<EditSnapshot[]>('edit.snapshot.list', {
        asset_id: props.asset.id,
      });
      setSnapshots(list);
    } catch {
      setSnapshots([]);
    }
  }

  async function savePreset() {
    const name = newPresetName().trim();
    if (!name) return;
    try {
      await execute('edit.preset.save', {
        name,
        category: '自定义',
        recipe: extractSections(props.recipe, DEFAULT_SYNC_SECTIONS),
        sections: DEFAULT_SYNC_SECTIONS,
      });
      setNewPresetName('');
      await loadPresets();
      props.onNotify?.(`已保存预设「${name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `保存预设失败：${detail}` : '保存预设失败');
    }
  }

  async function deletePreset(id: string) {
    try {
      await execute('edit.preset.delete', { id });
      await loadPresets();
    } catch {
      /* ignore */
    }
  }

  async function createSnapshot() {
    const name =
      newSnapshotName().trim() ||
      `快照 ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
    try {
      await props.onEnsureSaved?.();
      await execute('edit.snapshot.create', {
        asset_id: props.asset.id,
        name,
        source: 'user',
      });
      setNewSnapshotName('');
      await loadSnapshots();
      props.onNotify?.(`已保存快照「${name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `保存快照失败：${detail}` : '保存快照失败');
    }
  }

  async function restoreSnapshot(snap: EditSnapshot) {
    try {
      // Flush any debounced edit before restoring so a stale 450ms timer cannot overwrite the snapshot.
      await props.onEnsureSaved?.();
      const updated = await execute<Asset>('edit.snapshot.restore', { id: snap.id });
      if (props.onSnapshotRestored) {
        props.onSnapshotRestored(updated, snap.name);
      } else {
        props.onApplyRecipe(normalizeRecipe(updated.edit, updated.crop), {
          commit: true,
          label: `恢复快照`,
          detail: snap.name,
        });
      }
      props.onNotify?.(`已恢复快照「${snap.name}」`);
    } catch (err) {
      const detail = errorMessage(err);
      (props.onError ?? props.onNotify)?.(detail ? `恢复快照失败：${detail}` : '恢复快照失败');
    }
  }

  async function deleteSnapshot(id: string) {
    try {
      await execute('edit.snapshot.delete', { id });
      await loadSnapshots();
    } catch {
      /* ignore */
    }
  }

  return (
    <aside class="edit-left-rail" aria-label="编辑导航与历史" data-testid="edit-left-rail">
      <header class="edit-left-header">
        <span class="edit-left-title">
          <Icon name="layout-sidebar" size={15} />
          <span>导航与历史</span>
        </span>
        <IconButton
          size="sm"
          icon="chevron-left"
          label="收起左侧导航栏"
          onClick={props.onCollapse}
        />
      </header>

      {/* Navigator Minimap + Quick Zoom Ratios */}
      <section class="edit-nav-card" aria-label="导航器">
        <div class="edit-nav-head">
          <span class="edit-nav-label">导航器</span>
          <div class="edit-nav-zooms" role="group" aria-label="缩放倍率">
            <button
              type="button"
              class="edit-nav-zoom-btn"
              classList={{ active: zoomMode() === 'fit' }}
              onClick={props.onFitZoom}
            >
              适合
            </button>
            <button
              type="button"
              class="edit-nav-zoom-btn"
              classList={{ active: zoomMode() === '1:1' }}
              onClick={() => props.onSetActualScale(1)}
            >
              1:1
            </button>
            <button
              type="button"
              class="edit-nav-zoom-btn"
              classList={{ active: zoomMode() === '2:1' }}
              onClick={() => props.onSetActualScale(2)}
            >
              2:1
            </button>
          </div>
        </div>
        <div
          ref={navFrame}
          class="edit-nav-preview"
          classList={{ 'is-pannable': Boolean(props.viewport?.pannable) }}
          onPointerDown={onNavPointerDown}
          title={props.viewport?.pannable ? '拖动视口框平移主画面' : '放大画面后可在此处快速平移'}
        >
          <Show when={thumbSrc()}>
            {(src) => (
              <img
                src={src()}
                crossOrigin={previewCrossOrigin(src())}
                alt={props.asset.filename}
                draggable={false}
              />
            )}
          </Show>
          <Show when={props.viewport?.pannable && props.viewport?.rect}>
            {(rect) => (
              <div
                class="edit-nav-viewport"
                style={{
                  left: `${rect().x * 100}%`,
                  top: `${rect().y * 100}%`,
                  width: `${rect().width * 100}%`,
                  height: `${rect().height * 100}%`,
                }}
              />
            )}
          </Show>
        </div>
      </section>

      <div class="edit-left-scroll">
        {/* Operation History Timeline */}
        <section class="edit-left-section" aria-label="操作历史记录">
          <button
            type="button"
            class="edit-left-section-head"
            aria-expanded={historyOpen()}
            onClick={() => setHistoryOpen((v) => !v)}
          >
            <Icon name={historyOpen() ? 'chevron-down' : 'chevron-right'} size={14} />
            <Icon name="history" size={14} />
            <span class="edit-left-section-title">历史记录</span>
            <span class="edit-left-count">{Math.max(0, props.history.length - 1)} 步</span>
          </button>
          <Show when={historyOpen()}>
            <div ref={historyListEl} class="edit-history-list" role="listbox" aria-label="编辑步骤">
              <For each={props.history}>
                {(entry, idx) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={idx() === props.historyIndex}
                    class="edit-history-row"
                    classList={{
                      'is-current': idx() === props.historyIndex,
                      'is-future': idx() > props.historyIndex,
                    }}
                    title={`${entry.label}${entry.detail ? `（${entry.detail}）` : ''} · ${formatStepTime(entry.timestamp)}`}
                    onClick={() => props.onJumpHistory(idx())}
                  >
                    <span class="edit-history-dot" aria-hidden="true" />
                    <span class="edit-history-label">{entry.label}</span>
                    <Show when={entry.detail}>
                      <span class="edit-history-detail">{entry.detail}</span>
                    </Show>
                  </button>
                )}
              </For>
            </div>
          </Show>
        </section>

        {/* Copy / Paste Recipe Clipboard */}
        <section class="edit-left-section" aria-label="参数复制与粘贴" data-testid="edit-clipboard-section">
          <button
            type="button"
            class="edit-left-section-head"
            aria-expanded={clipboardOpen()}
            onClick={() => setClipboardOpen((v) => !v)}
          >
            <Icon name={clipboardOpen() ? 'chevron-down' : 'chevron-right'} size={14} />
            <Icon name="clipboard" size={14} />
            <span class="edit-left-section-title">复制 / 粘贴</span>
            <Show when={clipboard()}>
              <span class="edit-left-count">{copiedSummary().length} 项</span>
            </Show>
          </button>
          <Show when={clipboardOpen()}>
            <div class="edit-left-section-body">
              <div class="edit-clip-actions">
                <Button
                  size="sm"
                  variant="secondary"
                  icon="copy"
                  disabled={!canCopy()}
                  title={canCopy() ? '复制当前照片的调色参数' : '当前尚未调整参数，无法复制'}
                  onClick={copyCurrentRecipe}
                >
                  复制
                </Button>
                <Button
                  size="sm"
                  variant="secondary"
                  icon="clipboard"
                  disabled={!clipboard() || (clipboardSelective() && !pasteSections().length)}
                  title={clipboard() ? '将已复制的调色参数应用到当前照片' : '尚未复制任何参数'}
                  onClick={pasteSavedRecipe}
                >
                  粘贴
                </Button>
              </div>
              <Show
                when={clipboard()}
                fallback={<p class="edit-left-empty">尚未复制参数</p>}
              >
                {(clip) => (
                  <div class="edit-clip-card">
                    <div class="edit-clip-meta">
                      <span class="edit-clip-source" title={clip().sourceFilename}>
                        来自 {clip().sourceFilename || '已复制配方'}
                      </span>
                      <button
                        type="button"
                        class="edit-left-item-del"
                        aria-label="清空已复制参数"
                        title="清空剪贴板"
                        onClick={() => {
                          clearRecipeClipboard();
                          setClipboard(null);
                          setClipboardSelective(false);
                        }}
                      >
                        <Icon name="close" size={12} />
                      </button>
                    </div>
                    <div class="edit-clip-tags">
                      <For each={copiedSummary()}>
                        {(tag) => <span class="edit-clip-tag">{tag}</span>}
                      </For>
                    </div>
                    <button
                      type="button"
                      class="edit-clip-toggle-select"
                      aria-expanded={clipboardSelective()}
                      onClick={() => setClipboardSelective((v) => !v)}
                    >
                      <span>{clipboardSelective() ? '收起模块勾选' : '选择粘贴模块…'}</span>
                      <Icon name={clipboardSelective() ? 'chevron-up' : 'chevron-down'} size={12} />
                    </button>
                    <Show when={clipboardSelective()}>
                      <div class="edit-clip-checks">
                        <For
                          each={(Object.keys(EDIT_SECTION_LABELS) as EditSection[]).filter(
                            (sec) => sec !== 'super_res',
                          )}
                        >
                          {(sec) => (
                            <Checkbox
                              checked={pasteSections().includes(sec)}
                              onChange={(checked) =>
                                setPasteSections((prev) =>
                                  checked
                                    ? [...new Set([...prev, sec])]
                                    : prev.filter((s) => s !== sec),
                                )
                              }
                            >
                              {EDIT_SECTION_LABELS[sec]}
                            </Checkbox>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                )}
              </Show>
            </div>
          </Show>
        </section>

        {/* Presets Accordion */}
        <section class="edit-left-section" aria-label="调色预设">
          <button
            type="button"
            class="edit-left-section-head"
            aria-expanded={presetsOpen()}
            onClick={() => {
              const next = !presetsOpen();
              setPresetsOpen(next);
              if (next) void loadPresets();
            }}
          >
            <Icon name={presetsOpen() ? 'chevron-down' : 'chevron-right'} size={14} />
            <Icon name="bookmarks" size={14} />
            <span class="edit-left-section-title">预设</span>
          </button>
          <Show when={presetsOpen()}>
            <div class="edit-left-section-body">
              <div class="edit-left-inline-form">
                <TextInput
                  size="sm"
                  wrapClass="edit-left-input"
                  placeholder="新预设名称…"
                  value={newPresetName()}
                  onInput={(e) => setNewPresetName(e.currentTarget.value)}
                  onKeyDown={(e) => e.key === 'Enter' && void savePreset()}
                />
                <Button size="sm" variant="secondary" onClick={() => void savePreset()}>
                  保存
                </Button>
              </div>
              <div class="edit-left-item-list">
                <div class="edit-left-group-label">内置预设</div>
                <For each={BUILTIN_PRESETS}>
                  {(preset) => (
                    <div class="edit-left-item-row">
                      <button
                        type="button"
                        class="edit-left-item-main"
                        onClick={() => {
                          props.onApplyRecipe(
                            applySections(props.recipe, preset.recipe, preset.sections),
                            { commit: true, label: '应用预设', detail: preset.name, autoMeta: null },
                          );
                          props.onNotify?.(`已应用预设「${preset.name}」`);
                        }}
                      >
                        {preset.name}
                      </button>
                    </div>
                  )}
                </For>
                <Show when={presets().length > 0}>
                  <div class="edit-left-group-label">我的预设</div>
                  <For each={presets()}>
                    {(preset) => (
                      <div class="edit-left-item-row">
                        <button
                          type="button"
                          class="edit-left-item-main"
                          onClick={() => {
                            props.onApplyRecipe(
                              applySections(props.recipe, preset.recipe, preset.sections),
                              { commit: true, label: '应用预设', detail: preset.name, autoMeta: null },
                            );
                            props.onNotify?.(`已应用预设「${preset.name}」`);
                          }}
                        >
                          {preset.name}
                        </button>
                        <button
                          type="button"
                          class="edit-left-item-del"
                          aria-label={`删除预设 ${preset.name}`}
                          onClick={() => void deletePreset(preset.id)}
                        >
                          <Icon name="close" size={12} />
                        </button>
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            </div>
          </Show>
        </section>

        {/* Snapshots Accordion */}
        <section class="edit-left-section" aria-label="编辑快照">
          <button
            type="button"
            class="edit-left-section-head"
            aria-expanded={snapshotsOpen()}
            onClick={() => {
              const next = !snapshotsOpen();
              setSnapshotsOpen(next);
              if (next) void loadSnapshots();
            }}
          >
            <Icon name={snapshotsOpen() ? 'chevron-down' : 'chevron-right'} size={14} />
            <Icon name="bookmark" size={14} />
            <span class="edit-left-section-title">快照</span>
          </button>
          <Show when={snapshotsOpen()}>
            <div class="edit-left-section-body">
              <div class="edit-left-inline-form">
                <TextInput
                  size="sm"
                  wrapClass="edit-left-input"
                  placeholder="快照名称…"
                  value={newSnapshotName()}
                  onInput={(e) => setNewSnapshotName(e.currentTarget.value)}
                  onKeyDown={(e) => e.key === 'Enter' && void createSnapshot()}
                />
                <Button size="sm" variant="secondary" onClick={() => void createSnapshot()}>
                  新建
                </Button>
              </div>
              <div class="edit-left-item-list">
                <Show when={snapshots().length > 0} fallback={<p class="edit-left-empty">暂无版本快照</p>}>
                  <For each={snapshots()}>
                    {(snap) => (
                      <div class="edit-left-item-row">
                        <button
                          type="button"
                          class="edit-left-item-main"
                          onClick={() => void restoreSnapshot(snap)}
                        >
                          {snap.name}
                        </button>
                        <button
                          type="button"
                          class="edit-left-item-del"
                          aria-label={`删除快照 ${snap.name}`}
                          onClick={() => void deleteSnapshot(snap.id)}
                        >
                          <Icon name="close" size={12} />
                        </button>
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            </div>
          </Show>
        </section>
      </div>
    </aside>
  );
}
