import { describe, expect, it } from 'vitest';
import {
  applySections,
  defaultRecipe,
  extractSections,
  hasNonCropEdits,
  isIdentityRecipe,
  normalizeRecipe,
  resetSections,
  serializeRecipeForApi,
  wbFromSampledRgb,
} from '../src/edit/recipe';
import { computeWbLinearGains } from '../src/edit/webgl-engine';

describe('EditRecipe helpers', () => {
  it('collapses default identity recipe to null for sparse catalog storage', () => {
    const rec = defaultRecipe();
    expect(isIdentityRecipe(rec)).toBe(true);
    expect(hasNonCropEdits(rec)).toBe(false);
    expect(serializeRecipeForApi(rec)).toBeNull();
  });

  it('normalizes bounds and supports selective copy/apply/reset', () => {
    const src = normalizeRecipe({
      tone: { exposure: 9, contrast: 25, highlights: -40, shadows: 30, whites: 0, blacks: 0 },
      color: { vibrance: 18, saturation: 5 },
      geometry: { crop: { x: 0.1, y: 0.1, width: 0.8, height: 0.8 }, angle: 2.5, rotate_90: 90, flip_h: false, flip_v: false },
    });
    expect(src.tone.exposure).toBe(5);
    expect(hasNonCropEdits(src)).toBe(true);

    const extracted = extractSections(src, ['tone', 'color']);
    expect(extracted.geometry.rotate_90).toBe(0);
    expect(extracted.tone.contrast).toBe(25);
    expect(extracted.color.vibrance).toBe(18);

    const applied = applySections(defaultRecipe(), src, ['tone']);
    expect(applied.tone.highlights).toBe(-40);
    expect(applied.color.vibrance).toBe(0);

    const afterReset = resetSections(src, ['geometry']);
    expect(afterReset.geometry.crop).toBeNull();
    expect(afterReset.geometry.angle).toBe(0);
    expect(afterReset.tone.contrast).toBe(25);
  });

  it('computes neutral WB correction from warm/cool sampled pixels and consistent linear gains', () => {
    // Cool/blue cast pixel (B > R) -> raising temp warms the image to neutralize
    const warmCorrection = wbFromSampledRgb(120, 140, 190);
    expect(warmCorrection.temp).toBeGreaterThan(5500);

    // Warm/amber cast pixel (R > B) -> lowering temp cools the image to neutralize
    const coolCorrection = wbFromSampledRgb(195, 145, 110);
    expect(coolCorrection.temp).toBeLessThan(5500);

    const warmRecipe = normalizeRecipe({ wb: { mode: 'custom', temp: 7500, tint: 0 } });
    const [r, g, b] = computeWbLinearGains(warmRecipe);
    expect(r).toBeGreaterThan(g);
    expect(g).toBeGreaterThan(b);
  });
});
