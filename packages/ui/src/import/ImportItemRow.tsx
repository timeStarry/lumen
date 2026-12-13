import { Show, createMemo } from 'solid-js';
import { bytes, type ImportItem } from '../model';
import { dateSourceName } from '../workspace';
import { Badge, Checkbox } from '../ui';
import { classifyImportItemKind } from './import-plan-stats';

function pathParts(path: string) {
  const slash = path.lastIndexOf('/');
  const filename = path.slice(slash + 1);
  const dot = filename.lastIndexOf('.');
  return {
    filename,
    folder: slash < 0 ? '' : path.slice(0, slash),
    extension: dot < 0 ? 'FILE' : filename.slice(dot + 1, dot + 7).toUpperCase(),
  };
}

export default function ImportItemRow(props: {
  item: ImportItem;
  position: number;
  total: number;
  tabStop: boolean;
  onFocus: () => void;
  onNavigate: (event: KeyboardEvent) => void;
  selectable: boolean;
  checked: boolean;
  required: boolean;
  disabled?: boolean;
  statusName: (status: string) => string;
  onChange: (checked: boolean) => void;
}) {
  const parts = createMemo(() => pathParts(props.item.relative_path));
  const status = () => {
    if (props.required) return '随原片导入';
    if (props.selectable && !props.checked) return '未勾选';
    return props.statusName(props.item.status);
  };
  const tone = () =>
    props.item.status === 'likely_duplicate'
      ? 'warn'
      : props.item.status === 'failed'
        ? 'reject'
        : 'neutral';
  return (
    <div
      class="import-item-card"
      role="listitem"
      onFocusIn={props.onFocus}
      onKeyDown={props.onNavigate}
      aria-posinset={props.position}
      aria-setsize={props.total}
      classList={{ 'is-selected': props.selectable && props.checked, 'is-muted': !props.checked }}
      title={props.item.source}
    >
      <div class="import-item-card-top">
        <Show when={props.selectable} fallback={<span class="import-item-check-spacer" />}>
          <Checkbox
            tabIndex={props.tabStop ? 0 : -1}
            checked={props.checked}
            disabled={props.disabled || props.required}
            onChange={props.onChange}
          >
            <span class="visually-hidden">{props.item.relative_path}</span>
          </Checkbox>
        </Show>
        <span class={`import-ext-tag kind-${classifyImportItemKind(props.item)}`}>
          {parts().extension}
        </span>
        <span class="import-item-size">{bytes(props.item.size)}</span>
      </div>
      <div class="import-item-card-body">
        <b class="import-item-name" title={parts().filename}>
          {parts().filename}
        </b>
        <Show when={parts().folder}>
          <small class="import-item-dir" title={parts().folder}>
            {parts().folder}
          </small>
        </Show>
      </div>
      <div class="import-item-card-foot">
        <Show
          when={props.item.date_source === 'modified_time' || props.item.date_source === 'unknown'}
        >
          <em class={`date-source ${props.item.date_source}`}>
            {dateSourceName(props.item.date_source)}
          </em>
        </Show>
        <Badge tone={tone()}>{status()}</Badge>
      </div>
    </div>
  );
}
