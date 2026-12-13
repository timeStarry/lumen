import { For, Show } from 'solid-js';
import { describePairBadge, type Asset } from './model';
import type { PreviewTier } from './preview-url';
import { hasNonCropEdits } from './edit/recipe';
import { createThumbnailLoader } from './library/thumbnail-loader';
import Icon from './Icon';

function flagLabel(flag?: Asset['flag']) {
  return flag === 'pick' ? '，留用' : flag === 'reject' ? '，淘汰' : '';
}
function colorLabelText(color?: Asset['color_label']) {
  if (!color || color === 'none') return '';
  const map: Record<string, string> = {
    red: '，红色标',
    yellow: '，黄色标',
    green: '，绿色标',
    blue: '，蓝色标',
  };
  return map[color] || '';
}

export function Thumbnail(props: {
  asset: Asset;
  tier: PreviewTier;
  selected?: boolean;
  /** The photo that keyboard actions and the detail panel follow. */
  focused?: boolean;
  /** Grid roving focus: only one thumbnail is in the Tab order. Omitted means tabbable. */
  tabbable?: boolean;
  onKeyboardFocus?: () => void;
  compact?: boolean;
  /** Fills a justified-grid tile; name and stars show on hover instead of below. */
  tile?: boolean;
  cachedOnly?: boolean;
  onSelect: (event: MouseEvent) => void;
  onOpen: () => void;
  /** Right-click, Shift+F10 or the Menu key; receives the anchor point. */
  onMenu?: (point: { x: number; y: number }) => void;
}) {
  let element!: HTMLButtonElement;
  const { layers, shown, previewLoading, failedPreview } = createThumbnailLoader(
    props,
    () => element,
  );
  return (
    <button
      ref={element}
      class={`thumbnail ${props.selected ? 'selected' : ''} ${props.focused ? 'focused' : ''} ${props.compact ? 'compact' : ''} ${props.tile ? 'tile' : ''} flag-${props.asset.flag || 'none'}`}
      data-asset-id={props.asset.id}
      tabIndex={props.tabbable === false ? -1 : 0}
      onFocus={(event) => {
        if (
          props.tabbable &&
          !props.focused &&
          !props.selected &&
          event.currentTarget.matches(':focus-visible')
        )
          props.onKeyboardFocus?.();
      }}
      onClick={(event) => props.onSelect(event)}
      onDblClick={props.onOpen}
      onContextMenu={(event) => {
        if (!props.onMenu) return;
        event.preventDefault();
        props.onMenu({ x: event.clientX, y: event.clientY });
      }}
      onKeyDown={(event) => {
        if (
          props.onMenu &&
          (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))
        ) {
          event.preventDefault();
          event.stopPropagation();
          const rect = element.getBoundingClientRect();
          props.onMenu({ x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 });
          return;
        }
        if (
          event.key === 'Enter' ||
          (event.key === ' ' &&
            !event.repeat &&
            !event.shiftKey &&
            !event.ctrlKey &&
            !event.metaKey &&
            !event.altKey)
        ) {
          event.preventDefault();
          event.stopPropagation();
          props.onOpen();
        }
      }}
      aria-label={`${props.asset.filename}，${props.asset.rating} 星${flagLabel(props.asset.flag)}${colorLabelText(props.asset.color_label)}`}
      aria-pressed={!!props.selected}
      aria-busy={previewLoading() || undefined}
      title={
        describePairBadge(props.asset).isPair
          ? `${props.asset.filename} · ${describePairBadge(props.asset).tooltip}`
          : props.asset.filename
      }
    >
      <div class="thumbnail-image">
        <Show when={!shown() && failedPreview()}>
          <div class="thumbnail-fallback">
            <Icon name={props.asset.kind === 'video' ? 'player-play' : 'photo'} size={26} />
            <span>
              {props.cachedOnly
                ? '无本机预览'
                : props.asset.kind === 'video'
                  ? '视频'
                  : props.asset.kind === 'raw'
                    ? 'RAW'
                    : '无预览'}
            </span>
          </div>
        </Show>
        <Show when={shown() && failedPreview()}>
          <span class="thumbnail-stale" title="预览更新失败，当前显示上次载入的版本">
            <Icon name="alert-triangle" size={14} />
          </span>
        </Show>
        <For each={layers()}>{(layer) => layer.image}</For>
        <Show when={!props.tile}>
          {(() => {
            const pair = () => describePairBadge(props.asset);
            return (
              <Show
                when={pair().isPair}
                fallback={
                  <span
                    class="filetype"
                    classList={{ 'filetype--raw': props.asset.kind === 'raw' }}
                  >
                    {props.asset.extension.toUpperCase()}
                  </span>
                }
              >
                <span
                  class="filetype filetype--pair"
                  classList={{ 'has-pair-edits': pair().anyEdited }}
                  title={pair().tooltip}
                >
                  <span
                    class="filetype-side"
                    classList={{
                      'is-edited': pair().rawEdited,
                      'is-muted': pair().anyEdited && !pair().rawEdited,
                    }}
                  >
                    {props.compact ? 'R' : pair().rawExt}
                  </span>
                  <span class="filetype-sep">+</span>
                  <span
                    class="filetype-side"
                    classList={{
                      'is-edited': pair().jpgEdited,
                      'is-muted': !pair().jpgEdited,
                    }}
                  >
                    J
                  </span>
                </span>
              </Show>
            );
          })()}
        </Show>
        <Show when={props.asset.kind === 'video'}>
          <span class="video-badge" aria-label="视频片段">
            <Icon name="player-play" size={11} />
            <span>{props.asset.metadata?.Duration || props.asset.extension.toUpperCase()}</span>
          </span>
        </Show>
        <Show when={props.asset.color_label && props.asset.color_label !== 'none'}>
          <span class="tile-color-dot" data-color={props.asset.color_label} aria-hidden="true" />
        </Show>
        <Show when={props.tile}>
          <Show when={props.asset.flag === 'pick' || props.asset.flag === 'reject'}>
            <span class={`tile-flag ${props.asset.flag}`} aria-hidden="true">
              <Icon name={props.asset.flag === 'pick' ? 'flag-check' : 'flag-x'} size={13} />
            </span>
          </Show>
          <Show when={props.asset.rating > 0}>
            <span class="tile-rating" aria-hidden="true">
              <span>★</span>
              {props.asset.rating}
            </span>
          </Show>
          <span class="tile-meta" aria-hidden="true">
            <span>{props.asset.filename}</span>
            <Show when={describePairBadge(props.asset).isPair}>
              {(() => {
                const pair = () => describePairBadge(props.asset);
                return (
                  <span class="tile-pair-tag">
                    <span
                      class="filetype-side"
                      classList={{
                        'is-edited': pair().rawEdited,
                        'is-muted': pair().anyEdited && !pair().rawEdited,
                      }}
                    >
                      {pair().rawExt}
                    </span>
                    <span class="filetype-sep">+</span>
                    <span
                      class="filetype-side"
                      classList={{
                        'is-edited': pair().jpgEdited,
                        'is-muted': !pair().jpgEdited,
                      }}
                    >
                      J
                    </span>
                  </span>
                );
              })()}
            </Show>
            <span class="tile-stars">{'★'.repeat(props.asset.rating)}</span>
          </span>
        </Show>
        <Show
          when={
            props.asset.has_edits || props.asset.crop || describePairBadge(props.asset).anyEdited
          }
        >
          <span
            class="crop-badge is-recipe"
            title={hasNonCropEdits(props.asset.edit) ? '已编辑调色/裁剪' : '含无损编辑/裁剪配方'}
            data-testid="edited-badge"
          >
            <Icon
              name={
                hasNonCropEdits(props.asset.edit) || describePairBadge(props.asset).anyEdited
                  ? 'adjustments-horizontal'
                  : 'crop'
              }
              size={props.compact ? 11 : 13}
            />
          </span>
        </Show>
      </div>
      <Show when={!props.compact && !props.tile}>
        <div class="thumbnail-caption">
          <span>{props.asset.filename}</span>
          <small>
            <Show when={props.asset.flag === 'pick'}>
              <span class="thumbnail-flag pick" aria-hidden="true">
                <Icon name="flag-check" size={11} />
                留用
              </span>
            </Show>
            <Show when={props.asset.flag === 'reject'}>
              <span class="thumbnail-flag reject" aria-hidden="true">
                <Icon name="flag-x" size={11} />
                淘汰
              </span>
            </Show>
            {props.asset.rating ? '★'.repeat(props.asset.rating) : '·'}
          </small>
        </div>
      </Show>
    </button>
  );
}
