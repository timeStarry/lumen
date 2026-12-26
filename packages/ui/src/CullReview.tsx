import { For, Show, createEffect, createMemo, createSignal, onMount } from 'solid-js';
import Icon from './Icon';
import { Button } from './ui';
import { Thumbnail } from './Thumbnail';
import { formatBytes } from './photo-actions';
import { trashReview, type TrashReview } from './library/trash-review';
import type { Asset } from './model';

const PREVIEW_LIMIT = 48;

/**
 * The end of a culling pass: keepers go out as JPEGs, rejects go to the system Trash.
 * Nothing happens to originals until the user presses the button in the reject column.
 */
export default function CullReview(props: {
  scope: string;
  ready: boolean;
  progress: string;
  problem: string;
  partial: boolean;
  onRetry: () => void;
  picks: Asset[];
  rejects: Asset[];
  /** Network-storage photos cannot be moved to the Trash. */
  canTrash: boolean;
  /** True when the library sits on a removable drive without a system Recycle Bin. */
  removable?: boolean;
  busy: boolean;
  onBack: () => void;
  onExport: (ids: string[]) => void;
  onExportOriginal?: (ids: string[]) => void;
  onTrash: (review: TrashReview, permanent?: boolean) => void;
}) {
  let back!: HTMLButtonElement;
  const [confirmation, setConfirmation] = createSignal<string>();
  // A second press authorizes only the same originals, even if another window
  // changes flags while the review is open and the displayed count stays equal.
  const review = createMemo(() => trashReview(props.rejects));
  const targets = () => review().key;
  createEffect(() => {
    if (confirmation() && (!props.ready || confirmation() !== targets()))
      setConfirmation(undefined);
  });
  onMount(() => back.focus({ preventScroll: true }));
  const Grid = (gridProps: { items: Asset[] }) => (
    <div class="review-grid">
      <For each={gridProps.items.slice(0, PREVIEW_LIMIT)}>
        {(item) => (
          <Thumbnail
            asset={item}
            tier="t256"
            compact
            tabbable={false}
            onSelect={() => {}}
            onOpen={() => {}}
          />
        )}
      </For>
      <Show when={gridProps.items.length > PREVIEW_LIMIT}>
        <span class="review-more">另 {gridProps.items.length - PREVIEW_LIMIT} 张</span>
      </Show>
    </div>
  );
  return (
    <section class="cull-review" role="region" aria-label="完成选片">
      <header class="cull-review-head">
        <div>
          <h2>完成选片</h2>
          <div class="review-note">{props.scope}</div>
          <Show when={props.partial}>
            <span class="review-note">只核对当前文件夹中已载入的照片。</span>
          </Show>
        </div>
        <Button ref={back} icon="left" onClick={() => props.onBack()}>
          继续选片
        </Button>
      </header>
      <Show
        when={props.ready}
        fallback={
          <div class="cull-review-check">
            <Show
              when={props.problem}
              fallback={<p role="status">{props.progress || '正在核对本轮标记…'}</p>}
            >
              <p role="alert">{props.problem}</p>
              <Button onClick={props.onRetry}>重试核对</Button>
            </Show>
          </div>
        }
      >
        <div class="cull-review-cols">
          <div class="review-col">
            <h3 class="count-pick">
              <Icon name="flag-check" size={16} />
              留用 {props.picks.length} 张
            </h3>
            <p>仅导出本轮留用的照片。导出 JPEG 会应用编辑与裁剪，原片保持只读。</p>
            <Show
              when={props.picks.length}
              fallback={<p class="review-empty">这一轮没有留用的照片。</p>}
            >
              <Grid items={props.picks} />
            </Show>
            <div class="review-actions">
              <Show when={props.onExportOriginal}>
                <Button
                  icon="download"
                  disabled={!props.picks.length || props.busy}
                  onClick={() => props.onExportOriginal!(props.picks.map((item) => item.id))}
                >
                  导出原片…
                </Button>
              </Show>
              <Button
                variant="primary"
                icon="export"
                disabled={!props.picks.length || props.busy}
                onClick={() => props.onExport(props.picks.map((item) => item.id))}
              >
                导出成片（JPEG）…
              </Button>
            </div>
          </div>
          <div class="review-col">
            <h3 class="count-reject">
              <Icon name="flag-x" size={16} />
              淘汰 {props.rejects.length} 张
            </h3>
            <p>
              {props.canTrash
                ? props.removable
                  ? `仅删除本轮仍标为淘汰的文件。${review().paired ? '配对的 RAW 与 JPEG 一起删除。' : ''}移动磁盘不支持系统回收站，删除后无法恢复。`
                  : `仅移走本轮仍标为淘汰的文件。${review().paired ? '配对的 RAW 与 JPEG 一起移动。' : ''}移到系统废纸篓后可以撤销。`
                : '淘汰标记保留在图片库，原片留在网络位置。'}
            </p>
            <Show
              when={props.rejects.length}
              fallback={<p class="review-empty">这一轮没有淘汰的照片。</p>}
            >
              <Grid items={props.rejects} />
            </Show>
            <div class="review-actions">
              <Show
                when={props.canTrash}
                fallback={<span class="review-note">网络存储上的照片不能移到废纸篓。</span>}
              >
                <Show
                  when={confirmation() === targets() && props.rejects.length > 0}
                  fallback={
                    <Button
                      variant="danger"
                      icon="trash"
                      disabled={!props.rejects.length || props.busy}
                      onClick={() => setConfirmation(targets())}
                    >
                      {props.removable ? '永久删除…' : '移到废纸篓…'}
                    </Button>
                  }
                >
                  <Button
                    variant="danger"
                    disabled={props.busy}
                    onClick={() => {
                      if (confirmation() !== targets()) return;
                      setConfirmation(undefined);
                      props.onTrash(review(), !!props.removable);
                    }}
                  >
                    {props.removable
                      ? `确认永久删除 ${review().files} 个文件（无法恢复）`
                      : `确认移走 ${review().files} 个文件`}
                  </Button>
                  <Button variant="ghost" onClick={() => setConfirmation(undefined)}>
                    取消
                  </Button>
                </Show>
                <span class="review-note">
                  {review().files} 个文件
                  <Show when={review().bytes}>，{formatBytes(review().bytes)}</Show>
                  <Show when={review().unknown}>（另有 {review().unknown} 个文件大小未知）</Show>
                </span>
              </Show>
            </div>
          </div>
        </div>
      </Show>
    </section>
  );
}
