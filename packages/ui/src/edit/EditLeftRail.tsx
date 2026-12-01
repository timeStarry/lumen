import { For, Show, createEffect, createMemo, createSignal, on } from 'solid-js';
import { execute } from '../api';
import Icon from '../Icon';
import { errorMessage, type Asset } from '../model';
import { decodedThumbnail, type PhotoViewportState } from '../PhotoView';
import { previewCrossOrigin, previewUrl } from '../preview-url';
import { Button, IconButton, TextInput } from '../ui';
import {
  DEFAULT_SYNC_SECTIONS,
  applySections,
  extractSections,
  normalizeRecipe,
  type EditHistoryEntry,
  type EditPreset,
  type EditRecipe,
  type EditSnapshot,
} from './recipe';
import './EditLeftRail.css';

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
  onApplyRecipe: (next: EditRecipe, opts?: { commit?: boolean; label?: string; detail?: string }) => void;
  onEnsureSaved?: () => Promise<void>;
  onNotify?: (msg: string) => void;
  onError?: (msg: string) => void;
  onCollapse: () => void;
}) {
  const [historyOpen, setHistoryOpen] = createSignal(true);
  const [presetsOpen, setPresetsOpen] = createSignal(false);
  const [snapshotsOpen, setSnapshotsOpen] = createSignal(false);
  const [thumbSrc, setThumbSrc] = createSignal<string>('');
  const [presets, setPresets] = createSignal<EditPreset[]>([]);
  const [snapshots, setSnapshots] = createSignal<EditSnapshot[]>([]);
  const [newPresetName, setNewPresetName] = createSignal('');
  const [newSnapshotName, setNewSnapshotName] = createSignal('');
  let navFrame!: HTMLDivElement;
  let historyListEl!: HTMLDivElement;

  createEffect(
    on(
      () => [props.asset.id, props.asset.preview_revision] as const,
      ([assetId, rev]) => {
        const cached = decodedThumbnail({ id: assetId, preview_revision: rev });
        if (cached) setThumbSrc(cached);
        let alive = true;
        void Promise.resolve(previewUrl({ id: assetId, preview_revision: rev }, 't512')).then(
          (url) => {
            if (alive) setThumbSrc(url);
          },
          () => undefined,
        );
        if (snapshotsOpen()) void loadSnapshots();
        return () => {
          alive = false;
        };
      },
    ),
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
      const updated = await execute<Asset>('edit.snapshot.restore', { id: snap.id });
      props.onApplyRecipe(normalizeRecipe(updated.edit, updated.crop), {
        commit: true,
        label: `恢复快照`,
        detail: snap.name,
      });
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
          title={props.viewport?.pannable ? '拖动红框平移主画面' : '放大画面后可在此处快速平移'}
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
                <Show when={presets().length > 0} fallback={<p class="edit-left-empty">暂无已保存预设</p>}>
                  <For each={presets()}>
                    {(preset) => (
                      <div class="edit-left-item-row">
                        <button
                          type="button"
                          class="edit-left-item-main"
                          onClick={() => {
                            props.onApplyRecipe(
                              applySections(props.recipe, preset.recipe, preset.sections),
                              { commit: true, label: '应用预设', detail: preset.name },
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
