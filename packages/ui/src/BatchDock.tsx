import { For, Show, createSignal, onCleanup, onMount } from 'solid-js';
import Icon from './Icon';
import type { ColorLabel, Flag } from './model';
import { COLOR_LABEL_NAMES } from './undo';
import { Button, FloatingDock, IconButton } from './ui';
import './BatchDock.css';

const BATCH_COLORS: Array<Exclude<ColorLabel, 'none'>> = ['red', 'yellow', 'green', 'blue'];

/**
 * Floating glass batch-action dock shown when 2+ photos are selected.
 * Converges edit & export actions into compact upward menus so the dock stays a single
 * crisp row across 1280px+ desktop viewports without colliding with centered HUD pills.
 */
export default function BatchDock(props: {
  count: number;
  sharedRating?: number;
  canTrash: boolean;
  exportBusy?: boolean;
  trashBusy?: boolean;
  autoBusy?: boolean;
  onMark: (mark: { rating?: number; flag?: Flag; color_label?: ColorLabel }) => void;
  onAutoEdits?: () => void;
  onPasteEdits?: () => void;
  onResetEdits?: () => void;
  onCollect?: () => void;
  onRemoveFromCollection?: () => void;
  onExport: () => void;
  onExportPreset?: () => void;
  onTrash: () => void;
  onClear: () => void;
}) {
  const [hoverRating, setHoverRating] = createSignal(0);
  const [openMenu, setOpenMenu] = createSignal<'edit' | 'export' | null>(null);
  let dockRef: HTMLElement | undefined;

  onMount(() => {
    const onPointerDown = (e: PointerEvent) => {
      if (!openMenu()) return;
      if (dockRef && e.target instanceof Node && !dockRef.contains(e.target)) {
        setOpenMenu(null);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && openMenu()) {
        setOpenMenu(null);
      }
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    onCleanup(() => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    });
  });

  const hasEditActions = () => Boolean(props.onAutoEdits || props.onPasteEdits || props.onResetEdits);

  return (
    <Show when={props.count > 1}>
      <FloatingDock label="批量操作" class="library-batch batch-dock">
        <span
          ref={(el) => {
            dockRef = el.parentElement ?? el;
          }}
          style={{ display: 'none' }}
          aria-hidden="true"
        />
        <b class="batch-dock-count">已选 {props.count.toLocaleString()} 张</b>
        <span class="batch-dock-sep" aria-hidden="true" />
        <span
          class="library-batch-group batch-star-group"
          role="group"
          aria-label="批量评级"
          onMouseLeave={() => setHoverRating(0)}
        >
          <For each={[1, 2, 3, 4, 5]}>
            {(value) => (
              <button
                type="button"
                class="batch-star-btn"
                classList={{
                  filled: hoverRating()
                    ? value <= hoverRating()
                    : (props.sharedRating ?? 0) >= value,
                }}
                aria-label={`将所选照片评为 ${value} 星`}
                title={props.sharedRating === value ? `${value} 星（再次点击清除）` : `${value} 星`}
                onMouseEnter={() => setHoverRating(value)}
                onFocus={() => setHoverRating(value)}
                onBlur={() => setHoverRating(0)}
                onClick={() => props.onMark({ rating: props.sharedRating === value ? 0 : value })}
              >
                <Icon name="star" size={15} />
              </button>
            )}
          </For>
        </span>
        <span class="batch-dock-sep" aria-hidden="true" />
        <span class="library-batch-group" role="group" aria-label="批量旗标">
          <Button
            size="sm"
            variant="ghost"
            icon="flag-check"
            class="batch-compact-btn"
            onClick={() => props.onMark({ flag: 'pick' })}
          >
            留用
          </Button>
          <Button
            size="sm"
            variant="ghost"
            icon="flag-x"
            class="batch-compact-btn"
            onClick={() => props.onMark({ flag: 'reject' })}
          >
            淘汰
          </Button>
          <IconButton
            size="sm"
            icon="flag-off"
            label="清除旗标"
            onClick={() => props.onMark({ flag: 'none' })}
          />
        </span>
        <span class="batch-dock-sep" aria-hidden="true" />
        <span class="library-batch-group" role="group" aria-label="批量色标">
          <For each={BATCH_COLORS}>
            {(color) => (
              <button
                type="button"
                class="batch-color-btn"
                aria-label={`将所选照片设为${COLOR_LABEL_NAMES[color]}`}
                title={COLOR_LABEL_NAMES[color]}
                onClick={() => props.onMark({ color_label: color })}
              >
                <span class="batch-color-swatch" data-color={color} />
              </button>
            )}
          </For>
          <IconButton
            size="sm"
            icon="close"
            label="清除色标"
            onClick={() => props.onMark({ color_label: 'none' })}
          />
        </span>

        <Show when={hasEditActions()}>
          <span class="batch-dock-sep" aria-hidden="true" />
          <div class="batch-menu-anchor">
            <Button
              size="sm"
              variant="ghost"
              icon="wand"
              class="batch-compact-btn"
              busy={props.autoBusy}
              aria-haspopup="menu"
              aria-expanded={openMenu() === 'edit'}
              onClick={() => setOpenMenu((m) => (m === 'edit' ? null : 'edit'))}
            >
              调色
              <Icon name="chevron-down" size={12} />
            </Button>
            <Show when={openMenu() === 'edit'}>
              <div class="batch-popover-menu" role="menu" aria-label="批量调色操作">
                <Show when={props.onAutoEdits}>
                  <button
                    type="button"
                    role="menuitem"
                    class="batch-popover-item"
                    disabled={props.autoBusy}
                    onClick={() => {
                      setOpenMenu(null);
                      props.onAutoEdits!();
                    }}
                  >
                    <Icon name="wand" size={14} />
                    <span>一键优化</span>
                  </button>
                </Show>
                <Show when={props.onPasteEdits}>
                  <button
                    type="button"
                    role="menuitem"
                    class="batch-popover-item"
                    onClick={() => {
                      setOpenMenu(null);
                      props.onPasteEdits!();
                    }}
                  >
                    <Icon name="clipboard" size={14} />
                    <span>粘贴调色</span>
                  </button>
                </Show>
                <Show when={props.onResetEdits}>
                  <button
                    type="button"
                    role="menuitem"
                    class="batch-popover-item"
                    onClick={() => {
                      setOpenMenu(null);
                      props.onResetEdits!();
                    }}
                  >
                    <Icon name="restore" size={14} />
                    <span>重置编辑</span>
                  </button>
                </Show>
              </div>
            </Show>
          </div>
        </Show>

        <Show when={props.onCollect || props.onRemoveFromCollection}>
          <span class="batch-dock-sep" aria-hidden="true" />
          <Show when={props.onCollect}>
            <IconButton
              size="sm"
              icon="folder-plus"
              label="加入精选集…"
              onClick={() => props.onCollect!()}
            />
          </Show>
          <Show when={props.onRemoveFromCollection}>
            <Button
              size="sm"
              variant="ghost"
              class="batch-compact-btn"
              onClick={() => props.onRemoveFromCollection!()}
            >
              移出精选集
            </Button>
          </Show>
        </Show>

        <span class="batch-dock-sep" aria-hidden="true" />
        <span class="library-batch-group batch-action-tail">
          <div class="batch-menu-anchor">
            <Button
              size="sm"
              variant="secondary"
              icon="export"
              class="batch-compact-btn"
              disabled={props.exportBusy}
              aria-haspopup="menu"
              aria-expanded={openMenu() === 'export'}
              onClick={() => setOpenMenu((m) => (m === 'export' ? null : 'export'))}
            >
              导出
              <Icon name="chevron-down" size={12} />
            </Button>
            <Show when={openMenu() === 'export'}>
              <div class="batch-popover-menu align-end" role="menu" aria-label="批量导出选项">
                <Show when={props.onExportPreset}>
                  <button
                    type="button"
                    role="menuitem"
                    class="batch-popover-item"
                    disabled={props.exportBusy}
                    onClick={() => {
                      setOpenMenu(null);
                      props.onExportPreset!();
                    }}
                  >
                    <Icon name="export" size={14} />
                    <span>导出成片（JPEG）…</span>
                  </button>
                </Show>
                <button
                  type="button"
                  role="menuitem"
                  class="batch-popover-item"
                  disabled={props.exportBusy}
                  onClick={() => {
                    setOpenMenu(null);
                    props.onExport();
                  }}
                >
                  <Icon name="download" size={14} />
                  <span>导出原片…</span>
                </button>
              </div>
            </Show>
          </div>
          <Show when={props.canTrash}>
            <Button
              size="sm"
              variant="danger"
              class="batch-compact-btn"
              icon="trash"
              disabled={props.trashBusy}
              onClick={() => props.onTrash()}
            >
              删除
            </Button>
          </Show>
          <IconButton size="sm" icon="close" label="取消选择" onClick={() => props.onClear()} />
        </span>
      </FloatingDock>
    </Show>
  );
}
