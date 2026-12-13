import type { AssetListOptions } from './model';
import type { OverviewPick } from './overview-model';

function dimension(pick: OverviewPick) {
  const options = pick.options;
  if (options.focal_min !== undefined || options.focal_max !== undefined) return 'focal';
  if (options.iso_min !== undefined || options.iso_max !== undefined) return 'iso';
  return 'stage';
}

function partsOf(pick?: OverviewPick): OverviewPick[] {
  return pick?.parts ?? (pick ? [pick] : []);
}

function combine(parts: OverviewPick[]): OverviewPick | undefined {
  if (parts.length <= 1) return parts[0];
  return {
    label: parts.map((part) => part.label).join(' · '),
    options: Object.assign({}, ...parts.map((part) => part.options)),
    parts,
  };
}

/** The stats already describe a filtered catalog. Clicking ISO must not drop
 * the active focal length or expand an earlier four-star search to one star. */
export function addOverviewFilter(
  previous: OverviewPick | undefined,
  pick: OverviewPick,
  scope?: AssetListOptions,
) {
  const retained = partsOf(previous).filter((part) => dimension(part) !== dimension(pick));
  const { rating } = pick.options;
  if (rating !== undefined && scope?.rating !== undefined && scope.rating > rating) {
    pick = {
      label: `${scope.rating} 星及以上，未打旗`,
      options: { ...pick.options, rating: scope.rating },
    };
  }
  return combine([...retained, pick])!;
}

export function conflictsWithReview(
  state: AssetListOptions['review_state'],
  field: 'flag' | 'rating',
) {
  return !!state && (field === 'flag' || state === 'rated' || state === 'unmarked');
}

export function afterManualFilter(extra: OverviewPick | undefined, changed: 'flag' | 'rating') {
  if (!extra) return undefined;
  const kept = partsOf(extra).filter(
    ({ options }) =>
      !conflictsWithReview(options.review_state, changed) &&
      (changed === 'flag'
        ? options.flag === undefined
        : options.rating === undefined && options.rating_max === undefined),
  );
  return combine(kept);
}

export function overviewFilterChips(
  extra: OverviewPick | undefined,
  update: (pick: OverviewPick | undefined) => void,
) {
  const parts = partsOf(extra);
  return parts.map((part) => ({
    label: part.label,
    clear: () => update(combine(parts.filter((item) => item !== part))),
  }));
}
