import { For, Show, createSignal, onCleanup, onMount, type JSX } from 'solid-js';
import './Layout.css';

/** 56px page header: title (and subtitle), a centre slot, actions on the right. */
export function PageHeader(props: {
  title: JSX.Element;
  subtitle?: JSX.Element;
  leading?: JSX.Element;
  /** Receives whether the header is narrow, so a segmented control can go icon-only. */
  center?: (narrow: boolean) => JSX.Element;
  actions?: JSX.Element;
  class?: string;
}) {
  let header!: HTMLElement;
  const [narrow, setNarrow] = createSignal(false);
  onMount(() => {
    const observer = new ResizeObserver(([entry]) => setNarrow(entry.contentRect.width < 760));
    observer.observe(header);
    onCleanup(() => observer.disconnect());
  });
  return (
    <header ref={header} class={`nl-page-header${props.class ? ` ${props.class}` : ''}`}>
      <div class="nl-page-title">
        {props.leading}
        <h1 title={typeof props.title === 'string' ? props.title : undefined}>{props.title}</h1>
        <Show when={props.subtitle}>
          <span class="nl-page-subtitle" title={typeof props.subtitle === 'string' ? props.subtitle : undefined}>{props.subtitle}</span>
        </Show>
      </div>
      <Show when={props.center}>
        <div class="nl-page-center">{props.center!(narrow())}</div>
      </Show>
      <div class="nl-page-actions">{props.actions}</div>
    </header>
  );
}

/** 44px toolbar under the header. */
export function Toolbar(props: {
  children: JSX.Element;
  label?: string;
  class?: string;
  ref?: HTMLDivElement | ((el: HTMLDivElement) => void);
}) {
  return (
    <div
      ref={props.ref}
      class={`nl-toolbar${props.class ? ` ${props.class}` : ''}`}
      role="toolbar"
      aria-label={props.label}
    >
      {props.children}
    </div>
  );
}

export function Spacer() {
  return <span class="nl-spacer" />;
}

/** Bottom-centred glass action dock that floats over a scroll viewport without shifting layout. */
export function FloatingDock(props: {
  label: string;
  inline?: boolean;
  class?: string;
  children: JSX.Element;
}) {
  return (
    <div
      class={`nl-floating-dock${props.inline ? ' nl-floating-dock--inline' : ''}${props.class ? ` ${props.class}` : ''}`}
      role="toolbar"
      aria-label={props.label}
    >
      {props.children}
    </div>
  );
}

/** One centred column, at most 760px wide. */
export function SinglePage(props: {
  children: JSX.Element;
  class?: string;
  ref?: (el: HTMLDivElement) => void;
}) {
  return (
    <div class={`nl-page${props.class ? ` ${props.class}` : ''}`} ref={props.ref}>
      <div class="nl-page-column">{props.children}</div>
    </div>
  );
}

/** Main column plus an aside (default 300px, optionally wider & resizable) whose footer stays at the bottom. */
export function SplitPage(props: {
  main: JSX.Element;
  aside: JSX.Element;
  asideFooter?: JSX.Element;
  asideLabel?: string;
  asideWidth?: number;
  asideMinWidth?: number;
  asideMaxWidth?: number;
  asideStorageKey?: string;
  class?: string;
}) {
  let rootEl: HTMLDivElement | undefined;
  let handleEl: HTMLDivElement | undefined;
  const resizable = () =>
    props.asideMinWidth !== undefined &&
    props.asideMaxWidth !== undefined &&
    props.asideMaxWidth > props.asideMinWidth;
  const defaultWidth = () => props.asideWidth ?? 300;
  const clampWidth = (value: number) => {
    const min = props.asideMinWidth ?? 240;
    const rawMax = props.asideMaxWidth ?? 560;
    const containerW = rootEl?.getBoundingClientRect().width || 0;
    const dynamicMax =
      containerW > 0 ? Math.max(min, Math.min(rawMax, Math.floor(containerW * 0.48))) : rawMax;
    return Math.round(Math.min(dynamicMax, Math.max(min, value)));
  };
  const readSavedWidth = (): number | undefined => {
    if (!props.asideStorageKey) return undefined;
    try {
      const saved = Number(localStorage.getItem(props.asideStorageKey));
      return Number.isFinite(saved) && saved > 0 ? clampWidth(saved) : undefined;
    } catch {
      return undefined;
    }
  };
  const [liveWidth, setLiveWidth] = createSignal<number | undefined>(
    readSavedWidth() ?? props.asideWidth,
  );
  const persistWidth = (value: number) => {
    const next = clampWidth(value);
    setLiveWidth(next);
    if (props.asideStorageKey) {
      try {
        localStorage.setItem(props.asideStorageKey, String(next));
      } catch {
        /* Applies to this session only. */
      }
    }
  };
  const resetWidth = () => {
    setLiveWidth(props.asideWidth);
    if (props.asideStorageKey) {
      try {
        localStorage.removeItem(props.asideStorageKey);
      } catch {
        /* Ignore storage errors. */
      }
    }
  };
  function onResizerPointerDown(event: PointerEvent) {
    if (event.button !== 0 || !handleEl) return;
    event.preventDefault();
    const startX = event.clientX;
    const asideEl = handleEl.parentElement as HTMLElement | null;
    const startWidth = asideEl?.getBoundingClientRect().width || liveWidth() || defaultWidth();
    handleEl.setPointerCapture(event.pointerId);
    document.documentElement.classList.add('nl-resizing');
    const move = (next: PointerEvent) => persistWidth(startWidth + (startX - next.clientX));
    const up = () => {
      handleEl?.removeEventListener('pointermove', move);
      handleEl?.removeEventListener('pointerup', up);
      handleEl?.removeEventListener('pointercancel', up);
      document.documentElement.classList.remove('nl-resizing');
    };
    handleEl.addEventListener('pointermove', move);
    handleEl.addEventListener('pointerup', up);
    handleEl.addEventListener('pointercancel', up);
  }
  function onResizerKeyDown(event: KeyboardEvent) {
    const step = event.shiftKey ? 40 : 16;
    const current = liveWidth() ?? defaultWidth();
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      persistWidth(current + step);
    } else if (event.key === 'ArrowRight') {
      event.preventDefault();
      persistWidth(current - step);
    } else if (event.key === 'Home') {
      event.preventDefault();
      resetWidth();
    }
  }
  return (
    <div
      ref={rootEl}
      class={`nl-split${props.class ? ` ${props.class}` : ''}`}
      style={
        liveWidth() !== undefined
          ? ({ '--nl-aside-width': `${liveWidth()}px` } as JSX.CSSProperties)
          : undefined
      }
    >
      <div class="nl-split-main">{props.main}</div>
      <aside class="nl-split-aside" aria-label={props.asideLabel}>
        <Show when={resizable()}>
          <div
            ref={handleEl}
            class="nl-split-resizer"
            role="separator"
            aria-orientation="vertical"
            aria-label="拖动调整右侧栏宽度"
            aria-valuemin={props.asideMinWidth}
            aria-valuemax={props.asideMaxWidth}
            aria-valuenow={liveWidth() ?? defaultWidth()}
            tabIndex={0}
            title="拖动调整宽度，双击还原默认"
            onPointerDown={onResizerPointerDown}
            onDblClick={resetWidth}
            onKeyDown={onResizerKeyDown}
          />
        </Show>
        <div class="nl-split-aside-body">{props.aside}</div>
        <Show when={props.asideFooter}>
          <div class="nl-split-aside-foot">{props.asideFooter}</div>
        </Show>
      </aside>
    </div>
  );
}

/** The single way a multi-step flow shows where it is. */
export function Steps(props: { steps: string[]; current: number; label: string }) {
  return (
    <ol class="nl-steps" aria-label={props.label}>
      <For each={props.steps}>
        {(step, index) => (
          <li
            class={
              index() < props.current ? 'done' : index() === props.current ? 'current' : undefined
            }
            aria-current={index() === props.current ? 'step' : undefined}
          >
            <i aria-hidden="true">{index() + 1}</i>
            {step}
          </li>
        )}
      </For>
    </ol>
  );
}

export interface DataColumn<T> {
  key: string;
  label: string;
  align?: 'end';
  width?: string;
  render?: (row: T) => JSX.Element;
}

export function DataTable<T>(props: {
  columns: DataColumn<T>[];
  rows: T[];
  empty?: string;
  label?: string;
  class?: string;
  rowClass?: (row: T) => string | undefined;
}) {
  return (
    <table class={`nl-table${props.class ? ` ${props.class}` : ''}`} aria-label={props.label}>
      <thead>
        <tr>
          <For each={props.columns}>
            {(column) => (
              <th
                class={column.align === 'end' ? 'end' : undefined}
                style={column.width ? { width: column.width } : undefined}
              >
                {column.label}
              </th>
            )}
          </For>
        </tr>
      </thead>
      <tbody>
        <For
          each={props.rows}
          fallback={
            <Show when={props.empty}>
              <tr>
                <td class="nl-table-empty" colSpan={props.columns.length}>
                  {props.empty}
                </td>
              </tr>
            </Show>
          }
        >
          {(row) => (
            <tr class={props.rowClass?.(row)}>
              <For each={props.columns}>
                {(column) => (
                  <td class={column.align === 'end' ? 'end' : undefined}>
                    {column.render
                      ? column.render(row)
                      : String((row as Record<string, unknown>)[column.key] ?? '')}
                  </td>
                )}
              </For>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  );
}
