import { describe, expect, it } from 'vitest';
import {
  DEFAULT_SYNC_SECTIONS,
  activeRecipeSections,
  applySections,
  blendRecipes,
  buildCurveLut,
  computeSuperResExportDims,
  createMaskLayer,
  defaultRecipe,
  describeRecipeDiff,
  extractSections,
  hasActiveMasks,
  hasNonCropEdits,
  isCurveIdentity,
  isHslIdentity,
  isIdentityRecipe,
  normalizeRecipe,
  pruneAutoMetaForDiff,
  resetSections,
  serializeRecipeForApi,
  wbFromSampledRgb,
  type AutoHistoryMeta,
} from '../src/edit/recipe';
import { describePairBadge, imageRequestKey, resolveEffectivePreferRaw } from '../src/model';
import {
  DEFAULT_EDIT_SAVE_PREFS,
  resolveSaveDestination,
} from '../src/edit-preferences';
import {
  computeHistogramFromRgba,
  computeHistogramSurfaceSize,
  computeWbLinearGains,
  histogramRenderParams,
} from '../src/edit/webgl-engine';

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

  it('smoothly blends base and target recipes for the Auto Strength slider (0% / 50% / 100%)', () => {
    const base = defaultRecipe();
    const target = normalizeRecipe({
      wb: { mode: 'custom', temp: 6500, tint: 10 },
      tone: { exposure: 1.0, contrast: 20, highlights: -30, shadows: 40, whites: 10, blacks: -10 },
      color: { vibrance: 24, saturation: 6 },
      detail: { denoise_mode: 'fast', luma: 30, chroma: 20, detail: 50, sharpness: 15, sharpness_mask: 0 },
      geometry: { crop: null, angle: -2.0, rotate_90: 0, flip_h: false, flip_v: false },
      optics: { enabled: true, profile_mode: 'auto', tca_enabled: true, distortion: 100, vignetting: 80 },
    });

    const at0 = blendRecipes(base, target, 0);
    expect(at0.wb.mode).toBe('as_shot');
    expect(at0.tone.exposure).toBe(0);
    expect(at0.tone.contrast).toBe(0);
    expect(at0.optics.enabled).toBe(false);
    expect(at0.geometry.angle).toBe(0);

    const at50 = blendRecipes(base, target, 0.5);
    expect(at50.wb.mode).toBe('custom');
    expect(at50.wb.temp).toBe(6000);
    expect(at50.wb.tint).toBe(5);
    expect(at50.tone.exposure).toBeCloseTo(0.5, 2);
    expect(at50.tone.contrast).toBe(10);
    expect(at50.tone.shadows).toBe(20);
    expect(at50.color.vibrance).toBe(12);
    expect(at50.detail.luma).toBe(15);
    expect(at50.geometry.angle).toBeCloseTo(-1.0, 2);
    expect(at50.optics.enabled).toBe(true);
    expect(at50.optics.distortion).toBe(50);

    const at100 = blendRecipes(base, target, 1);
    expect(at100.wb.temp).toBe(6500);
    expect(at100.tone.exposure).toBeCloseTo(1.0, 2);
    expect(at100.tone.contrast).toBe(20);
    expect(at100.optics.vignetting).toBe(80);
  });

  it('handles sparse Rust wire EditRecipe payloads (omitted identity sections and zero fields) without throwing', () => {
    // Exact shape Rust `neb-core::EditRecipe` emits via `#[serde(skip_serializing_if)]` on an OOC JPEG
    const sparseWire = {
      version: 1,
      wb: { mode: 'custom', temp: 6300 },
      tone: { exposure: 0.45, shadows: 22 },
      color: { vibrance: 14 },
    } as unknown as ReturnType<typeof defaultRecipe>;

    const blended = blendRecipes(defaultRecipe(), sparseWire, 0.8);
    expect(blended.wb.mode).toBe('custom');
    expect(blended.wb.temp).toBe(6140);
    expect(blended.wb.tint).toBe(0);
    expect(blended.tone.exposure).toBeCloseTo(0.36, 2);
    expect(blended.tone.shadows).toBe(18);
    expect(blended.tone.contrast).toBe(0);
    expect(blended.color.vibrance).toBe(11);
    expect(blended.optics.enabled).toBe(false);
    expect(blended.geometry.angle).toBe(0);
    expect(blended.detail.luma).toBe(0);

    expect(isIdentityRecipe(sparseWire)).toBe(false);
    expect(hasNonCropEdits(sparseWire)).toBe(true);
    const extracted = extractSections(sparseWire, ['tone', 'optics']);
    expect(extracted.tone.exposure).toBeCloseTo(0.45, 2);
    expect(extracted.optics.enabled).toBe(false);
    const applied = applySections(defaultRecipe(), sparseWire, ['wb', 'color']);
    expect(applied.wb.temp).toBe(6300);
    expect(applied.color.vibrance).toBe(14);
  });

  it('builds monotonic Fritsch-Carlson curve LUTs and resolves save destinations safely', () => {
    const matte: [number, number][] = [
      [0, 0.06],
      [0.25, 0.22],
      [0.75, 0.8],
      [1, 0.96],
    ];
    const lut = buildCurveLut(matte);
    expect(lut[0]).toBeCloseTo(0.06, 2);
    expect(lut[255]).toBeCloseTo(0.96, 2);
    for (let i = 1; i < 256; i++) {
      expect(lut[i]).toBeGreaterThanOrEqual(lut[i - 1] - 1e-5);
    }

    const withCurve = normalizeRecipe({ curve: { rgb: matte, red: [], green: [], blue: [] } });
    expect(isCurveIdentity(withCurve.curve)).toBe(false);
    expect(isIdentityRecipe(withCurve)).toBe(false);

    const localAsset = { path: 'D:\\Photos\\2026\\DSC_8686.JPG', source_key: undefined };
    const sub = resolveSaveDestination(localAsset, DEFAULT_EDIT_SAVE_PREFS, true);
    expect(sub.directory).toBe('D:\\Photos\\2026\\Lumen 导出');
    expect(sub.createParentDir).toBe(true);
    expect(sub.needsPrompt).toBe(false);

    const beside = resolveSaveDestination(
      localAsset,
      { ...DEFAULT_EDIT_SAVE_PREFS, saveMode: 'alongside' },
      true,
    );
    expect(beside.directory).toBe('D:\\Photos\\2026');
    expect(beside.createParentDir).toBe(false);

    const remoteAsset = { path: 'cache/remote.jpg', source_key: 'Z30/DSC_8686.JPG' };
    const remoteRes = resolveSaveDestination(remoteAsset, DEFAULT_EDIT_SAVE_PREFS, true);
    expect(remoteRes.needsPrompt).toBe(true);
  });

  it('prunes autoMeta selectively on manual tweaks while preserving untouched modules and Tone Curve', () => {
    const base = defaultRecipe();
    const afterAuto = normalizeRecipe({
      wb: { mode: 'custom', temp: 6200, tint: 4 },
      tone: { exposure: 0.35, contrast: 12, highlights: -18, shadows: 20, whites: 0, blacks: 0 },
      color: { vibrance: 14, saturation: 0 },
    });
    const autoMeta: AutoHistoryMeta = {
      activeKeys: ['all', 'wb', 'tone_color'],
      strength: 80,
      style: 'natural',
      blend: {
        assetId: 'a1',
        actions: ['all'],
        chipKey: 'all',
        appliedSections: ['wb', 'tone', 'color'],
        base,
        target100: afterAuto,
      },
      preSnapshots: { all: base, wb: base, tone_color: base },
    };

    // Editing Tone Curve manually leaves autoMeta intact
    const withCurve = normalizeRecipe({
      ...afterAuto,
      curve: { rgb: [[0, 0.05], [0.5, 0.52], [1, 0.98]], red: [], green: [], blue: [] },
    });
    const afterCurve = pruneAutoMetaForDiff(autoMeta, afterAuto, withCurve);
    expect(afterCurve?.activeKeys).toEqual(['all', 'wb', 'tone_color']);

    // Tweaking Exposure manually deactivates 'all' and 'tone_color' (dropping both tone & color
    // from blend.appliedSections so style switches cannot clobber manual Exposure), keeping 'wb' active.
    const tweakedTone = normalizeRecipe({
      ...afterAuto,
      tone: { ...afterAuto.tone, exposure: 0.75 },
    });
    const pruned = pruneAutoMetaForDiff(autoMeta, afterAuto, tweakedTone);
    expect(pruned?.activeKeys).toEqual(['wb']);
    expect(pruned?.blend?.appliedSections).toEqual(['wb']);

    // Standalone tone_color auto -> manual Exposure clears autoMeta completely (no ghost strength slider)
    const toneOnlyMeta: AutoHistoryMeta = {
      activeKeys: ['tone_color'],
      strength: 80,
      style: 'natural',
      blend: {
        assetId: 'a1',
        actions: ['tone', 'color'],
        chipKey: 'tone_color',
        appliedSections: ['tone', 'color'],
        base,
        target100: afterAuto,
      },
      preSnapshots: { tone_color: base },
    };
    expect(pruneAutoMetaForDiff(toneOnlyMeta, afterAuto, tweakedTone)).toBeUndefined();
  });

  it('describes RAW+JPEG pair badges consistently without flipping extensions', () => {
    const pairUnedited = describePairBadge({
      id: 'jpg1',
      extension: 'jpg',
      kind: 'raster',
      has_edits: false,
      variants: [
        { id: 'raw1', filename: 'DSC_0001.NEF', extension: 'nef', kind: 'raw', has_edits: false },
        { id: 'jpg1', filename: 'DSC_0001.JPG', extension: 'jpg', kind: 'raster', has_edits: false },
      ],
    });
    expect(pairUnedited.isPair).toBe(true);
    expect(pairUnedited.rawExt).toBe('NEF');
    expect(pairUnedited.rawEdited).toBe(false);
    expect(pairUnedited.jpgEdited).toBe(false);

    const pairRawEdited = describePairBadge({
      id: 'raw1',
      extension: 'nef',
      kind: 'raw',
      has_edits: true,
      variants: [
        { id: 'raw1', filename: 'DSC_0001.NEF', extension: 'nef', kind: 'raw', has_edits: true },
        { id: 'jpg1', filename: 'DSC_0001.JPG', extension: 'jpg', kind: 'raster', has_edits: false },
      ],
    });
    expect(pairRawEdited.isPair).toBe(true);
    expect(pairRawEdited.rawExt).toBe('NEF');
    expect(pairRawEdited.rawEdited).toBe(true);
    expect(pairRawEdited.jpgEdited).toBe(false);
    expect(pairRawEdited.tooltip).toContain('已编辑 NEF');
  });

  it('computes live histogram parameters and surface size independently of viewport zoom and compare overlays', () => {
    const rec = normalizeRecipe({
      tone: { exposure: 0.4, contrast: 10, highlights: 0, shadows: 0, whites: 0, blacks: 0 },
      geometry: {
        crop: { x: 0.1, y: 0.2, width: 0.5, height: 0.5 },
        angle: 0,
        rotate_90: 90,
        flip_h: false,
        flip_v: false,
      },
    });
    const params = histogramRenderParams(rec);
    expect(params.cropPreviewMode).toBe(false);
    expect(params.showOriginal).toBe(false);
    expect(params.splitPosition).toBeNull();
    expect(params.clippingWarning).toBe(false);
    expect(params.thresholdMode).toBe('none');

    // 3:2 landscape rotated 90deg -> 2:3 portrait, fixed 256px longest edge regardless of zoom
    const size = computeHistogramSurfaceSize(6000, 4000, rec, 256);
    expect(size.height).toBe(256);
    expect(size.width).toBe(171);

    // Out-of-bounds pixels (alpha == 0) must be ignored in bin counts and clipping detection
    const rgba = new Uint8Array([
      255, 255, 255, 0, // ignored out-of-bounds
      100, 150, 200, 255, // counted midtone
      100, 150, 200, 255, // counted midtone
    ]);
    const hist = computeHistogramFromRgba(rgba);
    expect(hist).not.toBeNull();
    expect(hist!.red[255]).toBe(0);
    expect(hist!.red[100]).toBe(2);
    expect(hist!.green[150]).toBe(2);
    expect(hist!.blue[200]).toBe(2);
    expect(hist!.highlightClipped).toBe(false);
    expect(hist!.shadowClipped).toBe(false);
  });

  it('isolates non-destructive super_res from default sync/auto blend and resolves true-RAW edit preview consistently', () => {
    expect(DEFAULT_SYNC_SECTIONS).not.toContain('super_res');

    const base = normalizeRecipe({ super_res: { scale: 2 } });
    expect(isIdentityRecipe(base)).toBe(false);
    expect(hasNonCropEdits(base)).toBe(true);

    // Invalid scale normalizes to 1
    expect(normalizeRecipe({ super_res: { scale: 3 as unknown as 1 } }).super_res.scale).toBe(1);

    // Auto-edit blend always preserves base.super_res
    const autoTarget = normalizeRecipe({
      tone: { exposure: 0.6, contrast: 12, highlights: 0, shadows: 0, whites: 0, blacks: 0 },
      super_res: { scale: 1 },
    });
    expect(blendRecipes(base, autoTarget, 1).super_res.scale).toBe(2);

    // Diff description reports super-res changes accurately
    const diff = describeRecipeDiff(defaultRecipe(), base);
    expect(diff.key).toBe('super_res');
    expect(diff.label).toBe('超分辨率 2×');

    // True-RAW WYSIWYG edit rule: NEF/ARW/DNG automatically use RAW in Edit mode, CR3 and fallback stay embedded
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef' },
        { editActive: true, cropMode: false, preferRaw: false },
      ),
    ).toBe(true);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'cr3' },
        { editActive: true, cropMode: false, preferRaw: false },
      ),
    ).toBe(false);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef' },
        { editActive: true, cropMode: false, preferRaw: false, rawFallback: true },
      ),
    ).toBe(false);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef' },
        { editActive: false, cropMode: false, preferRaw: false },
      ),
    ).toBe(false);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef' },
        { editActive: false, cropMode: false, preferRaw: true },
      ),
    ).toBe(true);

    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef', source_key: 'nas/DSC_0001.NEF', cache_pinned: false },
        { editActive: true, cropMode: false, preferRaw: false },
      ),
    ).toBe(false);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef', source_key: 'nas/DSC_0001.NEF', cache_pinned: false },
        { editActive: false, cropMode: false, preferRaw: true },
      ),
    ).toBe(false);
    expect(
      resolveEffectivePreferRaw(
        { kind: 'raw', extension: 'nef', source_key: 'nas/DSC_0001.NEF', cache_pinned: true },
        { editActive: true, cropMode: false, preferRaw: false },
      ),
    ).toBe(true);

    // computeSuperResExportDims accounts for 90-degree rotation + crop
    const rotCropSr = normalizeRecipe({
      super_res: { scale: 2 },
      geometry: {
        crop: { x: 0.25, y: 0, width: 0.5, height: 0.5 },
        angle: 0,
        rotate_90: 90,
        flip_h: false,
        flip_v: false,
      },
    });
    expect(computeSuperResExportDims({ width: 6000, height: 4000 }, rotCropSr)).toEqual({
      width: 4000,
      height: 6000,
    });

    // imageRequestKey embeds superResScale only for uncropped edit base, and ignores edit preview_revision
    // bumps while uncropped so slider auto-saves never reload the Darkroom base frame.
    const k1 = imageRequestKey({ id: 'a1', preview_revision: 1 }, true, true, 1);
    const k1AfterAutoSave = imageRequestKey({ id: 'a1', preview_revision: 999 }, true, true, 1);
    const k1AfterSourceRefresh = imageRequestKey(
      { id: 'a1', preview_revision: 999, source_revision: 42 },
      true,
      true,
      1,
    );
    expect(k1AfterAutoSave).toBe(k1);
    expect(k1AfterSourceRefresh).not.toBe(k1);
    const k2 = imageRequestKey({ id: 'a1' }, true, true, 2);
    const kCropped = imageRequestKey({ id: 'a1' }, false, false, 2);
    expect(k1).not.toBe(k2);
    expect(k2).toContain('"sr":2');
    expect(kCropped).not.toContain('"sr"');
  });

  it('normalizes 8-band HSL and parametric local masks, tracks selective sections, and describes diffs', () => {
    const base = defaultRecipe();
    expect(isHslIdentity(base.hsl)).toBe(true);
    expect(hasActiveMasks(base.masks)).toBe(false);

    const mask = createMaskLayer('linear', 0);
    mask.shapes.push({
      kind: 'luma_range',
      op: 'intersect',
      invert: false,
      min: 0,
      max: 0.45,
      feather: 0.15,
    });
    mask.adjustments.exposure = -0.65;
    mask.adjustments.clarity = 20;

    const edited = normalizeRecipe({
      hsl: {
        ...base.hsl,
        red: { h: 0, s: 20, l: 15 },
        yellow: { h: -12, s: 18, l: 0 },
      },
      masks: [mask],
    });
    expect(isIdentityRecipe(edited)).toBe(false);
    expect(isHslIdentity(edited.hsl)).toBe(false);
    expect(hasActiveMasks(edited.masks)).toBe(true);
    expect(activeRecipeSections(edited)).toEqual(['hsl', 'masks']);

    const onlyHsl = applySections(defaultRecipe(), edited, ['hsl']);
    expect(onlyHsl.hsl.red.l).toBe(15);
    expect(onlyHsl.masks).toHaveLength(0);

    const hslDiff = describeRecipeDiff(base, onlyHsl);
    expect(hslDiff.label).toBe('混色器（HSL）');

    const maskOnly = applySections(defaultRecipe(), edited, ['masks']);
    expect(maskOnly.masks).toHaveLength(1);
    const maskDiff = describeRecipeDiff(base, maskOnly);
    expect(maskDiff.label).toBe('局部蒙版');
  });

  it('normalizes presence, curve.luma, calibration, color_grading, density, vignette, and grain', () => {
    const base = defaultRecipe();
    const graded = normalizeRecipe({
      presence: { dehaze: 18, clarity: 12, texture: 15, orton: 20 },
      curve: {
        rgb: [],
        red: [],
        green: [],
        blue: [],
        luma: [
          [0, 0.03],
          [0.5, 0.54],
          [1, 0.98],
        ],
      },
      calibration: {
        shadow_tint: -10,
        red: { hue: 15, sat: 10 },
        green: { hue: -12, sat: 5 },
        blue: { hue: -35, sat: 20 },
      },
      color_grading: {
        shadows: { hue: 215, sat: 25, luma: -6 },
        midtones: { hue: 0, sat: 0, luma: 0 },
        highlights: { hue: 42, sat: 18, luma: 4 },
        balance: -10,
        blending: 60,
      },
      color: { vibrance: 8, saturation: 0, density: 22 },
      vignette: { amount: -18, midpoint: 45, roundness: 10, feather: 65, highlight_protect: 40 },
      grain: { amount: 16, size: 30, roughness: 50 },
    });

    expect(isIdentityRecipe(graded)).toBe(false);
    expect(isCurveIdentity(graded.curve)).toBe(false);
    expect(activeRecipeSections(graded)).toEqual([
      'presence',
      'curve',
      'calibration',
      'color_grading',
      'color',
      'vignette',
      'grain',
    ]);

    const onlyCal = applySections(base, graded, ['calibration']);
    expect(onlyCal.calibration.blue.hue).toBe(-35);
    expect(onlyCal.presence.dehaze).toBe(0);
    expect(onlyCal.grain.amount).toBe(0);

    const resetGrain = resetSections(graded, ['grain', 'vignette']);
    expect(resetGrain.grain.amount).toBe(0);
    expect(resetGrain.vignette.amount).toBe(0);
    expect(resetGrain.presence.orton).toBe(20);

    // blendRecipes preserves all new grading sections instead of wiping them on Auto Strength drag
    const blended = blendRecipes(
      graded,
      normalizeRecipe({ tone: { exposure: 0.5, contrast: 10, highlights: 0, shadows: 0, whites: 0, blacks: 0 } }),
      0.5,
    );
    expect(blended.presence.dehaze).toBe(18);
    expect(blended.calibration.blue.hue).toBe(-35);
    expect(blended.color_grading.shadows.hue).toBe(215);
    expect(blended.color.density).toBe(22);
    expect(blended.vignette.amount).toBe(-18);
    expect(blended.grain.amount).toBe(16);

    // describeRecipeDiff reports distinct labels for new controls
    expect(describeRecipeDiff(base, onlyCal).label).toBe('相机校准');
    expect(
      describeRecipeDiff(
        base,
        normalizeRecipe({ color: { vibrance: 0, saturation: 0, density: 20 } }),
      ).label,
    ).toBe('胶片密度');
  });
});
