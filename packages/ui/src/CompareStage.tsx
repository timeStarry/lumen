import { For, Show, createEffect, createSignal, on } from 'solid-js';
import ClippingIcon from './ClippingIcon';
import ComparePane from './ComparePane';
import { IDENTITY_TRANSFORM, type CompareTransform } from './compare-sync';
import Icon from './Icon';
import type { Asset } from './model';
import './CompareStage.css';

export default function CompareStage(props: {
  ids: string[];
  assets: Record<string, Asset>;
  activeId?: string;
  count: 2 | 4;
  onCountChange: (count: 2 | 4) => void;
  syncLocked: boolean;
  onToggleSync: () => void;
  preferRaw: boolean;
  clippingEnabled: boolean;
  onToggleClipping: () => void;
  zoomToggle: number;
  onSelect: (id: string) => void;
  onExitCompare: () => void;
}) {
  const [shared, setShared] = createSignal<CompareTransform>(IDENTITY_TRANSFORM);
  const [perPane, setPerPane] = createSignal<Record<string, CompareTransform>>({});
  let computeFocusedActualZoom = () => 2;

  const activeTransform = () =>
    props.syncLocked
      ? shared()
      : (props.activeId && perPane()[props.activeId]) || IDENTITY_TRANSFORM;

  function applyTransform(paneId: string, next: CompareTransform) {
    if (props.syncLocked) setShared(next);
    else setPerPane((map) => ({ ...map, [paneId]: next }));
  }

  function resetAll() {
    setShared(IDENTITY_TRANSFORM);
    setPerPane({});
  }

  function setActualZoom() {
    const z = computeFocusedActualZoom();
    const next = { zoom: z, panX: 0, panY: 0 };
    if (props.syncLocked) setShared(next);
    else if (props.activeId) setPerPane((map) => ({ ...map, [props.activeId!]: next }));
  }

  function toggleActualZoom() {
    const z = computeFocusedActualZoom();
    const current = activeTransform();
    const next = current.zoom > 1.02 ? IDENTITY_TRANSFORM : { zoom: z, panX: 0, panY: 0 };
    if (props.syncLocked) setShared(next);
    else if (props.activeId) setPerPane((map) => ({ ...map, [props.activeId!]: next }));
  }

  const isFitZoom = () => activeTransform().zoom <= 1.02;
  const isActualZoom = () => {
    const z = computeFocusedActualZoom();
    return !isFitZoom() && Math.abs(activeTransform().zoom - z) < 0.08;
  };

  createEffect(
    on(
      () => props.zoomToggle,
      () => toggleActualZoom(),
      { defer: true },
    ),
  );

  return (
    <div class="compare-stage-wrap">
      <div
        class={`cull-compare count-${props.ids.length}`}
        role="listbox"
        aria-label="对比视图"
      >
        <For each={props.ids}>
          {(paneId) => (
            <Show
              when={props.assets[paneId]}
              fallback={<div class="compare-pane muted">正在读取…</div>}
            >
              {(item) => (
                <ComparePane
                  asset={item()}
                  focused={paneId === props.activeId}
                  preferRaw={props.preferRaw}
                  clippingEnabled={props.clippingEnabled}
                  transform={
                    props.syncLocked ? shared() : perPane()[paneId] || IDENTITY_TRANSFORM
                  }
                  onTransform={(next) => applyTransform(paneId, next)}
                  onRegisterActualZoom={(fn) => {
                    computeFocusedActualZoom = fn;
                  }}
                  onSelect={() => props.onSelect(paneId)}
                />
              )}
            </Show>
          )}
        </For>
      </div>
      <div class="compare-bar viewer-chrome" role="toolbar" aria-label="对比控制栏">
        <div class="zoom-seg" role="group" aria-label="对比张数">
          <button
            type="button"
            aria-pressed={props.count === 2}
            onClick={() => props.onCountChange(2)}
          >
            2 张
          </button>
          <button
            type="button"
            aria-pressed={props.count === 4}
            onClick={() => props.onCountChange(4)}
          >
            4 张
          </button>
        </div>
        <span class="divider" aria-hidden="true" />
        <button
          type="button"
          class="compare-bar-btn"
          aria-pressed={props.syncLocked}
          onClick={props.onToggleSync}
          data-tooltip={
            props.syncLocked
              ? '同步缩放 · 已锁定\n滚轮缩放与平移同步作用于全部窗格'
              : '同步缩放 · 未锁定\n点击锁定后全部窗格联动缩放与平移'
          }
          data-tip-side="top"
        >
          <Icon name="link" size={14} />
          同步缩放
        </button>
        <div class="zoom-seg" role="group" aria-label="缩放预设">
          <button
            type="button"
            class="zoom-seg-fit"
            aria-pressed={isFitZoom()}
            aria-label="适合窗口"
            data-tooltip={'适合窗口\n重置全部对比窗格至完整画面'}
            data-tip-side="top"
            onClick={resetAll}
          >
            适合
          </button>
          <button
            type="button"
            class="zoom-seg-actual"
            aria-pressed={isActualZoom()}
            aria-keyshortcuts="Z"
            aria-label="原生像素 1:1"
            data-tooltip={'原生像素 1:1 查焦\n按当前焦点照片 100% 像素缩放'}
            data-kbd="Z"
            data-tip-side="top"
            onClick={setActualZoom}
          >
            1:1
          </button>
        </div>
        <span class="divider" aria-hidden="true" />
        <button
          type="button"
          class="zoom-icon-toggle zoom-clip-toggle"
          aria-pressed={props.clippingEnabled}
          aria-keyshortcuts="J"
          aria-label={props.clippingEnabled ? '关闭高光与暗部溢出警告' : '开启高光与暗部溢出警告'}
          data-tooltip={
            props.clippingEnabled
              ? '溢出警告 · 已开启\n红色为高光过曝，蓝色为暗部死黑'
              : '溢出警告 · 已关闭\n开启后红显过曝高光，蓝显死黑暗部'
          }
          data-kbd="J"
          data-tip-side="top"
          onClick={props.onToggleClipping}
        >
          <ClippingIcon />
        </button>
        <button
          type="button"
          class="compare-bar-btn"
          aria-keyshortcuts="G"
          onClick={props.onExitCompare}
          data-tooltip="返回单张选片"
          data-kbd="G"
          data-tip-side="top"
          data-tip-align="end"
        >
          单张视图
        </button>
      </div>
    </div>
  );
}
