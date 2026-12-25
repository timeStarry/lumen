import { Show, createMemo, createSignal } from 'solid-js';
import { ParameterSlider, Segmented } from '../ui';
import { EditAccordion } from './EditAccordion';
import type { EditSectionProps } from './EditPresenceAndGrading';
import { defaultRecipe } from './recipe';

type PrimaryKey = 'red' | 'green' | 'blue';

const PRIMARY_OPTIONS: Array<{ value: PrimaryKey; label: string }> = [
  { value: 'red', label: '红原色' },
  { value: 'green', label: '绿原色' },
  { value: 'blue', label: '蓝原色' },
];

const PRIMARY_LABELS: Record<PrimaryKey, string> = {
  red: '红原色',
  green: '绿原色',
  blue: '蓝原色',
};

export default function EditEffectsAndCalibration(props: EditSectionProps) {
  const [vignetteOpen, setVignetteOpen] = createSignal(false);
  const [grainOpen, setGrainOpen] = createSignal(false);
  const [calOpen, setCalOpen] = createSignal(false);
  const [activePrimary, setActivePrimary] = createSignal<PrimaryKey>('red');

  const vignetteDirty = createMemo(() => Math.abs(props.recipe.vignette.amount) > 0.5);
  const grainDirty = createMemo(() => props.recipe.grain.amount > 0.5);

  const primaryDirty = (key: PrimaryKey) => {
    const p = props.recipe.calibration[key];
    return Math.abs(p.hue) > 0.5 || Math.abs(p.sat) > 0.5;
  };
  const calDirty = createMemo(
    () =>
      Math.abs(props.recipe.calibration.shadow_tint) > 0.5 ||
      primaryDirty('red') ||
      primaryDirty('green') ||
      primaryDirty('blue'),
  );

  return (
    <>
      <EditAccordion
        title="光学暗角"
        open={vignetteOpen()}
        dirty={vignetteDirty()}
        summary={vignetteDirty() ? `${Math.round(props.recipe.vignette.amount)}` : undefined}
        onToggle={() => setVignetteOpen((v) => !v)}
        onReset={() =>
          props.updateRecipe((d) => {
            d.vignette = { ...defaultRecipe().vignette };
          }, true)
        }
      >
        <ParameterSlider
          label="暗角强度"
          value={props.recipe.vignette.amount}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.vignette.amount = v;
            })
          }
        />
        <ParameterSlider
          label="中点范围"
          value={props.recipe.vignette.midpoint}
          min={0}
          max={100}
          defaultValue={50}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.vignette.midpoint = v;
            })
          }
        />
        <ParameterSlider
          label="圆度"
          value={props.recipe.vignette.roundness}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.vignette.roundness = v;
            })
          }
        />
        <ParameterSlider
          label="羽化"
          value={props.recipe.vignette.feather}
          min={0}
          max={100}
          defaultValue={50}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.vignette.feather = v;
            })
          }
        />
        <ParameterSlider
          label="高光保护"
          value={props.recipe.vignette.highlight_protect}
          min={0}
          max={100}
          defaultValue={50}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.vignette.highlight_protect = v;
            })
          }
        />
      </EditAccordion>

      <EditAccordion
        title="胶片颗粒"
        open={grainOpen()}
        dirty={grainDirty()}
        summary={grainDirty() ? `${Math.round(props.recipe.grain.amount)}` : undefined}
        onToggle={() => setGrainOpen((v) => !v)}
        onReset={() =>
          props.updateRecipe((d) => {
            d.grain = { ...defaultRecipe().grain };
          }, true)
        }
      >
        <ParameterSlider
          label="颗粒数量"
          value={props.recipe.grain.amount}
          min={0}
          max={100}
          defaultValue={0}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.grain.amount = v;
            })
          }
        />
        <ParameterSlider
          label="颗粒大小"
          value={props.recipe.grain.size}
          min={10}
          max={100}
          defaultValue={25}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.grain.size = v;
            })
          }
        />
        <ParameterSlider
          label="粗糙度"
          value={props.recipe.grain.roughness}
          min={0}
          max={100}
          defaultValue={50}
          format={(v) => `${Math.round(v)}`}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.grain.roughness = v;
            })
          }
        />
      </EditAccordion>

      <EditAccordion
        title="相机校准"
        open={calOpen()}
        dirty={calDirty()}
        onToggle={() => setCalOpen((v) => !v)}
        onReset={() =>
          props.updateRecipe((d) => {
            d.calibration = {
              shadow_tint: 0,
              red: { hue: 0, sat: 0 },
              green: { hue: 0, sat: 0 },
              blue: { hue: 0, sat: 0 },
            };
          }, true)
        }
      >
        <ParameterSlider
          label="阴影色调"
          value={props.recipe.calibration.shadow_tint}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.calibration.shadow_tint = v;
            })
          }
        />
        <div class="edit-seg-full">
          <Segmented
            size="sm"
            role="radiogroup"
            label="相机校准三原色"
            value={activePrimary()}
            options={PRIMARY_OPTIONS}
            onChange={(v) => setActivePrimary(v)}
          />
        </div>
        <div class="edit-hsl-channel-head">
          <span>当前：{PRIMARY_LABELS[activePrimary()]}</span>
          <Show when={primaryDirty(activePrimary())}>
            <button
              type="button"
              class="edit-link-btn"
              onClick={() =>
                props.updateRecipe((d) => {
                  d.calibration[activePrimary()] = { hue: 0, sat: 0 };
                }, true)
              }
            >
              重置{PRIMARY_LABELS[activePrimary()]}
            </button>
          </Show>
        </div>
        <ParameterSlider
          label="色相"
          value={props.recipe.calibration[activePrimary()].hue}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.calibration[activePrimary()].hue = v;
            })
          }
        />
        <ParameterSlider
          label="饱和度"
          value={props.recipe.calibration[activePrimary()].sat}
          min={-100}
          max={100}
          onInput={(v) =>
            props.updateRecipe((d) => {
              d.calibration[activePrimary()].sat = v;
            })
          }
        />
      </EditAccordion>
    </>
  );
}
