import { Show, createMemo, createSignal } from 'solid-js';
import { ParameterSlider, Segmented } from '../ui';
import { EditAccordion } from './EditAccordion';
import { defaultRecipe, type EditRecipe } from './recipe';

type WheelKey = 'shadows' | 'midtones' | 'highlights';

const WHEEL_OPTIONS: Array<{ value: WheelKey; label: string }> = [
  { value: 'shadows', label: '阴影' },
  { value: 'midtones', label: '中间调' },
  { value: 'highlights', label: '高光' },
];

const WHEEL_LABELS: Record<WheelKey, string> = {
  shadows: '阴影色轮',
  midtones: '中间调色轮',
  highlights: '高光色轮',
};

export interface EditSectionProps {
  recipe: EditRecipe;
  updateRecipe: (mutator: (draft: EditRecipe) => void, commit?: boolean) => void;
}

export default function EditPresenceAndGrading(props: EditSectionProps) {
  const [presenceOpen, setPresenceOpen] = createSignal(false);
  const [gradingOpen, setGradingOpen] = createSignal(false);
  const [activeWheel, setActiveWheel] = createSignal<WheelKey>('shadows');

  const presenceDirty = createMemo(() => {
    const p = props.recipe.presence;
    return (
      Math.abs(p.dehaze) > 0.5 ||
      Math.abs(p.clarity) > 0.5 ||
      Math.abs(p.texture) > 0.5 ||
      p.orton > 0.5
    );
  });

  const presenceSummary = createMemo(() => {
    const p = props.recipe.presence;
    const parts: string[] = [];
    if (Math.abs(p.dehaze) > 0.5) parts.push(`去雾 ${Math.round(p.dehaze)}`);
    if (Math.abs(p.clarity) > 0.5) parts.push(`清晰 ${Math.round(p.clarity)}`);
    if (Math.abs(p.texture) > 0.5) parts.push(`纹理 ${Math.round(p.texture)}`);
    if (p.orton > 0.5) parts.push(`柔光 ${Math.round(p.orton)}`);
    return parts.slice(0, 2).join(' · ') || undefined;
  });

  const wheelDirty = (key: WheelKey) => {
    const w = props.recipe.color_grading[key];
    return w.sat > 0.5 || Math.abs(w.luma) > 0.5;
  };

  const gradingDirty = createMemo(() => {
    const g = props.recipe.color_grading;
    return (
      wheelDirty('shadows') ||
      wheelDirty('midtones') ||
      wheelDirty('highlights') ||
      Math.abs(g.balance) > 0.5 ||
      Math.abs(g.blending - 50) > 0.5
    );
  });

  const gradingSummary = createMemo(() => {
    const count = (['shadows', 'midtones', 'highlights'] as WheelKey[]).filter(wheelDirty).length;
    return count > 0 ? `${count} 段已调` : undefined;
  });

  return (
    <>
      <EditAccordion
        title="质感与氛围"
        open={presenceOpen()}
        dirty={presenceDirty()}
        summary={presenceSummary()}
        onToggle={() => setPresenceOpen((v) => !v)}
        onReset={() =>
          props.updateRecipe((d) => {
            d.presence = { ...defaultRecipe().presence };
          }, true)
        }
      >
        <ParameterSlider
          label="去雾"
          value={props.recipe.presence.dehaze}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.presence.dehaze = v;
            })
          }
        />
        <ParameterSlider
          label="清晰度"
          value={props.recipe.presence.clarity}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.presence.clarity = v;
            })
          }
        />
        <ParameterSlider
          label="纹理"
          value={props.recipe.presence.texture}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.presence.texture = v;
            })
          }
        />
        <ParameterSlider
          label="柔光（Orton）"
          value={props.recipe.presence.orton}
          min={0}
          max={100}
          defaultValue={0}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.presence.orton = v;
            })
          }
        />
      </EditAccordion>

      <EditAccordion
        title="色彩分级"
        open={gradingOpen()}
        dirty={gradingDirty()}
        summary={gradingSummary()}
        onToggle={() => setGradingOpen((v) => !v)}
        onReset={() =>
          props.updateRecipe((d) => {
            d.color_grading = {
              shadows: { hue: 0, sat: 0, luma: 0 },
              midtones: { hue: 0, sat: 0, luma: 0 },
              highlights: { hue: 0, sat: 0, luma: 0 },
              balance: 0,
              blending: 50,
            };
          }, true)
        }
      >
        <div class="edit-seg-full">
          <Segmented
            size="sm"
            role="radiogroup"
            label="色彩分级影调"
            value={activeWheel()}
            options={WHEEL_OPTIONS}
            onChange={(v) => setActiveWheel(v)}
          />
        </div>
        <div class="edit-hsl-channel-head">
          <span>当前：{WHEEL_LABELS[activeWheel()]}</span>
          <Show when={wheelDirty(activeWheel())}>
            <button
              type="button"
              class="edit-link-btn"
              onClick={() =>
                props.updateRecipe((d) => {
                  d.color_grading[activeWheel()] = { hue: 0, sat: 0, luma: 0 };
                }, true)
              }
            >
              重置该段
            </button>
          </Show>
        </div>
        <ParameterSlider
          label="色相"
          value={props.recipe.color_grading[activeWheel()].hue}
          min={0}
          max={360}
          defaultValue={0}
          format={(v) => `${Math.round(v)}°`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.color_grading[activeWheel()].hue = v;
            })
          }
        />
        <ParameterSlider
          label="饱和度"
          value={props.recipe.color_grading[activeWheel()].sat}
          min={0}
          max={100}
          defaultValue={0}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.color_grading[activeWheel()].sat = v;
            })
          }
        />
        <ParameterSlider
          label="明亮度"
          value={props.recipe.color_grading[activeWheel()].luma}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.color_grading[activeWheel()].luma = v;
            })
          }
        />
        <ParameterSlider
          label="影调平衡"
          value={props.recipe.color_grading.balance}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.color_grading.balance = v;
            })
          }
        />
        <ParameterSlider
          label="混合范围"
          value={props.recipe.color_grading.blending}
          min={0}
          max={100}
          defaultValue={50}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.color_grading.blending = v;
            })
          }
        />
      </EditAccordion>
    </>
  );
}
