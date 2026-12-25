import type { Crop } from '../model';
import { constrainRotatedCrop } from './crop-geometry';

export const EDIT_RECIPE_VERSION = 1 as const;

export type AspectPresetKey = 'free' | 'original' | '3:2' | '4:3' | '16:9' | '4:5' | '1:1';
export type WbMode =
  | 'as_shot'
  | 'auto'
  | 'custom'
  | 'daylight'
  | 'cloudy'
  | 'shade'
  | 'tungsten'
  | 'fluorescent'
  | 'flash';
export type EditSection =
  | 'geometry'
  | 'optics'
  | 'wb'
  | 'tone'
  | 'presence'
  | 'curve'
  | 'calibration'
  | 'color_grading'
  | 'color'
  | 'hsl'
  | 'masks'
  | 'detail'
  | 'vignette'
  | 'grain'
  | 'super_res';

export type HslColorKey =
  | 'red'
  | 'orange'
  | 'yellow'
  | 'green'
  | 'aqua'
  | 'blue'
  | 'purple'
  | 'magenta';

export interface HslChannel {
  h: number;
  s: number;
  l: number;
}

export type HslEdit = Record<HslColorKey, HslChannel>;

export const HSL_COLORS: ReadonlyArray<{
  key: HslColorKey;
  label: string;
  swatch: string;
}> = [
  { key: 'red', label: '红', swatch: '#d94848' },
  { key: 'orange', label: '橙', swatch: '#e07a32' },
  { key: 'yellow', label: '黄', swatch: '#d9b536' },
  { key: 'green', label: '绿', swatch: '#4da35c' },
  { key: 'aqua', label: '青', swatch: '#3ba3a8' },
  { key: 'blue', label: '蓝', swatch: '#4378cc' },
  { key: 'purple', label: '紫', swatch: '#7e5cc4' },
  { key: 'magenta', label: '洋红', swatch: '#c24d92' },
];

export const MAX_MASKS = 8;
export const MAX_SHAPES_PER_MASK = 4;

export type MaskShapeOp = 'add' | 'subtract' | 'intersect';

export type SemanticMaskTarget =
  | 'subject'
  | 'background'
  | 'sky'
  | 'person'
  | 'foliage'
  | 'water'
  | 'building';

export const SEMANTIC_MASK_TARGETS: ReadonlyArray<{
  value: SemanticMaskTarget;
  label: string;
}> = [
  { value: 'subject', label: '主体（AI）' },
  { value: 'background', label: '背景（AI）' },
  { value: 'sky', label: '天空（AI）' },
  { value: 'person', label: '人物（AI）' },
  { value: 'foliage', label: '植被（AI）' },
  { value: 'water', label: '水面（AI）' },
  { value: 'building', label: '建筑（AI）' },
];

export type MaskShape =
  | {
      kind: 'linear';
      op: MaskShapeOp;
      invert: boolean;
      x0: number;
      y0: number;
      x1: number;
      y1: number;
    }
  | {
      kind: 'radial';
      op: MaskShapeOp;
      invert: boolean;
      cx: number;
      cy: number;
      rx: number;
      ry: number;
      rotation: number;
      feather: number;
    }
  | {
      kind: 'luma_range';
      op: MaskShapeOp;
      invert: boolean;
      min: number;
      max: number;
      feather: number;
    }
  | {
      kind: 'color_range';
      op: MaskShapeOp;
      invert: boolean;
      hue: number;
      hue_width: number;
      min_sat: number;
      feather: number;
    }
  | {
      kind: 'semantic';
      op: MaskShapeOp;
      invert: boolean;
      target: SemanticMaskTarget;
      feather: number;
    };

export interface MaskAdjustments {
  exposure: number;
  contrast: number;
  highlights: number;
  shadows: number;
  whites: number;
  blacks: number;
  temp: number;
  tint: number;
  saturation: number;
  hue?: number;
  clarity: number;
  dehaze?: number;
  texture?: number;
}

export interface MaskLayer {
  id: string;
  name: string;
  enabled: boolean;
  invert: boolean;
  opacity: number;
  shapes: MaskShape[];
  adjustments: MaskAdjustments;
}

export type SuperResScale = 1 | 2 | 4;

export interface SuperResEdit {
  scale: SuperResScale;
}

export type CurvePoint = [number, number];
export type CurveChannel = 'rgb' | 'red' | 'green' | 'blue' | 'luma';

export interface CurveEdit {
  rgb: CurvePoint[];
  red: CurvePoint[];
  green: CurvePoint[];
  blue: CurvePoint[];
  luma?: CurvePoint[];
}

export interface GeometryEdit {
  crop?: Crop | null;
  angle: number;
  rotate_90: 0 | 90 | 180 | 270;
  flip_h: boolean;
  flip_v: boolean;
  aspect_preset?: AspectPresetKey | null;
}

export interface OpticsEdit {
  enabled: boolean;
  profile_mode: 'auto' | 'manual' | 'off';
  distortion: number;
  vignetting: number;
  tca_enabled: boolean;
}

export interface WhiteBalanceEdit {
  mode: WbMode;
  temp: number;
  tint: number;
}

export interface ToneEdit {
  exposure: number;
  contrast: number;
  highlights: number;
  shadows: number;
  whites: number;
  blacks: number;
}

export interface PresenceEdit {
  dehaze: number;
  clarity: number;
  texture: number;
  orton: number;
}

export interface CalibrationPrimary {
  hue: number;
  sat: number;
}

export interface CalibrationEdit {
  shadow_tint: number;
  red: CalibrationPrimary;
  green: CalibrationPrimary;
  blue: CalibrationPrimary;
}

export interface ColorWheel {
  hue: number;
  sat: number;
  luma: number;
}

export interface ColorGradingEdit {
  shadows: ColorWheel;
  midtones: ColorWheel;
  highlights: ColorWheel;
  balance: number;
  blending: number;
}

export interface VignetteEdit {
  amount: number;
  midpoint: number;
  roundness: number;
  feather: number;
  highlight_protect: number;
}

export interface GrainEdit {
  amount: number;
  size: number;
  roughness: number;
}

export interface ColorEdit {
  vibrance: number;
  saturation: number;
  density?: number;
}

export interface DetailEdit {
  denoise_mode: 'fast' | 'ai';
  chroma: number;
  luma: number;
  detail: number;
  sharpness: number;
  sharpness_mask: number;
}

export interface EditRecipe {
  version: 1;
  geometry: GeometryEdit;
  optics: OpticsEdit;
  wb: WhiteBalanceEdit;
  tone: ToneEdit;
  presence: PresenceEdit;
  curve: CurveEdit;
  calibration: CalibrationEdit;
  color_grading: ColorGradingEdit;
  color: ColorEdit;
  hsl: HslEdit;
  masks: MaskLayer[];
  detail: DetailEdit;
  vignette: VignetteEdit;
  grain: GrainEdit;
  super_res: SuperResEdit;
}

export interface EditSnapshot {
  id: string;
  asset_id: string;
  name: string;
  source: 'user' | 'auto' | 'ai';
  edit?: EditRecipe | null;
  created_at: string;
}

export interface EditPreset {
  id: string;
  name: string;
  category: string;
  recipe: EditRecipe;
  sections: EditSection[];
  created_at: string;
  updated_at: string;
}

export interface EditBatchSummary {
  id: string;
  label: string;
  source: 'user' | 'auto' | 'ai';
  count: number;
  undone: boolean;
  created_at: string;
}

export const WB_PRESETS: Array<{ mode: WbMode; label: string; temp: number; tint: number }> = [
  { mode: 'as_shot', label: '原片', temp: 5500, tint: 0 },
  { mode: 'daylight', label: '日光', temp: 5500, tint: 0 },
  { mode: 'cloudy', label: '阴天', temp: 6500, tint: 6 },
  { mode: 'shade', label: '阴影', temp: 7500, tint: 8 },
  { mode: 'tungsten', label: '白炽灯', temp: 3200, tint: -4 },
  { mode: 'fluorescent', label: '荧光灯', temp: 4000, tint: 18 },
  { mode: 'flash', label: '闪光灯', temp: 5600, tint: 2 },
  { mode: 'custom', label: '自定义', temp: 5500, tint: 0 },
];

export const EDIT_SECTION_LABELS: Record<EditSection, string> = {
  geometry: '裁剪与旋转',
  optics: '镜头光学',
  wb: '白平衡',
  tone: '光影色调',
  presence: '质感与氛围',
  curve: '色调曲线',
  calibration: '相机校准',
  color_grading: '色彩分级',
  color: '色彩',
  hsl: '混色器（HSL）',
  masks: '局部蒙版',
  detail: '降噪与锐化',
  vignette: '光学暗角',
  grain: '胶片颗粒',
  super_res: '超分辨率放大',
};

export const DEFAULT_SYNC_SECTIONS: EditSection[] = ['wb', 'tone', 'curve', 'color', 'hsl', 'detail'];

export interface CurvePreset {
  key: string;
  label: string;
  points: CurvePoint[];
}

export const CURVE_PRESETS: readonly CurvePreset[] = [
  { key: 'linear', label: '线性', points: [] },
  {
    key: 'soft_s',
    label: '柔和 S',
    points: [
      [0, 0],
      [0.25, 0.22],
      [0.75, 0.78],
      [1, 1],
    ],
  },
  {
    key: 'matte',
    label: '胶片抬黑',
    points: [
      [0, 0.06],
      [0.22, 0.2],
      [0.76, 0.8],
      [1, 0.96],
    ],
  },
  {
    key: 'punch',
    label: '高反差',
    points: [
      [0, 0],
      [0.24, 0.17],
      [0.76, 0.84],
      [1, 1],
    ],
  },
];

export function isCurveChannelIdentity(pts?: CurvePoint[] | null): boolean {
  if (!pts || pts.length === 0) return true;
  if (pts.length === 2) {
    return (
      Math.abs(pts[0][0]) < 1e-4 &&
      Math.abs(pts[0][1]) < 1e-4 &&
      Math.abs(pts[1][0] - 1) < 1e-4 &&
      Math.abs(pts[1][1] - 1) < 1e-4
    );
  }
  return false;
}

export function canonicalizeCurvePoints(raw?: CurvePoint[] | null): CurvePoint[] {
  if (!Array.isArray(raw) || raw.length === 0) return [];
  const cleaned: CurvePoint[] = raw
    .filter((p) => Array.isArray(p) && p.length >= 2)
    .map((p) => [
      Math.round(clampNum(p[0], 0, 1, 0) * 10_000) / 10_000,
      Math.round(clampNum(p[1], 0, 1, 0) * 10_000) / 10_000,
    ]);
  cleaned.sort((a, b) => a[0] - b[0]);
  const dedup: CurvePoint[] = [];
  for (const pt of cleaned) {
    const prev = dedup[dedup.length - 1];
    if (prev && Math.abs(pt[0] - prev[0]) < 1e-3) {
      prev[1] = pt[1];
      continue;
    }
    if (dedup.length < 16) dedup.push(pt);
  }
  if (dedup.length < 2 || isCurveChannelIdentity(dedup)) return [];
  return dedup;
}

/** Fritsch-Carlson monotone cubic Hermite spline -> 256-entry [0..1] LUT (mirrors Rust `build_curve_lut`). */
export function buildCurveLut(pts?: CurvePoint[] | null): Float32Array {
  const lut = new Float32Array(256);
  const clean = canonicalizeCurvePoints(pts);
  if (clean.length < 2) {
    for (let i = 0; i < 256; i++) lut[i] = i / 255;
    return lut;
  }
  const n = clean.length;
  const h = new Float64Array(n - 1);
  const delta = new Float64Array(n - 1);
  for (let k = 0; k < n - 1; k++) {
    h[k] = Math.max(1e-6, clean[k + 1][0] - clean[k][0]);
    delta[k] = (clean[k + 1][1] - clean[k][1]) / h[k];
  }
  const m = new Float64Array(n);
  m[0] = delta[0];
  m[n - 1] = delta[n - 2];
  for (let k = 1; k < n - 1; k++) {
    m[k] = delta[k - 1] * delta[k] <= 0 ? 0 : 0.5 * (delta[k - 1] + delta[k]);
  }
  for (let k = 0; k < n - 1; k++) {
    if (Math.abs(delta[k]) < 1e-6) {
      m[k] = 0;
      m[k + 1] = 0;
    } else {
      const a = m[k] / delta[k];
      const b = m[k + 1] / delta[k];
      const r2 = a * a + b * b;
      if (r2 > 9) {
        const tau = 3 / Math.sqrt(r2);
        m[k] = tau * a * delta[k];
        m[k + 1] = tau * b * delta[k];
      }
    }
  }
  for (let i = 0; i < 256; i++) {
    const x = i / 255;
    let y: number;
    if (x <= clean[0][0]) {
      y = clean[0][1];
    } else if (x >= clean[n - 1][0]) {
      y = clean[n - 1][1];
    } else {
      let seg = 0;
      while (seg + 1 < n - 1 && x > clean[seg + 1][0]) seg++;
      const t = Math.max(0, Math.min(1, (x - clean[seg][0]) / h[seg]));
      const t2 = t * t;
      const t3 = t2 * t;
      y =
        (2 * t3 - 3 * t2 + 1) * clean[seg][1] +
        (t3 - 2 * t2 + t) * h[seg] * m[seg] +
        (-2 * t3 + 3 * t2) * clean[seg + 1][1] +
        (t3 - t2) * h[seg] * m[seg + 1];
    }
    lut[i] = Math.max(0, Math.min(1, y));
  }
  return lut;
}

export function isCurveIdentity(c?: CurveEdit | null): boolean {
  if (!c) return true;
  return (
    isCurveChannelIdentity(c.rgb) &&
    isCurveChannelIdentity(c.red) &&
    isCurveChannelIdentity(c.green) &&
    isCurveChannelIdentity(c.blue) &&
    isCurveChannelIdentity(c.luma)
  );
}

export function defaultHslChannel(): HslChannel {
  return { h: 0, s: 0, l: 0 };
}

export function defaultHsl(): HslEdit {
  return {
    red: defaultHslChannel(),
    orange: defaultHslChannel(),
    yellow: defaultHslChannel(),
    green: defaultHslChannel(),
    aqua: defaultHslChannel(),
    blue: defaultHslChannel(),
    purple: defaultHslChannel(),
    magenta: defaultHslChannel(),
  };
}

export function defaultMaskAdjustments(): MaskAdjustments {
  return {
    exposure: 0,
    contrast: 0,
    highlights: 0,
    shadows: 0,
    whites: 0,
    blacks: 0,
    temp: 0,
    tint: 0,
    saturation: 0,
    hue: 0,
    clarity: 0,
    dehaze: 0,
    texture: 0,
  };
}

export function defaultMaskShape(kind: MaskShape['kind'], op: MaskShapeOp = 'add'): MaskShape {
  if (kind === 'linear') {
    return { kind: 'linear', op, invert: false, x0: 0.5, y0: 0.9, x1: 0.5, y1: 0.4 };
  }
  if (kind === 'radial') {
    return { kind: 'radial', op, invert: false, cx: 0.5, cy: 0.5, rx: 0.28, ry: 0.28, rotation: 0, feather: 50 };
  }
  if (kind === 'luma_range') {
    return { kind: 'luma_range', op, invert: false, min: 0.0, max: 0.45, feather: 0.15 };
  }
  if (kind === 'semantic') {
    return { kind: 'semantic', op, invert: false, target: 'subject', feather: 0.15 };
  }
  return { kind: 'color_range', op, invert: false, hue: 0, hue_width: 30, min_sat: 0.12, feather: 0.35 };
}

export function createMaskLayer(kind: MaskShape['kind'], existingCount: number): MaskLayer {
  const labels: Record<MaskShape['kind'], string> = {
    linear: '线性渐变',
    radial: '径向渐变',
    luma_range: '亮度范围',
    color_range: '颜色范围',
    semantic: 'AI 语义蒙版',
  };
  return {
    id: `m${Date.now().toString(36)}_${existingCount + 1}`,
    name: `${labels[kind]} ${existingCount + 1}`,
    enabled: true,
    invert: false,
    opacity: 100,
    shapes: [defaultMaskShape(kind, 'add')],
    adjustments: defaultMaskAdjustments(),
  };
}

function normalizeMaskShape(raw: Partial<MaskShape> | null | undefined): MaskShape | null {
  if (!raw || typeof raw !== 'object' || !raw.kind) return null;
  const op: MaskShapeOp =
    raw.op === 'subtract' || raw.op === 'intersect' ? raw.op : 'add';
  const invert = Boolean(raw.invert);
  const round4 = (v: number) => Math.round(v * 10_000) / 10_000;
  if (raw.kind === 'linear') {
    return {
      kind: 'linear',
      op,
      invert,
      x0: round4(clampNum(raw.x0, -1, 2, 0.5)),
      y0: round4(clampNum(raw.y0, -1, 2, 0.9)),
      x1: round4(clampNum(raw.x1, -1, 2, 0.5)),
      y1: round4(clampNum(raw.y1, -1, 2, 0.4)),
    };
  }
  if (raw.kind === 'radial') {
    return {
      kind: 'radial',
      op,
      invert,
      cx: round4(clampNum(raw.cx, -0.5, 1.5, 0.5)),
      cy: round4(clampNum(raw.cy, -0.5, 1.5, 0.5)),
      rx: round4(clampNum(raw.rx, 0.005, 2, 0.28)),
      ry: round4(clampNum(raw.ry, 0.005, 2, 0.28)),
      rotation: Math.round(clampNum(raw.rotation, -180, 180, 0) * 100) / 100,
      feather: Math.round(clampNum(raw.feather, 0, 100, 50) * 100) / 100,
    };
  }
  if (raw.kind === 'luma_range') {
    const mn = round4(clampNum(raw.min, 0, 1, 0));
    const mx = round4(Math.max(mn, clampNum(raw.max, 0, 1, 0.45)));
    return {
      kind: 'luma_range',
      op,
      invert,
      min: mn,
      max: mx,
      feather: round4(clampNum(raw.feather, 0, 0.5, 0.15)),
    };
  }
  if (raw.kind === 'color_range') {
    const hRaw = clampNum(raw.hue, -360, 720, 0);
    const hue = Math.round((((hRaw % 360) + 360) % 360) * 100) / 100;
    return {
      kind: 'color_range',
      op,
      invert,
      hue,
      hue_width: Math.round(clampNum(raw.hue_width, 5, 180, 30) * 100) / 100,
      min_sat: round4(clampNum(raw.min_sat, 0, 1, 0.12)),
      feather: round4(clampNum(raw.feather, 0, 1, 0.35)),
    };
  }
  if (raw.kind === 'semantic') {
    const validTargets = new Set<SemanticMaskTarget>([
      'subject',
      'background',
      'sky',
      'person',
      'foliage',
      'water',
      'building',
    ]);
    const rawTarget = String(raw.target ?? '').trim().toLowerCase() as SemanticMaskTarget;
    const target: SemanticMaskTarget = validTargets.has(rawTarget) ? rawTarget : 'subject';
    return {
      kind: 'semantic',
      op,
      invert,
      target,
      feather: round4(clampNum(raw.feather, 0, 1, 0.15)),
    };
  }
  return null;
}

function normalizeMaskLayer(raw: Partial<MaskLayer> | null | undefined, idx: number): MaskLayer | null {
  if (!raw || typeof raw !== 'object') return null;
  const shapes = Array.isArray(raw.shapes)
    ? raw.shapes
        .map((s) => normalizeMaskShape(s))
        .filter((s): s is MaskShape => s !== null)
        .slice(0, MAX_SHAPES_PER_MASK)
    : [];
  if (shapes.length === 0) return null;
  const adj = raw.adjustments;
  return {
    id: (raw.id && String(raw.id).trim()) || `m${idx + 1}`,
    name: (raw.name && String(raw.name).trim().slice(0, 64)) || `蒙版 ${idx + 1}`,
    enabled: raw.enabled !== false,
    invert: Boolean(raw.invert),
    opacity: Math.round(clampNum(raw.opacity, 0, 100, 100) * 100) / 100,
    shapes,
    adjustments: {
      exposure: clampNum(adj?.exposure, -4, 4, 0),
      contrast: clampNum(adj?.contrast, -100, 100, 0),
      highlights: clampNum(adj?.highlights, -100, 100, 0),
      shadows: clampNum(adj?.shadows, -100, 100, 0),
      whites: clampNum(adj?.whites, -100, 100, 0),
      blacks: clampNum(adj?.blacks, -100, 100, 0),
      temp: clampNum(adj?.temp, -100, 100, 0),
      tint: clampNum(adj?.tint, -100, 100, 0),
      saturation: clampNum(adj?.saturation, -100, 100, 0),
      hue: clampNum(adj?.hue, -180, 180, 0),
      clarity: clampNum(adj?.clarity, -100, 100, 0),
      dehaze: clampNum(adj?.dehaze, -100, 100, 0),
      texture: clampNum(adj?.texture, -100, 100, 0),
    },
  };
}

export function defaultCalibration(): CalibrationEdit {
  return {
    shadow_tint: 0,
    red: { hue: 0, sat: 0 },
    green: { hue: 0, sat: 0 },
    blue: { hue: 0, sat: 0 },
  };
}

export function defaultColorWheel(): ColorWheel {
  return { hue: 0, sat: 0, luma: 0 };
}

export function defaultColorGrading(): ColorGradingEdit {
  return {
    shadows: defaultColorWheel(),
    midtones: defaultColorWheel(),
    highlights: defaultColorWheel(),
    balance: 0,
    blending: 50,
  };
}

export function defaultRecipe(): EditRecipe {
  return {
    version: 1,
    geometry: {
      crop: null,
      angle: 0,
      rotate_90: 0,
      flip_h: false,
      flip_v: false,
      aspect_preset: null,
    },
    optics: {
      enabled: false,
      profile_mode: 'auto',
      distortion: 0,
      vignetting: 0,
      tca_enabled: false,
    },
    wb: {
      mode: 'as_shot',
      temp: 5500,
      tint: 0,
    },
    tone: {
      exposure: 0,
      contrast: 0,
      highlights: 0,
      shadows: 0,
      whites: 0,
      blacks: 0,
    },
    presence: {
      dehaze: 0,
      clarity: 0,
      texture: 0,
      orton: 0,
    },
    curve: {
      rgb: [],
      red: [],
      green: [],
      blue: [],
      luma: [],
    },
    calibration: defaultCalibration(),
    color_grading: defaultColorGrading(),
    color: {
      vibrance: 0,
      saturation: 0,
      density: 0,
    },
    hsl: defaultHsl(),
    masks: [],
    detail: {
      denoise_mode: 'fast',
      chroma: 0,
      luma: 0,
      detail: 50,
      sharpness: 0,
      sharpness_mask: 0,
    },
    vignette: {
      amount: 0,
      midpoint: 50,
      roundness: 0,
      feather: 50,
      highlight_protect: 50,
    },
    grain: {
      amount: 0,
      size: 25,
      roughness: 50,
    },
    super_res: {
      scale: 1,
    },
  };
}

export function normalizeRecipe(
  raw?: Partial<EditRecipe> | null,
  fallbackCrop?: Crop | null,
): EditRecipe {
  const base = defaultRecipe();
  if (!raw) {
    if (fallbackCrop && !isFullCrop(fallbackCrop)) {
      base.geometry.crop = { ...fallbackCrop };
    }
    return base;
  }
  const g = raw.geometry;
  const cropCandidate = g?.crop ?? fallbackCrop ?? null;
  const crop = cropCandidate && !isFullCrop(cropCandidate) ? { ...cropCandidate } : null;
  const rotRaw = Number(g?.rotate_90 ?? 0);
  const rotate_90 = (
    rotRaw === 90 || rotRaw === 180 || rotRaw === 270 ? rotRaw : 0
  ) as 0 | 90 | 180 | 270;
  const angleRaw = Number(g?.angle ?? 0);
  const angle = Math.abs(angleRaw) < 1e-4 ? 0 : Math.max(-45, Math.min(45, angleRaw));
  return {
    version: 1,
    geometry: {
      crop,
      angle,
      rotate_90,
      flip_h: Boolean(g?.flip_h),
      flip_v: Boolean(g?.flip_v),
      aspect_preset: g?.aspect_preset ?? null,
    },
    optics: {
      enabled: Boolean(raw.optics?.enabled),
      profile_mode: raw.optics?.profile_mode ?? 'auto',
      distortion: clampNum(raw.optics?.distortion, -100, 100, 0),
      vignetting: clampNum(raw.optics?.vignetting, -100, 100, 0),
      tca_enabled: Boolean(raw.optics?.tca_enabled),
    },
    wb: {
      mode: raw.wb?.mode ?? 'as_shot',
      temp: clampNum(raw.wb?.temp, 2000, 20000, 5500),
      tint: clampNum(raw.wb?.tint, -150, 150, 0),
    },
    tone: {
      exposure: clampNum(raw.tone?.exposure, -5, 5, 0),
      contrast: clampNum(raw.tone?.contrast, -100, 100, 0),
      highlights: clampNum(raw.tone?.highlights, -100, 100, 0),
      shadows: clampNum(raw.tone?.shadows, -100, 100, 0),
      whites: clampNum(raw.tone?.whites, -100, 100, 0),
      blacks: clampNum(raw.tone?.blacks, -100, 100, 0),
    },
    presence: {
      dehaze: clampNum(raw.presence?.dehaze, -100, 100, 0),
      clarity: clampNum(raw.presence?.clarity, -100, 100, 0),
      texture: clampNum(raw.presence?.texture, -100, 100, 0),
      orton: clampNum(raw.presence?.orton, 0, 100, 0),
    },
    curve: {
      rgb: canonicalizeCurvePoints(raw.curve?.rgb),
      red: canonicalizeCurvePoints(raw.curve?.red),
      green: canonicalizeCurvePoints(raw.curve?.green),
      blue: canonicalizeCurvePoints(raw.curve?.blue),
      luma: canonicalizeCurvePoints(raw.curve?.luma),
    },
    calibration: {
      shadow_tint: clampNum(raw.calibration?.shadow_tint, -100, 100, 0),
      red: {
        hue: clampNum(raw.calibration?.red?.hue, -100, 100, 0),
        sat: clampNum(raw.calibration?.red?.sat, -100, 100, 0),
      },
      green: {
        hue: clampNum(raw.calibration?.green?.hue, -100, 100, 0),
        sat: clampNum(raw.calibration?.green?.sat, -100, 100, 0),
      },
      blue: {
        hue: clampNum(raw.calibration?.blue?.hue, -100, 100, 0),
        sat: clampNum(raw.calibration?.blue?.sat, -100, 100, 0),
      },
    },
    color_grading: (() => {
      const normWheel = (w?: Partial<ColorWheel> | null): ColorWheel => {
        const sat = clampNum(w?.sat, 0, 100, 0);
        const luma = clampNum(w?.luma, -100, 100, 0);
        const hueRaw = clampNum(w?.hue, -360, 720, 0);
        const hue = sat > 1e-4 ? ((hueRaw % 360) + 360) % 360 : 0;
        return { hue, sat, luma };
      };
      const shadows = normWheel(raw.color_grading?.shadows);
      const midtones = normWheel(raw.color_grading?.midtones);
      const highlights = normWheel(raw.color_grading?.highlights);
      return {
        shadows,
        midtones,
        highlights,
        balance: clampNum(raw.color_grading?.balance, -100, 100, 0),
        blending: clampNum(raw.color_grading?.blending, 0, 100, 50),
      };
    })(),
    color: {
      vibrance: clampNum(raw.color?.vibrance, -100, 100, 0),
      saturation: clampNum(raw.color?.saturation, -100, 100, 0),
      density: clampNum(raw.color?.density, -100, 100, 0),
    },
    hsl: (() => {
      const h = defaultHsl();
      for (const { key } of HSL_COLORS) {
        const src = raw.hsl?.[key];
        if (src) {
          h[key] = {
            h: clampNum(src.h, -100, 100, 0),
            s: clampNum(src.s, -100, 100, 0),
            l: clampNum(src.l, -100, 100, 0),
          };
        }
      }
      return h;
    })(),
    masks: Array.isArray(raw.masks)
      ? raw.masks
          .map((m, idx) => normalizeMaskLayer(m, idx))
          .filter((m): m is MaskLayer => m !== null)
          .slice(0, MAX_MASKS)
      : [],
    detail: (() => {
      const chroma = clampNum(raw.detail?.chroma, 0, 100, 0);
      const luma = clampNum(raw.detail?.luma, 0, 100, 0);
      const requestedAi =
        raw.detail?.denoise_mode === 'ai' || (raw.detail?.denoise_mode as string) === 'ai_hq';
      return {
        // Mirror backend `DetailEdit::canonicalize()`: 0/0 denoise collapses back to `'fast'`.
        denoise_mode: requestedAi && (chroma > 0 || luma > 0) ? ('ai' as const) : ('fast' as const),
        chroma,
        luma,
        detail: clampNum(raw.detail?.detail, 0, 100, 50),
        sharpness: clampNum(raw.detail?.sharpness, 0, 100, 0),
        sharpness_mask: clampNum(raw.detail?.sharpness_mask, 0, 100, 0),
      };
    })(),
    vignette: {
      amount: clampNum(raw.vignette?.amount, -100, 100, 0),
      midpoint: clampNum(raw.vignette?.midpoint, 0, 100, 50),
      roundness: clampNum(raw.vignette?.roundness, -100, 100, 0),
      feather: clampNum(raw.vignette?.feather, 0, 100, 50),
      highlight_protect: clampNum(raw.vignette?.highlight_protect, 0, 100, 50),
    },
    grain: {
      amount: clampNum(raw.grain?.amount, 0, 100, 0),
      size: clampNum(raw.grain?.size, 10, 100, 25),
      roughness: clampNum(raw.grain?.roughness, 0, 100, 50),
    },
    super_res: (() => {
      const s = Number(raw.super_res?.scale ?? 1);
      return {
        scale: (s === 2 || s === 4 ? s : 1) as SuperResScale,
      };
    })(),
  };
}

export function cloneRecipe(recipe: EditRecipe): EditRecipe {
  return normalizeRecipe(recipe);
}

export function isFullCrop(crop?: Crop | null): boolean {
  if (!crop) return true;
  return (
    crop.x <= 1e-6 &&
    crop.y <= 1e-6 &&
    crop.width >= 1 - 1e-6 &&
    crop.height >= 1 - 1e-6
  );
}

export function isGeometryIdentity(g: GeometryEdit): boolean {
  return isFullCrop(g.crop) && Math.abs(g.angle) < 1e-4 && g.rotate_90 === 0 && !g.flip_h && !g.flip_v;
}

export function isOpticsIdentity(o: OpticsEdit): boolean {
  return !o.enabled && Math.abs(o.distortion) < 1e-4 && Math.abs(o.vignetting) < 1e-4 && !o.tca_enabled;
}

export function isWbIdentity(wb: WhiteBalanceEdit): boolean {
  return wb.mode === 'as_shot' && Math.abs(wb.temp - 5500) < 1e-3 && Math.abs(wb.tint) < 1e-3;
}

export function isToneIdentity(t: ToneEdit): boolean {
  return (
    Math.abs(t.exposure) < 1e-4 &&
    Math.abs(t.contrast) < 1e-4 &&
    Math.abs(t.highlights) < 1e-4 &&
    Math.abs(t.shadows) < 1e-4 &&
    Math.abs(t.whites) < 1e-4 &&
    Math.abs(t.blacks) < 1e-4
  );
}

export function isPresenceIdentity(p?: PresenceEdit | null): boolean {
  if (!p) return true;
  return (
    Math.abs(p.dehaze) < 1e-4 &&
    Math.abs(p.clarity) < 1e-4 &&
    Math.abs(p.texture) < 1e-4 &&
    Math.abs(p.orton) < 1e-4
  );
}

export function isCalibrationIdentity(c?: CalibrationEdit | null): boolean {
  if (!c) return true;
  return (
    Math.abs(c.shadow_tint) < 1e-4 &&
    Math.abs(c.red.hue) < 1e-4 &&
    Math.abs(c.red.sat) < 1e-4 &&
    Math.abs(c.green.hue) < 1e-4 &&
    Math.abs(c.green.sat) < 1e-4 &&
    Math.abs(c.blue.hue) < 1e-4 &&
    Math.abs(c.blue.sat) < 1e-4
  );
}

export function isColorWheelIdentity(w?: ColorWheel | null): boolean {
  if (!w) return true;
  return Math.abs(w.sat) < 1e-4 && Math.abs(w.luma) < 1e-4;
}

export function isColorGradingIdentity(cg?: ColorGradingEdit | null): boolean {
  if (!cg) return true;
  return (
    isColorWheelIdentity(cg.shadows) &&
    isColorWheelIdentity(cg.midtones) &&
    isColorWheelIdentity(cg.highlights)
  );
}

export function isVignetteIdentity(v?: VignetteEdit | null): boolean {
  return !v || Math.abs(v.amount) < 1e-4;
}

export function isGrainIdentity(g?: GrainEdit | null): boolean {
  return !g || g.amount < 1e-4;
}

export function isColorIdentity(c: ColorEdit): boolean {
  return (
    Math.abs(c.vibrance) < 1e-4 &&
    Math.abs(c.saturation) < 1e-4 &&
    Math.abs(c.density ?? 0) < 1e-4
  );
}

export function isHslChannelIdentity(ch?: HslChannel | null): boolean {
  if (!ch) return true;
  return Math.abs(ch.h) < 1e-4 && Math.abs(ch.s) < 1e-4 && Math.abs(ch.l) < 1e-4;
}

export function isHslIdentity(hsl?: HslEdit | null): boolean {
  if (!hsl) return true;
  return HSL_COLORS.every(({ key }) => isHslChannelIdentity(hsl[key]));
}

export function isMaskAdjustmentsIdentity(adj?: MaskAdjustments | null): boolean {
  if (!adj) return true;
  return (
    Math.abs(adj.exposure) < 1e-4 &&
    Math.abs(adj.contrast) < 1e-4 &&
    Math.abs(adj.highlights) < 1e-4 &&
    Math.abs(adj.shadows) < 1e-4 &&
    Math.abs(adj.whites) < 1e-4 &&
    Math.abs(adj.blacks) < 1e-4 &&
    Math.abs(adj.temp) < 1e-4 &&
    Math.abs(adj.tint) < 1e-4 &&
    Math.abs(adj.saturation) < 1e-4 &&
    Math.abs(adj.hue ?? 0) < 1e-4 &&
    Math.abs(adj.clarity) < 1e-4 &&
    Math.abs(adj.dehaze ?? 0) < 1e-4 &&
    Math.abs(adj.texture ?? 0) < 1e-4
  );
}

export function hasActiveMasks(masks?: MaskLayer[] | null): boolean {
  if (!masks || masks.length === 0) return false;
  return masks.some(
    (m) => m.enabled && m.shapes.length > 0 && m.opacity > 1e-4 && !isMaskAdjustmentsIdentity(m.adjustments),
  );
}

export function isDetailIdentity(d: DetailEdit): boolean {
  return d.chroma < 1e-4 && d.luma < 1e-4 && d.sharpness < 1e-4;
}

export function isSuperResIdentity(sr?: SuperResEdit | null): boolean {
  return !sr || sr.scale === 1;
}

export function computeSuperResExportDims(
  dims: { width?: number; height?: number } | undefined,
  recipe: EditRecipe,
): { width: number; height: number } | undefined {
  const s = recipe.super_res.scale;
  if (s <= 1 || !dims?.width || !dims?.height) return undefined;
  const rot = recipe.geometry.rotate_90;
  const swapped = rot === 90 || rot === 270;
  const baseW = (swapped ? dims.height : dims.width) * s;
  const baseH = (swapped ? dims.width : dims.height) * s;
  const c = recipe.geometry.crop;
  return c
    ? {
        width: Math.max(1, Math.round(baseW * c.width)),
        height: Math.max(1, Math.round(baseH * c.height)),
      }
    : { width: baseW, height: baseH };
}

export function isIdentityRecipe(recipe?: Partial<EditRecipe> | null): boolean {
  if (!recipe) return true;
  const r = normalizeRecipe(recipe);
  return (
    isGeometryIdentity(r.geometry) &&
    isOpticsIdentity(r.optics) &&
    isWbIdentity(r.wb) &&
    isToneIdentity(r.tone) &&
    isPresenceIdentity(r.presence) &&
    isCurveIdentity(r.curve) &&
    isCalibrationIdentity(r.calibration) &&
    isColorGradingIdentity(r.color_grading) &&
    isColorIdentity(r.color) &&
    isHslIdentity(r.hsl) &&
    r.masks.length === 0 &&
    isDetailIdentity(r.detail) &&
    isVignetteIdentity(r.vignette) &&
    isGrainIdentity(r.grain) &&
    isSuperResIdentity(r.super_res)
  );
}

export function hasNonCropEdits(recipe?: Partial<EditRecipe> | null): boolean {
  if (!recipe) return false;
  const r = normalizeRecipe(recipe);
  return (
    Math.abs(r.geometry.angle) >= 1e-4 ||
    r.geometry.rotate_90 !== 0 ||
    r.geometry.flip_h ||
    r.geometry.flip_v ||
    !isOpticsIdentity(r.optics) ||
    !isWbIdentity(r.wb) ||
    !isToneIdentity(r.tone) ||
    !isPresenceIdentity(r.presence) ||
    !isCurveIdentity(r.curve) ||
    !isCalibrationIdentity(r.calibration) ||
    !isColorGradingIdentity(r.color_grading) ||
    !isColorIdentity(r.color) ||
    !isHslIdentity(r.hsl) ||
    hasActiveMasks(r.masks) ||
    !isDetailIdentity(r.detail) ||
    !isVignetteIdentity(r.vignette) ||
    !isGrainIdentity(r.grain) ||
    !isSuperResIdentity(r.super_res)
  );
}

export function extractSections(
  recipe: Partial<EditRecipe> | EditRecipe,
  sections: EditSection[],
): EditRecipe {
  const src = normalizeRecipe(recipe);
  const out = defaultRecipe();
  for (const s of sections) {
    if (s === 'geometry') out.geometry = { ...src.geometry, crop: src.geometry.crop ? { ...src.geometry.crop } : null };
    else if (s === 'optics') out.optics = { ...src.optics };
    else if (s === 'wb') out.wb = { ...src.wb };
    else if (s === 'tone') out.tone = { ...src.tone };
    else if (s === 'presence') out.presence = { ...src.presence };
    else if (s === 'curve') {
      out.curve = {
        rgb: src.curve.rgb.map((p) => [p[0], p[1]]),
        red: src.curve.red.map((p) => [p[0], p[1]]),
        green: src.curve.green.map((p) => [p[0], p[1]]),
        blue: src.curve.blue.map((p) => [p[0], p[1]]),
        luma: (src.curve.luma ?? []).map((p) => [p[0], p[1]]),
      };
    } else if (s === 'calibration') {
      out.calibration = {
        shadow_tint: src.calibration.shadow_tint,
        red: { ...src.calibration.red },
        green: { ...src.calibration.green },
        blue: { ...src.calibration.blue },
      };
    } else if (s === 'color_grading') {
      out.color_grading = {
        shadows: { ...src.color_grading.shadows },
        midtones: { ...src.color_grading.midtones },
        highlights: { ...src.color_grading.highlights },
        balance: src.color_grading.balance,
        blending: src.color_grading.blending,
      };
    } else if (s === 'color') out.color = { ...src.color };
    else if (s === 'hsl') out.hsl = normalizeRecipe({ hsl: src.hsl }).hsl;
    else if (s === 'masks') out.masks = normalizeRecipe({ masks: src.masks }).masks;
    else if (s === 'detail') out.detail = { ...src.detail };
    else if (s === 'vignette') out.vignette = { ...src.vignette };
    else if (s === 'grain') out.grain = { ...src.grain };
    else if (s === 'super_res') out.super_res = { ...src.super_res };
  }
  return out;
}

export function applySections(
  target: Partial<EditRecipe> | EditRecipe,
  source: Partial<EditRecipe> | EditRecipe,
  sections: EditSection[],
): EditRecipe {
  const next = normalizeRecipe(target);
  const src = normalizeRecipe(source);
  for (const s of sections) {
    if (s === 'geometry') next.geometry = { ...src.geometry, crop: src.geometry.crop ? { ...src.geometry.crop } : null };
    else if (s === 'optics') next.optics = { ...src.optics };
    else if (s === 'wb') next.wb = { ...src.wb };
    else if (s === 'tone') next.tone = { ...src.tone };
    else if (s === 'presence') next.presence = { ...src.presence };
    else if (s === 'curve') {
      next.curve = {
        rgb: src.curve.rgb.map((p) => [p[0], p[1]]),
        red: src.curve.red.map((p) => [p[0], p[1]]),
        green: src.curve.green.map((p) => [p[0], p[1]]),
        blue: src.curve.blue.map((p) => [p[0], p[1]]),
        luma: (src.curve.luma ?? []).map((p) => [p[0], p[1]]),
      };
    } else if (s === 'calibration') {
      next.calibration = {
        shadow_tint: src.calibration.shadow_tint,
        red: { ...src.calibration.red },
        green: { ...src.calibration.green },
        blue: { ...src.calibration.blue },
      };
    } else if (s === 'color_grading') {
      next.color_grading = {
        shadows: { ...src.color_grading.shadows },
        midtones: { ...src.color_grading.midtones },
        highlights: { ...src.color_grading.highlights },
        balance: src.color_grading.balance,
        blending: src.color_grading.blending,
      };
    } else if (s === 'color') next.color = { ...src.color };
    else if (s === 'hsl') next.hsl = normalizeRecipe({ hsl: src.hsl }).hsl;
    else if (s === 'masks') next.masks = normalizeRecipe({ masks: src.masks }).masks;
    else if (s === 'detail') next.detail = { ...src.detail };
    else if (s === 'vignette') next.vignette = { ...src.vignette };
    else if (s === 'grain') next.grain = { ...src.grain };
    else if (s === 'super_res') next.super_res = { ...src.super_res };
  }
  return normalizeRecipe(next);
}

export function resetSections(target: EditRecipe, sections: EditSection[]): EditRecipe {
  return applySections(target, defaultRecipe(), sections);
}

export function serializeRecipeForApi(recipe: EditRecipe): EditRecipe | null {
  const norm = normalizeRecipe(recipe);
  return isIdentityRecipe(norm) ? null : norm;
}

export function recipesEqual(a?: EditRecipe | null, b?: EditRecipe | null): boolean {
  return JSON.stringify(serializeRecipeForApi(normalizeRecipe(a))) === JSON.stringify(serializeRecipeForApi(normalizeRecipe(b)));
}

/** Computes temperature & tint delta from a sampled sRGB neutral pixel `[r, g, b]` in `0..255`. */
export function wbFromSampledRgb(r8: number, g8: number, b8: number): { temp: number; tint: number } {
  const toLin = (u: number) => (u <= 0.04045 ? u / 12.92 : Math.pow((u + 0.055) / 1.055, 2.4));
  const r = Math.max(0.01, toLin(r8 / 255));
  const g = Math.max(0.01, toLin(g8 / 255));
  const b = Math.max(0.01, toLin(b8 / 255));
  // We want multipliers gain_r * r == gain_g * g == gain_b * b.
  // Inverse of wb_linear_gains: log2(gain_r / gain_b) = warm * 1.10 -> warm = log2(b / r) / 1.10
  const warm = Math.max(-1.2, Math.min(1.2, Math.log2(b / r) / 1.1));
  const miredRef = 1_000_000 / 5500;
  const miredTarget = Math.max(50, Math.min(500, miredRef - warm * 140));
  const temp = Math.round(Math.max(2000, Math.min(20000, 1_000_000 / miredTarget)));
  // Green vs magenta: log2(gain_rb / gain_g) = tintNorm * 0.56 -> tintNorm = log2(g / sqrt(r*b)) / 0.56
  const tintNorm = Math.max(-1, Math.min(1, Math.log2(g / Math.sqrt(r * b)) / 0.56));
  const tint = Math.round(tintNorm * 150);
  return { temp, tint };
}

/** Shared in-app recipe clipboard (works across Viewer & BatchDock without needing system clipboard permissions). */
const CLIPBOARD_KEY = 'lumen.edit.clipboard.v1';
export const RECIPE_CLIPBOARD_EVENT = 'lumen:recipe-clipboard-changed';

export interface RecipeClipboardPayload {
  recipe: EditRecipe;
  sections: EditSection[];
  sourceFilename?: string;
}

export function activeRecipeSections(raw: EditRecipe): EditSection[] {
  const r = normalizeRecipe(raw);
  const out: EditSection[] = [];
  if (r.geometry.crop || Math.abs(r.geometry.angle) > 0.01 || r.geometry.rotate_90 !== 0 || r.geometry.flip_h || r.geometry.flip_v)
    out.push('geometry');
  if (r.wb.mode !== 'as_shot' || Math.abs(r.wb.temp - 5500) > 1 || Math.abs(r.wb.tint) > 0.5)
    out.push('wb');
  if (
    Math.abs(r.tone.exposure) > 0.005 ||
    Math.abs(r.tone.contrast) > 0.5 ||
    Math.abs(r.tone.highlights) > 0.5 ||
    Math.abs(r.tone.shadows) > 0.5 ||
    Math.abs(r.tone.whites) > 0.5 ||
    Math.abs(r.tone.blacks) > 0.5
  )
    out.push('tone');
  if (!isPresenceIdentity(r.presence)) out.push('presence');
  if (!isCurveIdentity(r.curve)) out.push('curve');
  if (!isCalibrationIdentity(r.calibration)) out.push('calibration');
  if (!isColorGradingIdentity(r.color_grading)) out.push('color_grading');
  if (Math.abs(r.color.vibrance) > 0.5 || Math.abs(r.color.saturation) > 0.5 || Math.abs(r.color.density ?? 0) > 0.5) out.push('color');
  if (!isHslIdentity(r.hsl)) out.push('hsl');
  if (r.masks.length > 0) out.push('masks');
  if (r.detail.chroma > 0.5 || r.detail.luma > 0.5 || r.detail.sharpness > 0.5) out.push('detail');
  if (!isVignetteIdentity(r.vignette)) out.push('vignette');
  if (!isGrainIdentity(r.grain)) out.push('grain');
  if (r.optics.enabled && (r.optics.tca_enabled || Math.abs(r.optics.distortion) > 0.5 || Math.abs(r.optics.vignetting) > 0.5))
    out.push('optics');
  if (r.super_res.scale > 1) out.push('super_res');
  return out;
}

export function writeRecipeClipboard(payload: RecipeClipboardPayload): void {
  try {
    localStorage.setItem(CLIPBOARD_KEY, JSON.stringify(payload));
    if (typeof window !== 'undefined') window.dispatchEvent(new Event(RECIPE_CLIPBOARD_EVENT));
  } catch {
    /* ignore storage quota errors */
  }
}

export function clearRecipeClipboard(): void {
  try {
    localStorage.removeItem(CLIPBOARD_KEY);
    if (typeof window !== 'undefined') window.dispatchEvent(new Event(RECIPE_CLIPBOARD_EVENT));
  } catch {
    /* ignore */
  }
}

export function readRecipeClipboard(): RecipeClipboardPayload | null {
  try {
    const raw = localStorage.getItem(CLIPBOARD_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as RecipeClipboardPayload;
    if (!parsed?.recipe) return null;
    return {
      recipe: normalizeRecipe(parsed.recipe),
      sections: Array.isArray(parsed.sections) && parsed.sections.length
        ? parsed.sections
        : DEFAULT_SYNC_SECTIONS,
      sourceFilename: parsed.sourceFilename,
    };
  } catch {
    return null;
  }
}

function clampNum(value: unknown, min: number, max: number, fallback: number): number {
  if (value === null || value === undefined || value === '') return fallback;
  const n = typeof value === 'number' ? value : Number(value);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

export type AutoStyle = 'natural' | 'vivid' | 'portrait';

export interface LensProfileMatch {
  profile_id: string;
  display_name: string;
  source: string;
  focal_mm?: number | null;
  distortion_k1: number;
  vignetting_k: number;
  tca_recommended: boolean;
  auto_apply_recommended: boolean;
  skip_reason?: string | null;
}

export interface OpticalAnalysisSummary {
  analyzed_width: number;
  analyzed_height: number;
  mean_luma: number;
  is_night_scene: boolean;
  skin_ratio: number;
  sigma_luma: number;
  sigma_chroma: number;
  effective_iso: number;
  auto_level: {
    angle_deg: number;
    confidence: number;
    applied: boolean;
    reason?: string | null;
  };
  auto_wb: {
    temp: number;
    tint: number;
    confidence: number;
    ambient_protected: boolean;
  };
  lens_profile?: LensProfileMatch | null;
}

export interface AutoEditResult {
  id: string;
  applied: boolean;
  recipe: EditRecipe;
  applied_actions: string[];
  skipped: Record<string, string>;
  optical?: OpticalAnalysisSummary | null;
}

/** Smoothly blends between `base` and `target` recipes for 60fps Auto Strength scaling (`factor` in `0..1`). */
export function blendRecipes(
  baseRaw: Partial<EditRecipe> | EditRecipe | null | undefined,
  targetRaw: Partial<EditRecipe> | EditRecipe | null | undefined,
  factor: number,
  imageAspect = 1.5,
): EditRecipe {
  const base = normalizeRecipe(baseRaw);
  const target = normalizeRecipe(targetRaw);
  const t = Math.max(0, Math.min(1, factor));
  const lerp = (a: number, b: number) => a + (b - a) * t;
  const angle = Math.round(lerp(base.geometry.angle, target.geometry.angle) * 10) / 10;
  let crop = t >= 0.05 ? target.geometry.crop : base.geometry.crop;
  if (Math.abs(angle) > 0.01) {
    const rot = target.geometry.rotate_90 ?? base.geometry.rotate_90 ?? 0;
    const safeAspect = rot === 90 || rot === 270 ? 1 / Math.max(0.05, imageAspect) : Math.max(0.05, imageAspect);
    const constrained = constrainRotatedCrop(
      crop ?? { x: 0, y: 0, width: 1, height: 1 },
      angle,
      safeAspect,
    );
    crop = isFullCrop(constrained) ? null : constrained;
  }
  const temp = Math.round(lerp(base.wb.temp, target.wb.temp) / 10) * 10;
  const tint = Math.round(lerp(base.wb.tint, target.wb.tint));
  return normalizeRecipe({
    version: 1,
    geometry: {
      ...base.geometry,
      ...target.geometry,
      angle,
      crop: crop ? { ...crop } : null,
    },
    optics: {
      ...target.optics,
      enabled: t >= 0.05 ? target.optics.enabled : base.optics.enabled,
      distortion: Math.round(lerp(base.optics.distortion, target.optics.distortion) * 10) / 10,
      vignetting: Math.round(lerp(base.optics.vignetting, target.optics.vignetting) * 10) / 10,
      tca_enabled: t >= 0.25 ? target.optics.tca_enabled : base.optics.tca_enabled,
    },
    wb: {
      mode: Math.abs(temp - 5500) < 15 && Math.abs(tint) < 1 ? 'as_shot' : 'custom',
      temp,
      tint,
    },
    tone: {
      exposure: Math.round(lerp(base.tone.exposure, target.tone.exposure) * 100) / 100,
      contrast: Math.round(lerp(base.tone.contrast, target.tone.contrast)),
      highlights: Math.round(lerp(base.tone.highlights, target.tone.highlights)),
      shadows: Math.round(lerp(base.tone.shadows, target.tone.shadows)),
      whites: Math.round(lerp(base.tone.whites, target.tone.whites)),
      blacks: Math.round(lerp(base.tone.blacks, target.tone.blacks)),
    },
    presence: { ...base.presence },
    curve: t >= 0.05 ? target.curve : base.curve,
    calibration: {
      shadow_tint: base.calibration.shadow_tint,
      red: { ...base.calibration.red },
      green: { ...base.calibration.green },
      blue: { ...base.calibration.blue },
    },
    color_grading: {
      shadows: { ...base.color_grading.shadows },
      midtones: { ...base.color_grading.midtones },
      highlights: { ...base.color_grading.highlights },
      balance: base.color_grading.balance,
      blending: base.color_grading.blending,
    },
    color: {
      vibrance: Math.round(lerp(base.color.vibrance, target.color.vibrance)),
      saturation: Math.round(lerp(base.color.saturation, target.color.saturation)),
      density: base.color.density ?? 0,
    },
    hsl: base.hsl,
    masks: base.masks,
    detail: {
      denoise_mode: target.detail.denoise_mode,
      chroma: Math.round(lerp(base.detail.chroma, target.detail.chroma)),
      luma: Math.round(lerp(base.detail.luma, target.detail.luma)),
      detail: Math.round(lerp(base.detail.detail, target.detail.detail)),
      sharpness: Math.round(lerp(base.detail.sharpness, target.detail.sharpness)),
      sharpness_mask: Math.round(lerp(base.detail.sharpness_mask, target.detail.sharpness_mask)),
    },
    vignette: { ...base.vignette },
    grain: { ...base.grain },
    super_res: { ...base.super_res },
  });
}

export type AutoChipKey = 'all' | 'level' | 'wb' | 'tone_color' | 'denoise' | 'optics';
export type AutoStyleKey = 'natural' | 'vivid' | 'portrait';

export interface AutoBlendSnapshot {
  assetId: string;
  actions: string[];
  chipKey: AutoChipKey;
  appliedSections: EditSection[];
  base: EditRecipe;
  target100: EditRecipe;
}

export interface AutoHistoryMeta {
  activeKeys: AutoChipKey[];
  /** Keys that were active before strength was dragged to 0%, so dragging back >0% restores them. */
  pausedKeys?: AutoChipKey[];
  strength: number;
  style: AutoStyleKey;
  blend: AutoBlendSnapshot | null;
  preSnapshots: Partial<Record<AutoChipKey, EditRecipe>>;
}

export interface EditHistoryEntry {
  id: number;
  /** Semantic action key used to coalesce rapid continuous slider drags on the same control. */
  key: string;
  label: string;
  detail?: string;
  timestamp: number;
  recipe: EditRecipe;
  /** Pure in-memory UI state for intelligent auto-optimize chips, synchronized with Undo/Redo & History jumps. */
  autoMeta?: AutoHistoryMeta;
}

/** Returns which EditSections changed between two normalized recipes. */
export function diffChangedSections(prevRaw: EditRecipe, nextRaw: EditRecipe): EditSection[] {
  const prev = normalizeRecipe(prevRaw);
  const next = normalizeRecipe(nextRaw);
  const changed: EditSection[] = [];
  if (JSON.stringify(prev.geometry) !== JSON.stringify(next.geometry)) changed.push('geometry');
  if (JSON.stringify(prev.wb) !== JSON.stringify(next.wb)) changed.push('wb');
  if (JSON.stringify(prev.tone) !== JSON.stringify(next.tone)) changed.push('tone');
  if (JSON.stringify(prev.presence) !== JSON.stringify(next.presence)) changed.push('presence');
  if (JSON.stringify(prev.curve) !== JSON.stringify(next.curve)) changed.push('curve');
  if (JSON.stringify(prev.calibration) !== JSON.stringify(next.calibration)) changed.push('calibration');
  if (JSON.stringify(prev.color_grading) !== JSON.stringify(next.color_grading)) changed.push('color_grading');
  if (JSON.stringify(prev.color) !== JSON.stringify(next.color)) changed.push('color');
  if (JSON.stringify(prev.hsl) !== JSON.stringify(next.hsl)) changed.push('hsl');
  if (JSON.stringify(prev.masks) !== JSON.stringify(next.masks)) changed.push('masks');
  if (JSON.stringify(prev.detail) !== JSON.stringify(next.detail)) changed.push('detail');
  if (JSON.stringify(prev.vignette) !== JSON.stringify(next.vignette)) changed.push('vignette');
  if (JSON.stringify(prev.grain) !== JSON.stringify(next.grain)) changed.push('grain');
  if (JSON.stringify(prev.optics) !== JSON.stringify(next.optics)) changed.push('optics');
  if (JSON.stringify(prev.super_res) !== JSON.stringify(next.super_res)) changed.push('super_res');
  return changed;
}

const AUTO_KEY_SECTIONS: Record<Exclude<AutoChipKey, 'all'>, EditSection[]> = {
  level: ['geometry'],
  wb: ['wb'],
  tone_color: ['tone', 'color'],
  denoise: ['detail'],
  optics: ['optics'],
};

/**
 * When a user manually tweaks a slider/crop after running auto-optimize, prunes ONLY
 * the touched sections from active auto chips & blend state (leaving manual Tone Curve
 * untouched and preserving unrelated auto chips).
 */
export function pruneAutoMetaForDiff(
  prevMeta: AutoHistoryMeta | undefined,
  prevRecipe: EditRecipe,
  nextRecipe: EditRecipe,
): AutoHistoryMeta | undefined {
  if (!prevMeta) return undefined;
  if (isIdentityRecipe(nextRecipe)) return undefined;
  const touched = diffChangedSections(prevRecipe, nextRecipe).filter(
    (sec) =>
      sec !== 'curve' &&
      sec !== 'hsl' &&
      sec !== 'masks' &&
      sec !== 'presence' &&
      sec !== 'calibration' &&
      sec !== 'color_grading' &&
      sec !== 'vignette' &&
      sec !== 'grain' &&
      sec !== 'super_res',
  );
  if (touched.length === 0) return prevMeta;
  const touchedSet = new Set<EditSection>(touched);

  const pruneKeys = (keys: AutoChipKey[]): AutoChipKey[] =>
    keys.filter((key) => {
      if (key === 'all') return false;
      const secs = AUTO_KEY_SECTIONS[key];
      return !secs.some((sec) => touchedSet.has(sec));
    });

  // Also drop sibling sections of any pruned composite chip (e.g. touching 'tone' prunes
  // 'tone_color', so drop BOTH 'tone' and 'color' from blend.appliedSections to prevent
  // a ghost strength slider or style-switch from clobbering manual Exposure).
  const droppedSections = new Set<EditSection>(touched);
  for (const [, secs] of Object.entries(AUTO_KEY_SECTIONS)) {
    if (secs.some((sec) => touchedSet.has(sec))) {
      for (const sec of secs) droppedSections.add(sec);
    }
  }

  const nextActive = pruneKeys(prevMeta.activeKeys);
  const nextPaused = prevMeta.pausedKeys ? pruneKeys(prevMeta.pausedKeys) : undefined;
  const hasAnyKeys = nextActive.length > 0 || Boolean(nextPaused && nextPaused.length > 0);
  const nextBlend =
    hasAnyKeys && prevMeta.blend
      ? (() => {
          const remaining = prevMeta.blend.appliedSections.filter((sec) => !droppedSections.has(sec));
          return remaining.length > 0 ? { ...prevMeta.blend, appliedSections: remaining } : null;
        })()
      : null;
  const nextPre: Partial<Record<AutoChipKey, EditRecipe>> = {};
  for (const key of nextActive) {
    if (prevMeta.preSnapshots[key]) nextPre[key] = prevMeta.preSnapshots[key];
  }
  if (nextPaused) {
    for (const key of nextPaused) {
      if (prevMeta.preSnapshots[key]) nextPre[key] = prevMeta.preSnapshots[key];
    }
  }
  if (!hasAnyKeys) return undefined;
  return {
    ...prevMeta,
    activeKeys: nextActive,
    ...(nextPaused && nextPaused.length > 0 ? { pausedKeys: nextPaused } : { pausedKeys: undefined }),
    blend: nextBlend,
    preSnapshots: nextPre,
  };
}

/**
 * Produces a concise human-readable action label + detail by diffing two normalized `EditRecipe`s.
 * Used to populate the Lightroom-style History timeline automatically for every edit step.
 */
export function describeRecipeDiff(
  prevRaw: EditRecipe,
  nextRaw: EditRecipe,
): { key: string; label: string; detail?: string } {
  const prev = normalizeRecipe(prevRaw);
  const next = normalizeRecipe(nextRaw);
  const changed: Array<{ key: string; label: string; detail?: string }> = [];

  const fmtSigned = (n: number, digits = 0, suffix = '') =>
    `${n >= 0 ? '+' : ''}${digits > 0 ? n.toFixed(digits) : Math.round(n)}${suffix}`;

  if (Math.abs(prev.tone.exposure - next.tone.exposure) > 0.005)
    changed.push({ key: 'tone.exposure', label: '曝光', detail: fmtSigned(next.tone.exposure, 2, ' EV') });
  if (Math.abs(prev.tone.contrast - next.tone.contrast) > 0.5)
    changed.push({ key: 'tone.contrast', label: '对比度', detail: fmtSigned(next.tone.contrast) });
  if (Math.abs(prev.tone.highlights - next.tone.highlights) > 0.5)
    changed.push({ key: 'tone.highlights', label: '高光', detail: fmtSigned(next.tone.highlights) });
  if (Math.abs(prev.tone.shadows - next.tone.shadows) > 0.5)
    changed.push({ key: 'tone.shadows', label: '阴影', detail: fmtSigned(next.tone.shadows) });
  if (Math.abs(prev.tone.whites - next.tone.whites) > 0.5)
    changed.push({ key: 'tone.whites', label: '白色色阶', detail: fmtSigned(next.tone.whites) });
  if (Math.abs(prev.tone.blacks - next.tone.blacks) > 0.5)
    changed.push({ key: 'tone.blacks', label: '黑色色阶', detail: fmtSigned(next.tone.blacks) });

  if (Math.abs(prev.wb.temp - next.wb.temp) > 5 || Math.abs(prev.wb.tint - next.wb.tint) > 0.5 || prev.wb.mode !== next.wb.mode)
    changed.push({
      key: 'wb',
      label: '白平衡',
      detail: `${Math.round(next.wb.temp)} K / ${fmtSigned(next.wb.tint)}`,
    });

  if (JSON.stringify(prev.curve) !== JSON.stringify(next.curve))
    changed.push({
      key: 'curve',
      label: '色调曲线',
      detail: isCurveIdentity(next.curve) ? '线性' : '已调整',
    });

  if (Math.abs(prev.color.vibrance - next.color.vibrance) > 0.5)
    changed.push({ key: 'color.vibrance', label: '自然饱和度', detail: fmtSigned(next.color.vibrance) });
  if (Math.abs(prev.color.saturation - next.color.saturation) > 0.5)
    changed.push({ key: 'color.saturation', label: '饱和度', detail: fmtSigned(next.color.saturation) });
  if (Math.abs((prev.color.density ?? 0) - (next.color.density ?? 0)) > 0.5)
    changed.push({ key: 'color.density', label: '胶片密度', detail: fmtSigned(next.color.density ?? 0) });

  if (Math.abs(prev.presence.dehaze - next.presence.dehaze) > 0.5)
    changed.push({ key: 'presence.dehaze', label: '去雾', detail: fmtSigned(next.presence.dehaze) });
  if (Math.abs(prev.presence.clarity - next.presence.clarity) > 0.5)
    changed.push({ key: 'presence.clarity', label: '清晰度', detail: fmtSigned(next.presence.clarity) });
  if (Math.abs(prev.presence.texture - next.presence.texture) > 0.5)
    changed.push({ key: 'presence.texture', label: '纹理', detail: fmtSigned(next.presence.texture) });
  if (Math.abs(prev.presence.orton - next.presence.orton) > 0.5)
    changed.push({ key: 'presence.orton', label: '柔光', detail: `${Math.round(next.presence.orton)}` });

  if (JSON.stringify(prev.color_grading) !== JSON.stringify(next.color_grading))
    changed.push({ key: 'color_grading', label: '色彩分级' });
  if (JSON.stringify(prev.calibration) !== JSON.stringify(next.calibration))
    changed.push({ key: 'calibration', label: '相机校准' });
  if (JSON.stringify(prev.vignette) !== JSON.stringify(next.vignette))
    changed.push({ key: 'vignette', label: '光学暗角', detail: fmtSigned(next.vignette.amount) });
  if (JSON.stringify(prev.grain) !== JSON.stringify(next.grain))
    changed.push({ key: 'grain', label: '胶片颗粒', detail: `${Math.round(next.grain.amount)}` });

  if (JSON.stringify(prev.hsl) !== JSON.stringify(next.hsl)) {
    const activeColors = HSL_COLORS.filter(({ key }) => !isHslChannelIdentity(next.hsl[key]));
    changed.push({
      key: 'hsl',
      label: '混色器（HSL）',
      detail: activeColors.length ? `${activeColors.length} 色` : '已重置',
    });
  }

  if (JSON.stringify(prev.masks) !== JSON.stringify(next.masks)) {
    changed.push({
      key: 'masks',
      label: '局部蒙版',
      detail: next.masks.length ? `${next.masks.length} 层` : '已清空',
    });
  }

  if (
    prev.detail.denoise_mode !== next.detail.denoise_mode ||
    Math.abs(prev.detail.chroma - next.detail.chroma) > 0.5 ||
    Math.abs(prev.detail.luma - next.detail.luma) > 0.5 ||
    Math.abs(prev.detail.detail - next.detail.detail) > 0.5
  ) {
    const modeTag =
      next.detail.denoise_mode === 'ai'
        ? 'AI 深度 · '
        : prev.detail.denoise_mode !== next.detail.denoise_mode
          ? '快速小波 · '
          : '';
    changed.push({
      key: 'detail.denoise',
      label: '降噪',
      detail: `${modeTag}色彩 ${Math.round(next.detail.chroma)} · 明度 ${Math.round(next.detail.luma)}`,
    });
  }
  if (
    Math.abs(prev.detail.sharpness - next.detail.sharpness) > 0.5 ||
    Math.abs(prev.detail.sharpness_mask - next.detail.sharpness_mask) > 0.5
  ) {
    changed.push({
      key: 'detail.sharpness',
      label: '锐化',
      detail: `${Math.round(next.detail.sharpness)}`,
    });
  }

  if (
    prev.optics.enabled !== next.optics.enabled ||
    prev.optics.tca_enabled !== next.optics.tca_enabled ||
    Math.abs(prev.optics.distortion - next.optics.distortion) > 0.5 ||
    Math.abs(prev.optics.vignetting - next.optics.vignetting) > 0.5
  ) {
    changed.push({
      key: 'optics',
      label: '镜头校正',
      detail: next.optics.enabled ? `畸变 ${fmtSigned(next.optics.distortion)}` : '已关闭',
    });
  }

  if (
    JSON.stringify(prev.geometry.crop) !== JSON.stringify(next.geometry.crop) ||
    Math.abs(prev.geometry.angle - next.geometry.angle) > 0.05 ||
    prev.geometry.rotate_90 !== next.geometry.rotate_90 ||
    prev.geometry.flip_h !== next.geometry.flip_h ||
    prev.geometry.flip_v !== next.geometry.flip_v
  ) {
    changed.push({
      key: 'geometry',
      label: Math.abs(prev.geometry.angle - next.geometry.angle) > 0.05 ? '拉直角度' : '裁剪与旋转',
      detail:
        Math.abs(next.geometry.angle) > 0.05
          ? `${fmtSigned(next.geometry.angle, 1, '°')}`
          : next.geometry.rotate_90
            ? `${next.geometry.rotate_90}°`
            : undefined,
    });
  }

  if (prev.super_res.scale !== next.super_res.scale) {
    changed.push({
      key: 'super_res',
      label: next.super_res.scale > 1 ? `超分辨率 ${next.super_res.scale}×` : '关闭超分辨率',
      detail: next.super_res.scale > 1 ? `${next.super_res.scale}× 重建` : '原尺寸',
    });
  }

  if (changed.length === 0) return { key: 'edit', label: '调整参数' };
  if (changed.length === 1) return changed[0]!;
  if (isIdentityRecipe(next)) return { key: 'reset', label: '全部复位' };
  return {
    key: 'multi',
    label: `组合调整（${changed.slice(0, 2).map((c) => c.label).join('、')}${changed.length > 2 ? '…' : ''}）`,
    detail: `${changed.length} 项`,
  };
}
