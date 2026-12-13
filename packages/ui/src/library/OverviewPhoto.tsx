import { For, Show } from 'solid-js';
import Icon from '../Icon';
import type { Asset } from '../model';
import { createThumbnailLoader } from './thumbnail-loader';

export default function OverviewPhoto(props: {
  asset: Asset;
  cachedOnly: boolean;
  onOpen: (asset: Asset) => void;
}) {
  let button!: HTMLButtonElement;
  const preview = createThumbnailLoader(
    {
      get asset() {
        return props.asset;
      },
      get cachedOnly() {
        return props.cachedOnly;
      },
      tier: 't256',
      tile: true,
    },
    () => button,
  );
  return (
    <button
      type="button"
      ref={button}
      aria-label={`预览 ${props.asset.filename}`}
      title={props.asset.filename}
      onClick={() => props.onOpen(props.asset)}
    >
      <Show when={!preview.shown() && preview.failedPreview()}>
        <Icon name="photo" size={18} />
        <span>{props.cachedOnly ? '无本机预览' : props.asset.filename}</span>
      </Show>
      <For each={preview.layers()}>{(layer) => layer.image}</For>
    </button>
  );
}
