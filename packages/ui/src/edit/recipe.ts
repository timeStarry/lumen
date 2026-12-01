import type { Crop } from '../model';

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
export type EditSection = 'geometry' | 'optics' | 'wb' | 'tone' | 'color' | 'detail';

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

export interface ColorEdit {
  vibrance: number;
  saturation: number;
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
  color: ColorEdit;
  detail: DetailEdit;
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
  color: '色彩',
  detail: '降噪与锐化',
};

export const DEFAULT_SYNC_SECTIONS: EditSection[] = ['wb', 'tone', 'color', 'detail'];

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
    color: {
      vibrance: 0,
      saturation: 0,
    },
    detail: {
      denoise_mode: 'fast',
      chroma: 0,
      luma: 0,
      detail: 50,
      sharpness: 0,
      sharpness_mask: 0,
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
    color: {
      vibrance: clampNum(raw.color?.vibrance, -100, 100, 0),
      saturation: clampNum(raw.color?.saturation, -100, 100, 0),
    },
    detail: {
      denoise_mode:
        raw.detail?.denoise_mode === 'ai' || (raw.detail?.denoise_mode as string) === 'ai_hq'
          ? 'ai'
          : 'fast',
      chroma: clampNum(raw.detail?.chroma, 0, 100, 0),
      luma: clampNum(raw.detail?.luma, 0, 100, 0),
      detail: clampNum(raw.detail?.detail, 0, 100, 50),
      sharpness: clampNum(raw.detail?.sharpness, 0, 100, 0),
      sharpness_mask: clampNum(raw.detail?.sharpness_mask, 0, 100, 0),
    },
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

export function isColorIdentity(c: ColorEdit): boolean {
  return Math.abs(c.vibrance) < 1e-4 && Math.abs(c.saturation) < 1e-4;
}

export function isDetailIdentity(d: DetailEdit): boolean {
  return d.chroma < 1e-4 && d.luma < 1e-4 && d.sharpness < 1e-4;
}

export function isIdentityRecipe(recipe?: Partial<EditRecipe> | null): boolean {
  if (!recipe) return true;
  const r = normalizeRecipe(recipe);
  return (
    isGeometryIdentity(r.geometry) &&
    isOpticsIdentity(r.optics) &&
    isWbIdentity(r.wb) &&
    isToneIdentity(r.tone) &&
    isColorIdentity(r.color) &&
    isDetailIdentity(r.detail)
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
    !isColorIdentity(r.color) ||
    !isDetailIdentity(r.detail)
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
    else if (s === 'color') out.color = { ...src.color };
    else if (s === 'detail') out.detail = { ...src.detail };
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
    else if (s === 'color') next.color = { ...src.color };
    else if (s === 'detail') next.detail = { ...src.detail };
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

export interface RecipeClipboardPayload {
  recipe: EditRecipe;
  sections: EditSection[];
  sourceFilename?: string;
}

export function writeRecipeClipboard(payload: RecipeClipboardPayload): void {
  try {
    localStorage.setItem(CLIPBOARD_KEY, JSON.stringify(payload));
  } catch {
    /* ignore storage quota errors */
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
): EditRecipe {
  const base = normalizeRecipe(baseRaw);
  const target = normalizeRecipe(targetRaw);
  const t = Math.max(0, Math.min(1, factor));
  const lerp = (a: number, b: number) => a + (b - a) * t;
  const angle = Math.round(lerp(base.geometry.angle, target.geometry.angle) * 10) / 10;
  const crop = t >= 0.05 ? target.geometry.crop : base.geometry.crop;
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
    color: {
      vibrance: Math.round(lerp(base.color.vibrance, target.color.vibrance)),
      saturation: Math.round(lerp(base.color.saturation, target.color.saturation)),
    },
    detail: {
      denoise_mode: target.detail.denoise_mode,
      chroma: Math.round(lerp(base.detail.chroma, target.detail.chroma)),
      luma: Math.round(lerp(base.detail.luma, target.detail.luma)),
      detail: Math.round(lerp(base.detail.detail, target.detail.detail)),
      sharpness: Math.round(lerp(base.detail.sharpness, target.detail.sharpness)),
      sharpness_mask: Math.round(lerp(base.detail.sharpness_mask, target.detail.sharpness_mask)),
    },
  });
}
