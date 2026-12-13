import { For } from 'solid-js';
import Icon from '../Icon';
import type { FunnelSegment, OverviewPick } from '../overview-model';
import './overview.css';

export default function MarkBreakdown(props: {
  groups: FunnelSegment[];
  onPick: (pick: OverviewPick) => void;
  disabled?: boolean;
}) {
  return (
    <>
      <div class="ov-distribution" aria-hidden="true">
        <For each={props.groups.filter((group) => group.count > 0)}>
          {(group) => <span class={`f-${group.tone}`} style={{ flex: group.count }} />}
        </For>
      </div>
      <For each={props.groups}>
        {(group) => (
          <button
            type="button"
            class="ov-row"
            disabled={!group.count || props.disabled}
            aria-label={`${group.label} ${group.count} 张`}
            onClick={() => props.onPick(group.pick)}
          >
            <i class={`f-${group.tone}`} aria-hidden="true" />
            <span>{group.label}</span>
            <small>{group.shareLabel}</small>
            <b>{group.count.toLocaleString()} 张</b>
            <Icon name="chevron-right" size={14} />
          </button>
        )}
      </For>
    </>
  );
}
