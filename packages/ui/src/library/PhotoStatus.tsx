import { Show } from 'solid-js';
import { KEYS } from '../keymap';
import { bytes, type Asset, type Flag } from '../model';
import { Button, IconButton, Kbd } from '../ui';
import './photo-status.css';

export default function PhotoStatus(props: {
  asset: Asset;
  position?: number;
  total: number;
  disabled: boolean;
  onFlag: (flag: Flag) => void;
  onOpen: () => void;
  onDismiss: () => void;
}) {
  return (
    <footer class="photo-status" role="group" aria-label="当前照片">
      <Show when={props.position && props.position <= props.total}>
        <span class="photo-position">
          {props.position!.toLocaleString()} <span>/</span> {props.total.toLocaleString()}
        </span>
      </Show>
      <span class="photo-name" title={props.asset.filename}>
        {props.asset.filename}
      </span>
      <div class="photo-dimensions">
        <Show when={props.asset.width && props.asset.height}>
          <span>
            {props.asset.width} × {props.asset.height}
          </span>
        </Show>
        <Show when={props.asset.size > 0}>
          <span>{bytes(props.asset.size)}</span>
        </Show>
      </div>
      <div class="photo-choices">
        <Button
          size="sm"
          variant="ghost"
          icon="flag-check"
          class="photo-pick"
          aria-label="留用当前照片"
          aria-pressed={props.asset.flag === 'pick'}
          shortcut={KEYS.pick}
          disabled={props.disabled}
          onClick={() => props.onFlag(props.asset.flag === 'pick' ? 'none' : 'pick')}
        >
          留用 <Kbd>{KEYS.pick}</Kbd>
        </Button>
        <Button
          size="sm"
          variant="ghost"
          icon="flag-x"
          class="photo-reject"
          aria-label="淘汰当前照片"
          aria-pressed={props.asset.flag === 'reject'}
          shortcut={KEYS.reject}
          disabled={props.disabled}
          onClick={() => props.onFlag(props.asset.flag === 'reject' ? 'none' : 'reject')}
        >
          淘汰 <Kbd>{KEYS.reject}</Kbd>
        </Button>
        <Button
          size="sm"
          variant="ghost"
          icon="expand"
          aria-label="预览当前照片"
          shortcut={KEYS.quickPreview}
          disabled={props.disabled}
          onClick={props.onOpen}
        >
          预览 <Kbd>{KEYS.quickPreview}</Kbd>
        </Button>
        <IconButton
          icon="close"
          label="收起照片操作栏"
          size="xs"
          tipSide="top"
          shortcut="Esc"
          onClick={props.onDismiss}
        />
      </div>
    </footer>
  );
}
