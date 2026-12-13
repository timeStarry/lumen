import { Show, createSignal } from 'solid-js';
import { batchLabel } from './batch-navigation';
import { FLAG_OPTIONS } from './photo-scope';
import { needsRuleRepair, type Editor } from './collection-actions';
import {
  errorMessage,
  type ColorLabelFilter,
  type FlagFilter,
  type ImportBatch,
  type SmartCollectionRules,
} from '../model';
import { Button, Checkbox, Dialog, Field, Segmented, Select, TextInput } from '../ui';
import './CollectionDialogs.css';

export function CollectionEditorDialog(props: {
  request: Editor;
  batches?: ImportBatch[];
  cameras?: string[];
  keywords?: string[];
}) {
  const { existing, batch } = props.request;
  const rules = existing?.rule_error ? undefined : existing?.rules;
  const [kind, setKind] = createSignal(existing?.kind ?? props.request.kind);
  const [includeSelection, setIncludeSelection] = createSignal(props.request.kind === 'manual');
  const [name, setName] = createSignal(
    existing?.name ?? (batch ? `导入 · ${batchLabel(batch)}` : ''),
  );
  const [batchId, setBatchId] = createSignal(batch?.id ?? rules?.import_batch_id ?? '');
  const [rating, setRating] = createSignal(String(rules?.rating ?? 0));
  const [flag, setFlag] = createSignal<FlagFilter>(rules?.flag ?? 'any');
  const [colorLabel, setColorLabel] = createSignal<ColorLabelFilter>(rules?.color_label ?? 'any');
  const [format, setFormat] = createSignal<NonNullable<SmartCollectionRules['format']>>(
    rules?.format ?? 'all',
  );
  const [camera, setCamera] = createSignal(rules?.camera ?? '');
  const [keyword, setKeyword] = createSignal(rules?.keyword ?? '');
  const [query, setQuery] = createSignal(rules?.query ?? '');
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');

  function buildRules(): SmartCollectionRules {
    return {
      ...rules,
      import_batch_id: batchId() || undefined,
      rating: Number(rating()) > 0 ? Number(rating()) : undefined,
      flag: flag() === 'any' ? undefined : flag(),
      color_label: colorLabel() === 'any' ? undefined : colorLabel(),
      format: format() === 'all' ? undefined : format(),
      camera: camera().trim() || undefined,
      keyword: keyword().trim() || undefined,
      query: query().trim() || undefined,
    };
  }

  async function submit(event?: Event) {
    event?.preventDefault();
    if (busy() || needsRuleRepair(existing, buildRules())) return;
    const cleanName = name().trim();
    if (!cleanName) {
      setError('请输入精选集名称。');
      return;
    }
    setBusy(true);
    setError('');
    try {
      await props.request.save({
        name: cleanName,
        kind: kind(),
        rules: kind() === 'smart' ? buildRules() : undefined,
        includeSelection: includeSelection(),
      });
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      title={
        existing
          ? `编辑${existing.kind === 'smart' ? '智能精选集' : '精选集'}`
          : kind() === 'smart'
            ? '新建智能精选集'
            : '新建精选集'
      }
      subtitle={
        batch
          ? `收录 ${batchLabel(batch)} 这批导入的全部照片。可在左侧精选集里继续选片，原片不会移动。`
          : '精选集可以跨目录整理照片，原片仍保留在原处。'
      }
      width={500}
      busy={busy()}
      onClose={props.request.close}
      footer={
        <>
          <Button variant="ghost" disabled={busy()} onClick={props.request.close}>
            取消
          </Button>
          <Button
            variant="primary"
            disabled={busy() || !name().trim() || needsRuleRepair(existing, buildRules())}
            onClick={() => void submit()}
          >
            {existing ? '保存更改' : '创建精选集'}
          </Button>
        </>
      }
    >
      <form class="collection-dialog-form" onSubmit={(e) => void submit(e)}>
        <Show when={!existing && !batch}>
          <Segmented
            size="sm"
            label="精选集类型"
            value={kind()}
            onChange={(next) => setKind(next as 'manual' | 'smart')}
            options={[
              { value: 'manual', label: '手动精选集', icon: 'layout-grid' },
              { value: 'smart', label: '智能精选集（规则聚合）', icon: 'filter' },
            ]}
          />
        </Show>
        <Field label="精选集名称">
          {(id) => (
            <TextInput
              id={id}
              value={name()}
              onInput={(e) => setName(e.currentTarget.value)}
              placeholder={kind() === 'smart' ? '例如：五星红标交付' : '例如：京都客片精修'}
              maxLength={80}
            />
          )}
        </Field>
        <Show when={kind() === 'manual' && props.request.count > 0}>
          <Checkbox checked={includeSelection()} onChange={setIncludeSelection} disabled={busy()}>
            加入打开此窗口时选中的 {props.request.count} 张照片
          </Checkbox>
        </Show>
        <Show when={existing?.rule_error}>
          <p class="form-error" role="alert">
            原有规则无法读取。请重新指定至少一项筛选条件后保存，或取消以保留原规则。
          </p>
        </Show>
        <Show when={kind() === 'smart' && !batch}>
          <div class="collection-rules-grid" role="group" aria-label="智能聚合规则">
            <Show when={props.batches?.length || batchId()}>
              <div class="collection-rule-wide">
                <Field label="限定导入批次">
                  {(id) => (
                    <Select
                      id={id}
                      size="sm"
                      value={batchId()}
                      onChange={setBatchId}
                      options={[
                        { value: '', label: '所有导入' },
                        ...(props.batches ?? []).map((item) => ({
                          value: item.id,
                          label: batchLabel(item),
                        })),
                        ...(batchId() && !props.batches?.some((item) => item.id === batchId())
                          ? [{ value: batchId(), label: '已保存的历史批次' }]
                          : []),
                      ]}
                    />
                  )}
                </Field>
              </div>
            </Show>
            <Field label="最低星级">
              {(id) => (
                <Select
                  id={id}
                  size="sm"
                  value={rating()}
                  onChange={setRating}
                  options={[
                    { value: '0', label: '不限星级' },
                    { value: '1', label: '★ 及以上' },
                    { value: '2', label: '★★ 及以上' },
                    { value: '3', label: '★★★ 及以上' },
                    { value: '4', label: '★★★★ 及以上' },
                    { value: '5', label: '★★★★★ 五星' },
                  ]}
                />
              )}
            </Field>
            <Field label="选片旗标">
              {(id) => (
                <Select
                  id={id}
                  size="sm"
                  value={flag()}
                  onChange={(v) => setFlag(v as FlagFilter)}
                  options={FLAG_OPTIONS}
                />
              )}
            </Field>
            <Field label="色标状态">
              {(id) => (
                <Select
                  id={id}
                  size="sm"
                  value={colorLabel()}
                  onChange={(v) => setColorLabel(v as ColorLabelFilter)}
                  options={[
                    { value: 'any', label: '不限色标' },
                    { value: 'red', label: '红色色标 (6)' },
                    { value: 'yellow', label: '黄色色标 (7)' },
                    { value: 'green', label: '绿色色标 (8)' },
                    { value: 'blue', label: '蓝色色标 (9)' },
                    { value: 'none', label: '无色标' },
                  ]}
                />
              )}
            </Field>
            <Field label="文件格式">
              {(id) => (
                <Select
                  id={id}
                  size="sm"
                  value={format()}
                  onChange={(v) => setFormat(v as NonNullable<SmartCollectionRules['format']>)}
                  options={[
                    { value: 'all', label: '全部格式' },
                    { value: 'photo', label: '仅照片' },
                    { value: 'raw', label: '仅 RAW' },
                    { value: 'jpeg', label: '仅 JPEG' },
                    { value: 'video', label: '视频' },
                  ]}
                />
              )}
            </Field>
            <Field label="机身（可选）">
              {(id) => (
                <TextInput
                  id={id}
                  size="sm"
                  value={camera()}
                  onInput={(e) => setCamera(e.currentTarget.value)}
                  placeholder={props.cameras?.[0] || '例如 Sony ILCE-7RM5'}
                />
              )}
            </Field>
            <Field label="层级关键词（含子词）">
              {(id) => (
                <TextInput
                  id={id}
                  size="sm"
                  value={keyword()}
                  onInput={(e) => setKeyword(e.currentTarget.value)}
                  placeholder={props.keywords?.[0] || '例如 人像'}
                />
              )}
            </Field>
            <div class="collection-rule-wide">
              <Field label="文件名或元数据包含">
                {(id) => (
                  <TextInput
                    id={id}
                    size="sm"
                    value={query()}
                    onInput={(e) => setQuery(e.currentTarget.value)}
                    placeholder="可选搜索词…"
                  />
                )}
              </Field>
            </div>
          </div>
        </Show>
        <Show when={error()}>
          <p class="form-error" role="alert">
            {error()}
          </p>
        </Show>
      </form>
    </Dialog>
  );
}

export { CollectionPickerDialog } from './CollectionPickerDialog';
