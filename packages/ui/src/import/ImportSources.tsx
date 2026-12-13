import { For, Show } from 'solid-js';
import Icon from '../Icon';
import { bytes, type Volume } from '../model';
import { Button, IconButton, Switch, TextInput } from '../ui';
import './import-sources.css';

function volumeDetail(volume: Volume) {
  return [
    volume.name && volume.name !== volume.path ? volume.path : '',
    volume.kind === 'network' ? '网络卷' : '',
    volume.available_bytes != null ? bytes(volume.available_bytes) + ' 可用' : '',
  ]
    .filter(Boolean)
    .join(' · ');
}

export default function ImportSources(props: {
  volumes: Volume[];
  source: string;
  showAll: boolean;
  volumeError: string;
  desktop: boolean;
  disabled: boolean;
  refreshing: boolean;
  reviewed: boolean;
  canRescan: boolean;
  onVolume: (volume: Volume) => void;
  onShowAll: (show: boolean) => void;
  onChange: (path: string) => void;
  onRefresh: () => void;
  onChoose: () => void;
}) {
  return (
    <section class="import-source-options" aria-label="选择导入来源">
      <div class="import-source-toolbar">
        <h2>存储卡与设备</h2>
        <label title="包括内置硬盘与网络卷">
          显示所有卷
          <Switch
            label="显示所有卷"
            checked={props.showAll}
            onChange={props.onShowAll}
            disabled={props.disabled}
          />
        </label>
        <IconButton
          size="sm"
          icon="refresh"
          label="刷新设备"
          disabled={props.disabled || !props.desktop || props.refreshing}
          onClick={props.onRefresh}
        />
      </div>
      <div class="import-sources">
        <For each={props.volumes}>
          {(volume) => (
            <button
              type="button"
              class="import-source source-tile"
              aria-pressed={props.source === volume.path}
              onClick={() => props.onVolume(volume)}
              disabled={props.disabled}
            >
              <span class="import-device-icon">
                <Icon name={volume.removable ? 'sd' : 'device-laptop'} size={22} />
              </span>
              <span class="import-source-name">
                <b title={volume.name || volume.path}>{volume.name || volume.path}</b>
                <span title={volume.path}>{volumeDetail(volume)}</span>
              </span>
              <span class="import-source-action">
                {props.source === volume.path && props.reviewed ? '重新扫描' : '扫描'}
                <Icon name="chevron-right" size={15} />
              </span>
            </button>
          )}
        </For>
      </div>
      <Show when={props.volumeError}>
        <p class="import-note">设备检测未完成，仍可选择文件夹。{props.volumeError}</p>
      </Show>
      <Show when={props.volumes.length === 0 && !props.volumeError && props.desktop}>
        <p class="import-note" role="status">
          {props.refreshing ? '正在查找存储卡…' : '未检测到存储卡，插卡后可刷新设备。'}
        </p>
      </Show>
      <button
        class="import-folder-drop"
        type="button"
        onClick={props.onChoose}
        disabled={props.disabled || !props.desktop}
        aria-label="其他文件夹…"
        aria-describedby="import-folder-drop-help"
      >
        <Icon name="folder-open" size={28} />
        <strong>拖入文件夹，或点击选择</strong>
        <span id="import-folder-drop-help">可以直接拖入 DCIM。扫描只读取文件，原片留在原处。</span>
      </button>
      <div class="import-source-path">
        <label for="import-source-path">来源路径</label>
        <TextInput
          id="import-source-path"
          size="md"
          wrapClass="import-path-input"
          value={props.source}
          onInput={(e) => props.onChange(e.currentTarget.value)}
          placeholder="粘贴路径后按 Enter 扫描"
          required
          disabled={props.disabled}
        />
        <Show when={props.reviewed}>
          <Button type="submit" size="sm" variant="ghost" disabled={!props.canRescan}>
            重新扫描
          </Button>
        </Show>
      </div>
    </section>
  );
}
