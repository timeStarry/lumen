import { For, Show, createMemo, createSignal, onCleanup, onMount } from 'solid-js';
import { bytes, type ImportItem } from '../model';
import { Button, Checkbox } from '../ui';
import { nextReviewFile, reviewMovement, reviewTabStop } from './review-navigation';
import ImportItemRow from './ImportItemRow';
import { isSelectableImportStatus } from './import-plan-stats';
import { layoutReviewDays, visibleDays, visibleFiles, type ReviewDay } from './review-window';

/** Use SplitPage's existing scroll container, including its single-column layout.
 * Only rows in the viewport plus a short buffer participate in DOM updates. */
export default function ImportReviewRows(props: {
  days: ReviewDay[];
  selected: ReadonlySet<string>;
  required: ReadonlySet<string>;
  includeLikely: boolean;
  disabled?: boolean;
  statusName: (status: string) => string;
  onToggleDay: (items: ImportItem[]) => void;
  onToggle: (item: ImportItem, checked: boolean) => void;
}) {
  let list!: HTMLDivElement;
  let scroller: HTMLElement;
  const [collapsed, setCollapsed] = createSignal(new Set<string>());
  const [metrics, setMetrics] = createSignal({ header: 40, row: 60 });
  const [viewport, setViewport] = createSignal({ top: 0, bottom: 900 });
  const layout = createMemo(() => layoutReviewDays(props.days, collapsed(), metrics()));
  const days = createMemo(() => visibleDays(layout(), viewport()));

  const [active, setActive] = createSignal<ImportItem>();
  const enabled = (item: ImportItem) =>
    !props.disabled &&
    isSelectableImportStatus(item, props.includeLikely) &&
    !props.required.has(item.source);
  const buffer = () => metrics().row * 5;
  const tabStop = createMemo(() =>
    reviewTabStop(
      { layout: layout(), enabled },
      days(),
      viewport(),
      viewport().top + buffer(),
      active(),
    ),
  );

  function navigate(event: KeyboardEvent, group: ReviewDay, index: number) {
    if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || event.defaultPrevented)
      return;
    const movement = reviewMovement(event.key);
    if (!movement) return;
    event.preventDefault();
    event.stopPropagation();
    const { row, header } = metrics();
    const size = scroller.clientHeight;
    const target = nextReviewFile(
      { layout: layout(), enabled },
      group,
      index,
      movement,
      Math.floor((size - header) / row),
    );
    if (!target) return;
    const top = scroller.getBoundingClientRect().top - list.getBoundingClientRect().top;
    if (target.top < top + header) scroller.scrollTop += target.top - header - top;
    else if (target.top + row > top + size) scroller.scrollTop += target.top + row - size - top;
    setActive(target.item);
    readViewport();
    // The target checkbox may not have existed before the scroll.
    queueMicrotask(() => {
      if (list.isConnected && tabStop() === target.item)
        list
          .querySelector<HTMLInputElement>('.import-item-card input[tabindex="0"]')
          ?.focus({ preventScroll: true });
    });
  }

  function readViewport() {
    const top = scroller.getBoundingClientRect().top - list.getBoundingClientRect().top;
    setViewport({ top: top - buffer(), bottom: top + scroller.clientHeight + buffer() });
  }

  onMount(() => {
    const main = list.closest<HTMLElement>('.nl-split-main')!;
    const split = main.closest<HTMLElement>('.nl-split')!;
    function measure() {
      scroller = getComputedStyle(main).overflowY === 'visible' ? split : main;
      if (!scroller.clientHeight) return;
      const header = list.querySelector<HTMLElement>('.import-day-header')?.offsetHeight;
      const row = list.querySelector<HTMLElement>('.import-item-card')?.offsetHeight;
      if (header && row && (metrics().header !== header || metrics().row !== row))
        setMetrics({ header, row });
      readViewport();
    }
    // ResizeObserver runs before the first paint, after the plan has mounted.
    scroller = main;
    const observer = new ResizeObserver(measure);
    observer.observe(main);
    observer.observe(split);
    observer.observe(list.parentElement!);
    if (main.firstElementChild) observer.observe(main.firstElementChild);
    main.addEventListener('scroll', readViewport, { passive: true });
    split.addEventListener('scroll', readViewport, { passive: true });
    onCleanup(() => {
      observer.disconnect();
      main.removeEventListener('scroll', readViewport);
      split.removeEventListener('scroll', readViewport);
    });
  });

  function toggle(group: ReviewDay) {
    // A sticky header can be many screens from the start of its day.
    const distance =
      scroller.getBoundingClientRect().top -
      list.getBoundingClientRect().top -
      layout().offsets.get(group)!.top;
    if (distance > 0) scroller.scrollTop -= distance;
    const next = new Set(collapsed());
    if (!next.delete(group.day)) next.add(group.day);
    setCollapsed(next);
    readViewport();
  }

  return (
    <div
      class="import-day-groups"
      role="list"
      aria-label="导入文件列表"
      ref={list}
      style={{ height: layout().height + 'px' }}
    >
      <For each={days()}>
        {(group) => {
          const offset = () => layout().offsets.get(group)!;
          const range = createMemo(() => visibleFiles(layout(), viewport(), group), undefined, {
            equals: (a, b) => a?.from === b.from && a.end === b.end,
          });
          const items = createMemo(() => group.items.slice(range().from, range().end));
          const selectedCount = createMemo(() => {
            const selected = props.selected;
            let count = 0;
            for (const item of group.selectable) if (selected.has(item.source)) count++;
            return count;
          });
          const mixed = () => selectedCount() > 0 && selectedCount() < group.selectable.length;
          const isCollapsed = () => collapsed().has(group.day);
          return (
            <div
              class="import-day-section"
              role="listitem"
              style={{ top: offset().top + 'px', height: offset().bottom - offset().top + 'px' }}
            >
              <div class="import-day-header">
                <div class="import-day-header-left">
                  <Show when={group.selectable.length > 0}>
                    <Checkbox
                      checked={selectedCount() === group.selectable.length}
                      indeterminate={mixed()}
                      disabled={props.disabled}
                      onChange={() => props.onToggleDay(group.selectable)}
                    >
                      <span class="visually-hidden">选择 {group.day}</span>
                    </Checkbox>
                  </Show>
                  <button
                    type="button"
                    class="import-day-toggle"
                    aria-expanded={!isCollapsed()}
                    onClick={() => toggle(group)}
                  >
                    <b title={group.day}>{group.day}</b>
                    <span title={`${group.items.length} 项 · ${bytes(group.bytes)}`}>
                      {mixed()
                        ? `已选 ${selectedCount()}/${group.selectable.length} 项`
                        : `${group.items.length} 项 · ${bytes(group.bytes)}`}
                    </span>
                  </button>
                </div>
                <Button size="sm" variant="ghost" onClick={() => toggle(group)}>
                  {isCollapsed() ? '展开' : '收起'}
                </Button>
              </div>
              <Show when={!isCollapsed()}>
                <div
                  class="import-item-grid"
                  role="list"
                  aria-label={group.day}
                  style={{ 'padding-top': range().from * metrics().row + 'px' }}
                >
                  <For each={items()}>
                    {(item, index) => (
                      <ImportItemRow
                        item={item}
                        position={range().from + index() + 1}
                        total={group.items.length}
                        tabStop={tabStop() === item}
                        onFocus={() => setActive(item)}
                        onNavigate={(event) => navigate(event, group, range().from + index())}
                        selectable={isSelectableImportStatus(item, props.includeLikely)}
                        checked={props.selected.has(item.source)}
                        required={props.required.has(item.source)}
                        disabled={props.disabled}
                        statusName={props.statusName}
                        onChange={(checked) => props.onToggle(item, checked)}
                      />
                    )}
                  </For>
                </div>
              </Show>
            </div>
          );
        }}
      </For>
    </div>
  );
}
