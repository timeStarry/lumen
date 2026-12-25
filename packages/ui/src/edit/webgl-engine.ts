import type { Crop } from '../model';
import {
  HSL_COLORS,
  MAX_MASKS,
  MAX_SHAPES_PER_MASK,
  buildCurveLut,
  isCalibrationIdentity,
  isColorGradingIdentity,
  isCurveChannelIdentity,
  isCurveIdentity,
  isHslIdentity,
  isMaskAdjustmentsIdentity,
  type CalibrationEdit,
  type ColorWheel,
  type EditRecipe,
} from './recipe';

export type ThresholdMode = 'none' | 'whites' | 'blacks';

export interface RenderParams {
  recipe: EditRecipe;
  /** When true, shows the full frame (for CropCanvas) instead of cropping into `geometry.crop`. */
  cropPreviewMode: boolean;
  /** True while holding `\` for instant Before comparison. */
  showOriginal: boolean;
  /** Optional split position (`0..1`) for Before | After wipe. Null disables split. */
  splitPosition: number | null;
  /** Split divider orientation: vertical (left/right) or horizontal (top/bottom). */
  splitAxis?: 'vertical' | 'horizontal';
  /** Swaps which side shows Before vs After. */
  splitSwap?: boolean;
  /** `J` clipping zebra highlight/shadow warning overlay. */
  clippingWarning: boolean;
  /** `Alt`-drag threshold mask for Whites / Blacks sliders. */
  thresholdMode: ThresholdMode;
  /** Optional mask ID to render a translucent ruby coverage overlay on canvas. */
  maskOverlayId?: string | null;
}

/** Borrowed until the next render. Both displays share one GPU readback. */
export interface DevelopedSurface {
  width: number;
  height: number;
  data: Uint8Array | Uint8ClampedArray;
  bottomUp: boolean;
}

export interface LiveHistogram {
  red: number[];
  green: number[];
  blue: number[];
  luma: number[];
  shadowClipped: boolean;
  highlightClipped: boolean;
}

const VERT_SRC = `#version 300 es
precision highp float;
const vec2 POS[4] = vec2[4](
  vec2(-1.0, -1.0),
  vec2( 1.0, -1.0),
  vec2(-1.0,  1.0),
  vec2( 1.0,  1.0)
);
out vec2 vUv;
void main() {
  vec2 p = POS[gl_VertexID];
  vUv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  gl_Position = vec4(p, 0.0, 1.0);
}
`;

const FRAG_SRC = `#version 300 es
precision highp float;

uniform sampler2D uTex;
uniform sampler2D uBeforeTex;
uniform int uHasBeforeTex;
uniform vec2 uTexSize;
uniform vec4 uCrop;        // x, y, w, h
uniform float uAngleRad;
uniform int uRotate90;
uniform vec2 uFlip;        // flipH, flipV
uniform int uCropPreview;
uniform int uShowOriginal;
uniform float uSplitX;     // < 0 disables split
uniform int uSplitAxis;    // 0 vertical (X), 1 horizontal (Y)
uniform int uSplitSwap;    // 0 normal, 1 swapped
uniform int uClipping;
uniform int uThreshold;    // 0 none, 1 whites, 2 blacks

uniform float uDistortion;
uniform float uVignetting;
uniform int uTca;

uniform vec3 uWbGain;
uniform float uExposure;
uniform float uContrast;
uniform float uHighlights;
uniform float uShadows;
uniform float uWhites;
uniform float uBlacks;
uniform vec4 uPresence;      // dehaze, clarity, texture, orton
uniform float uVibrance;
uniform float uSaturation;
uniform float uDensity;
uniform int uHasCalibration;
uniform vec3 uCalRow0;
uniform vec3 uCalRow1;
uniform vec3 uCalRow2;
uniform int uHasCalShadowTint;
uniform vec3 uCalShadowGain;
uniform int uHasColorGrading;
uniform vec3 uCgShTint;
uniform vec3 uCgMidTint;
uniform vec3 uCgHiTint;
uniform vec3 uCgLuma;        // sh_l, mid_l, hi_l
uniform vec4 uCgEdges;       // sh_e0, sh_e1, hi_e0, hi_e1
uniform vec4 uVignette;      // amount, midpoint, roundness, feather
uniform float uVignetteHp;
uniform vec3 uGrain;         // amount, size, roughness
uniform float uChromaNr;
uniform float uLumaNr;
uniform float uSharpness;
uniform float uSharpMask;
uniform sampler2D uCurveLut;
uniform int uHasCurve;
uniform int uHasLumaCurve;
uniform float uLumaBlackLin;
uniform int uHasHsl;
uniform vec3 uHsl[8];
uniform int uMaskCount;
uniform int uMaskOverlayIdx;
uniform vec4 uMaskAdjA[8];     // exposure, contrast, highlights, shadows
uniform vec4 uMaskAdjB[8];     // whites, blacks, temp, tint
uniform vec4 uMaskAdjC[8];     // saturation, clarity, opacity, invert
uniform vec4 uMaskAdjD[8];     // hueRad, dehaze, texture, 0
uniform int uMaskShapeCount;
uniform ivec4 uMaskShapeMeta[32]; // maskIdx, kind(0=lin,1=rad,2=luma,3=color), op(0=add,1=sub,2=int), invert
uniform vec4 uMaskShapeA[32];
uniform vec4 uMaskShapeB[32];

in vec2 vUv;
out vec4 fragColor;

float srgbToLin1(float u) {
  return u <= 0.04045 ? u / 12.92 : pow((u + 0.055) / 1.055, 2.4);
}
vec3 srgbToLin(vec3 c) {
  return vec3(srgbToLin1(c.r), srgbToLin1(c.g), srgbToLin1(c.b));
}
float linToSrgb1(float l) {
  float c = clamp(l, 0.0, 1.0);
  return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}
vec3 linToSrgb(vec3 c) {
  return vec3(linToSrgb1(c.r), linToSrgb1(c.g), linToSrgb1(c.b));
}
float luma709(vec3 c) {
  return dot(c, vec3(0.2126, 0.7152, 0.0722));
}
float pcgHash2d(uint ix, uint iy, uint seed) {
  uint state = ix * 747796405u + iy * 2891336453u + seed * 1664525u + 2891336453u;
  uint shift = (state >> 28u) + 4u;
  uint word = ((state >> shift) ^ state) * 277803737u;
  uint outv = (word >> 22u) ^ word;
  return float(outv >> 8u) * (1.0 / 16777216.0);
}
float valueNoise2d(vec2 g, uint seed) {
  vec2 fl = floor(g);
  uvec2 idx = uvec2(ivec2(fl));
  vec2 t = g - fl;
  vec2 s = t * t * (3.0 - 2.0 * t);
  float h00 = pcgHash2d(idx.x, idx.y, seed);
  float h10 = pcgHash2d(idx.x + 1u, idx.y, seed);
  float h01 = pcgHash2d(idx.x, idx.y + 1u, seed);
  float h11 = pcgHash2d(idx.x + 1u, idx.y + 1u, seed);
  return mix(mix(h00, h10, s.x), mix(h01, h11, s.x), s.y) - 0.5;
}
float evalFilmGrainNoise(vec2 uv, float aspect, float size, float rough) {
  float grid = 2048.0 / max(size * 0.08, 1.0);
  vec2 sc = aspect >= 1.0 ? vec2(grid, grid / max(aspect, 0.0001)) : vec2(grid * aspect, grid);
  vec2 g = uv * sc;
  float r = clamp(rough / 100.0, 0.0, 1.0);
  float n1 = (valueNoise2d(g, 1u) + valueNoise2d(g + vec2(37.1, 59.3), 3u)) * 1.41421356;
  float n2 = (valueNoise2d(g * 2.13 + vec2(17.3, 31.7), 2u) + valueNoise2d(g * 2.13 + vec2(83.7, 19.1), 4u)) * 1.41421356;
  return n1 * (1.0 - 0.45 * r) + n2 * (0.45 * r);
}
vec3 softRolloff(vec3 c) {
  vec3 pos = max(c, vec3(0.0));
  vec3 u = clamp((pos - vec3(0.985)) / 0.03, vec3(0.0), vec3(1.0));
  vec3 shoulder = vec3(0.985) + vec3(0.015) * (2.0 * u - u * u);
  return mix(pos, shoulder, step(vec3(0.985), pos));
}
vec3 linToOklab(vec3 c) {
  float l = 0.41222147 * c.r + 0.53633254 * c.g + 0.05144599 * c.b;
  float m = 0.21190350 * c.r + 0.68069955 * c.g + 0.10739696 * c.b;
  float s = 0.08830246 * c.r + 0.28171884 * c.g + 0.62997870 * c.b;
  float l_ = pow(max(l, 0.0), 1.0 / 3.0);
  float m_ = pow(max(m, 0.0), 1.0 / 3.0);
  float s_ = pow(max(s, 0.0), 1.0 / 3.0);
  return vec3(
    0.21045426 * l_ + 0.79361779 * m_ - 0.00407205 * s_,
    1.97799850 * l_ - 2.42859221 * m_ + 0.45059371 * s_,
    0.02590404 * l_ + 0.78277177 * m_ - 0.80867577 * s_
  );
}
vec3 oklabToLin(vec3 lab) {
  float l_ = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
  float m_ = lab.x - 0.10556135 * lab.y - 0.06385417 * lab.z;
  float s_ = lab.x - 0.08948418 * lab.y - 1.29148555 * lab.z;
  float l3 = l_ * l_ * l_;
  float m3 = m_ * m_ * m_;
  float s3 = s_ * s_ * s_;
  return max(vec3(
    4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3,
   -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3,
   -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3
  ), vec3(0.0));
}
vec3 oklabToLinSafe(vec3 lab) {
  float l_ = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
  float m_ = lab.x - 0.10556135 * lab.y - 0.06385417 * lab.z;
  float s_ = lab.x - 0.08948418 * lab.y - 1.29148555 * lab.z;
  float l3 = l_ * l_ * l_;
  float m3 = m_ * m_ * m_;
  float s3 = s_ * s_ * s_;
  vec3 rgb = vec3(
    4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3,
   -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3,
   -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3
  );
  if (min(rgb.r, min(rgb.g, rgb.b)) >= 0.0) return rgb;
  float lo = 0.0;
  float hi = 1.0;
  vec3 best = vec3(max(lab.x * lab.x * lab.x, 0.0));
  for (int i = 0; i < 6; i++) {
    float mid = 0.5 * (lo + hi);
    float ml = lab.x + 0.39633778 * (lab.y * mid) + 0.21580376 * (lab.z * mid);
    float mm = lab.x - 0.10556135 * (lab.y * mid) - 0.06385417 * (lab.z * mid);
    float ms = lab.x - 0.08948418 * (lab.y * mid) - 1.29148555 * (lab.z * mid);
    float ml3 = ml * ml * ml;
    float mm3 = mm * mm * mm;
    float ms3 = ms * ms * ms;
    vec3 cand = vec3(
      4.07674166 * ml3 - 3.30771159 * mm3 + 0.23096993 * ms3,
     -1.26843800 * ml3 + 2.60975740 * mm3 - 0.34131940 * ms3,
     -0.00419609 * ml3 - 0.70341861 * mm3 + 1.70761470 * ms3
    );
    if (min(cand.r, min(cand.g, cand.b)) >= 0.0) {
      best = cand;
      lo = mid;
    } else {
      hi = mid;
    }
  }
  return max(best, vec3(0.0));
}
vec3 applyPerceptualDehaze(vec3 c, vec3 low, float d) {
  vec3 cc = max(c, vec3(0.0));
  if (abs(d) <= 0.0001) return cc;
  vec3 hdr = max(cc - vec3(1.0), vec3(0.0));
  vec3 sc = linToSrgb(min(cc, vec3(1.0)));
  vec3 sl = linToSrgb(clamp(low, vec3(0.0), vec3(1.0)));
  float dcPx = min(sc.r, min(sc.g, sc.b));
  float dcLow = min(sl.r, min(sl.g, sl.b));
  float dy = luma709(sc) - luma709(sl);
  float wLow = exp(-dy * dy / (2.0 * 0.08 * 0.08));
  float dcEff = dcPx + (min(dcLow, dcPx) - dcPx) * wLow;
  float sMax = max(sc.r, max(sc.g, sc.b));
  if (d > 0.0) {
    float hiGuard = 1.0 - 0.78 * smoothstep(0.68, 0.96, sMax);
    float veil = smoothstep(0.04, 0.50, dcEff) * hiGuard;
    float t = max(1.0 - d * 0.44 * veil, 0.40);
    float airlight = 0.88 + 0.12 * smoothstep(0.65, 0.95, sMax);
    vec3 o = clamp(vec3(airlight) - (vec3(airlight) - sc) / t, vec3(0.0), vec3(1.0));
    vec3 res = max(srgbToLin(o) + hdr, vec3(0.0));
    vec3 lab = linToOklab(res);
    float cBoost = 1.0 + d * 0.16 * veil * (1.0 - smoothstep(0.14, 0.25, length(lab.yz)));
    return oklabToLinSafe(vec3(lab.x, lab.y * cBoost, lab.z * cBoost));
  } else {
    float hiGuard = 1.0 - 0.60 * smoothstep(0.72, 0.98, sMax);
    float alpha = clamp((-d) * 0.52 * hiGuard, 0.0, 0.62);
    vec3 o = clamp(sc + (vec3(0.90) - sc) * alpha, vec3(0.0), vec3(1.0));
    return max(srgbToLin(o) + hdr, vec3(0.0));
  }
}

// Perceptual gamma-2.2 hue [0..360), HSV saturation [0..1], and max component [0..1]
// (mirrors Rust linear_rgb_to_perceptual_hs in pipeline.rs).
vec3 linToPerceptualHs(vec3 c) {
  vec3 p = clamp(pow(max(c, vec3(0.0)), vec3(1.0 / 2.2)), vec3(0.0), vec3(1.0));
  float cmax = max(p.r, max(p.g, p.b));
  float cmin = min(p.r, min(p.g, p.b));
  float delta = cmax - cmin;
  if (delta < 0.00001 || cmax < 0.00001) {
    return vec3(0.0, 0.0, cmax);
  }
  float sat = delta / cmax;
  float hRaw;
  if (abs(cmax - p.r) < 0.00001) {
    hRaw = mod((p.g - p.b) / delta, 6.0);
  } else if (abs(cmax - p.g) < 0.00001) {
    hRaw = (p.b - p.r) / delta + 2.0;
  } else {
    hRaw = (p.r - p.g) / delta + 4.0;
  }
  return vec3(mod(hRaw * 60.0 + 360.0, 360.0), sat, cmax);
}

vec3 applyHslMixer(vec3 c) {
  vec3 hs = linToPerceptualHs(c);
  float hueDeg = hs.x;
  float sat = hs.y;
  float cmax = hs.z;
  float chromaGate = smoothstep(0.02, 0.10, sat) * smoothstep(0.005, 0.03, cmax);
  if (chromaGate < 0.0001) return c;

  vec3 d = vec3(0.0);
  if (hueDeg < 30.0) {
    d = mix(uHsl[0], uHsl[1], smoothstep(0.0, 30.0, hueDeg));
  } else if (hueDeg < 60.0) {
    d = mix(uHsl[1], uHsl[2], smoothstep(30.0, 60.0, hueDeg));
  } else if (hueDeg < 120.0) {
    d = mix(uHsl[2], uHsl[3], smoothstep(60.0, 120.0, hueDeg));
  } else if (hueDeg < 180.0) {
    d = mix(uHsl[3], uHsl[4], smoothstep(120.0, 180.0, hueDeg));
  } else if (hueDeg < 240.0) {
    d = mix(uHsl[4], uHsl[5], smoothstep(180.0, 240.0, hueDeg));
  } else if (hueDeg < 280.0) {
    d = mix(uHsl[5], uHsl[6], smoothstep(240.0, 280.0, hueDeg));
  } else if (hueDeg < 320.0) {
    d = mix(uHsl[6], uHsl[7], smoothstep(280.0, 320.0, hueDeg));
  } else {
    d = mix(uHsl[7], uHsl[0], smoothstep(320.0, 360.0, hueDeg));
  }
  if (abs(d.x) < 0.0001 && abs(d.y) < 0.0001 && abs(d.z) < 0.0001) return c;

  vec3 lab = linToOklab(c);
  if (abs(d.z) >= 0.0001) {
    lab.x = clamp(lab.x * pow(2.0, d.z * 0.28 * chromaGate), 0.0, 1.0);
  }
  if (abs(d.x) >= 0.0001) {
    float theta = d.x * 0.5235988 * chromaGate;
    float ct = cos(theta);
    float st = sin(theta);
    lab.yz = vec2(lab.y * ct - lab.z * st, lab.y * st + lab.z * ct);
  }
  if (abs(d.y) >= 0.0001) {
    float satScale = clamp(1.0 + d.y * chromaGate, 0.0, 2.0);
    lab.yz *= satScale;
  }
  // Gamut-preserving OKLab -> linear RGB (mirrors Rust pipeline.rs apply_hsl_mixer)
  float l_ = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
  float m_ = lab.x - 0.10556135 * lab.y - 0.06385417 * lab.z;
  float s_ = lab.x - 0.08948418 * lab.y - 1.29148555 * lab.z;
  float l3 = l_ * l_ * l_;
  float m3 = m_ * m_ * m_;
  float s3 = s_ * s_ * s_;
  vec3 nr = vec3(
    4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3,
   -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3,
   -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3
  );
  float mn = min(nr.r, min(nr.g, nr.b));
  if (mn < 0.0) {
    float y = max(lab.x * lab.x * lab.x, 0.0);
    float t = clamp(y / max(y - mn, 0.000001), 0.0, 1.0);
    nr = mix(vec3(y), nr, t);
  }
  return max(nr, vec3(0.0));
}

float evalMaskShape(int sIdx, vec2 nPos, float orientAspect, vec3 c) {
  ivec4 meta = uMaskShapeMeta[sIdx];
  int kind = meta.y;
  int inv = meta.w;
  vec4 a = uMaskShapeA[sIdx];
  vec4 b = uMaskShapeB[sIdx];
  float w = 0.0;
  if (kind == 0) {
    // Linear gradient in aspect-corrected oriented frame coordinates
    vec2 p0 = vec2(a.x * orientAspect, a.y);
    vec2 p1 = vec2(a.z * orientAspect, a.w);
    vec2 v = p1 - p0;
    float len2 = max(dot(v, v), 0.000001);
    vec2 p = vec2(nPos.x * orientAspect, nPos.y);
    float t = dot(p - p0, v) / len2;
    w = 1.0 - smoothstep(0.0, 1.0, t);
  } else if (kind == 1) {
    // Radial gradient ellipse
    vec2 dxy = vec2((nPos.x - a.x) * orientAspect, nPos.y - a.y);
    float cr = cos(b.x);
    float sr = sin(b.x);
    vec2 u = vec2(dxy.x * cr - dxy.y * sr, dxy.x * sr + dxy.y * cr);
    float rxM = max(a.z * orientAspect, 0.0001);
    float ryM = max(a.w, 0.0001);
    float dist = length(vec2(u.x / rxM, u.y / ryM));
    float inner = clamp(1.0 - b.y, 0.0, 1.0);
    w = inner >= 0.999 ? (dist <= 1.0 ? 1.0 : 0.0) : (1.0 - smoothstep(inner, 1.0, dist));
  } else if (kind == 2) {
    // Luma range
    float p = pow(clamp(luma709(c), 0.0, 1.0), 0.45);
    float lo = a.x <= 0.001 ? 1.0 : smoothstep(max(0.0, a.x - a.z), a.x + 0.0001, p);
    float hi = a.y >= 0.999 ? 1.0 : (1.0 - smoothstep(a.y - 0.0001, min(1.0, a.y + a.z), p));
    w = lo * hi;
  } else if (kind == 3) {
    // Color range
    vec3 hs = linToPerceptualHs(c);
    float diff = abs(hs.x - a.x);
    float dHue = min(diff, 360.0 - diff);
    float innerW = a.y * (1.0 - a.w);
    float outerW = a.y * (1.0 + a.w * 0.5) + 1.0;
    float wHue = 1.0 - smoothstep(innerW, outerW, dHue);
    float wSat = smoothstep(max(0.0, a.z - 0.06), a.z + 0.04, hs.y);
    w = wHue * wSat;
  }
  return inv == 1 ? (1.0 - w) : w;
}

vec3 localWbGains(float temp, float tint) {
  if (abs(temp) < 0.0001 && abs(tint) < 0.0001) return vec3(1.0);
  float warm = temp * 0.65;
  float tn = tint * 0.65;
  vec3 g = vec3(
    pow(2.0, warm * 0.52 + tn * 0.22),
    pow(2.0, -tn * 0.34),
    pow(2.0, -warm * 0.58 + tn * 0.22)
  );
  return g / max(luma709(g), 0.0001);
}

vec2 mapToSourceUv(vec2 uv) {
  bool swapped = (uRotate90 == 90 || uRotate90 == 270);
  float orientAspect = swapped ? (uTexSize.y / max(uTexSize.x, 1.0)) : (uTexSize.x / max(uTexSize.y, 1.0));
  vec2 p = (uCropPreview == 1) ? uv : (uCrop.xy + uv * uCrop.zw);

  if (abs(uAngleRad) > 0.0001) {
    float ca = cos(-uAngleRad);
    float sa = sin(-uAngleRad);
    vec2 d = vec2((p.x - 0.5) * orientAspect, p.y - 0.5);
    vec2 r = vec2(d.x * ca - d.y * sa, d.x * sa + d.y * ca);
    p = vec2(r.x / orientAspect + 0.5, r.y + 0.5);
  }
  if (uFlip.x > 0.5) p.x = 1.0 - p.x;
  if (uFlip.y > 0.5) p.y = 1.0 - p.y;

  vec2 s = p;
  if (uRotate90 == 90) s = vec2(p.y, 1.0 - p.x);
  else if (uRotate90 == 180) s = vec2(1.0 - p.x, 1.0 - p.y);
  else if (uRotate90 == 270) s = vec2(1.0 - p.y, p.x);

  if (abs(uDistortion) > 0.0001) {
    float k1 = uDistortion * 0.22;
    vec2 dc = s - 0.5;
    if (k1 > 0.0) {
      dc /= (1.0 + 2.0 * k1);
    }
    float r2 = dot(dc, dc);
    s = 0.5 + dc * (1.0 + k1 * r2 * 4.0);
  }
  return s;
}

vec3 sampleLinear(vec2 uv) {
  if (uTca == 1) {
    vec2 dc = uv - 0.5;
    float r2 = dot(dc, dc);
    float r = srgbToLin1(texture(uTex, 0.5 + dc * (1.0 + 0.0008 * r2 * 4.0)).r);
    float g = srgbToLin1(texture(uTex, uv).g);
    float b = srgbToLin1(texture(uTex, 0.5 + dc * (1.0 - 0.0008 * r2 * 4.0)).b);
    return vec3(r, g, b);
  }
  return srgbToLin(texture(uTex, uv).rgb);
}

void main() {
  vec2 suv = mapToSourceUv(vUv);
  if (suv.x < -0.001 || suv.x > 1.001 || suv.y < -0.001 || suv.y > 1.001) {
    // Main canvas uses alpha: false so screen output stays opaque #1b1b1b,
    // while offscreen RGBA8 histogram FBO can cleanly skip out-of-bounds pixels (a == 0).
    fragColor = vec4(0.106, 0.106, 0.106, 0.0);
    return;
  }
  suv = clamp(suv, vec2(0.0), vec2(1.0));

  float splitCoord = (uSplitAxis == 1) ? vUv.y : vUv.x;
  bool inFirstSide = (uSplitX >= 0.0) && (splitCoord < uSplitX);
  bool isBefore = (uShowOriginal == 1) || (uSplitX >= 0.0 && (uSplitSwap == 1 ? !inFirstSide : inFirstSide));
  if (isBefore) {
    vec3 orig = (uHasBeforeTex == 1) ? texture(uBeforeTex, suv).rgb : texture(uTex, suv).rgb;
    if (uShowOriginal == 0 && uSplitX >= 0.0 && abs(splitCoord - uSplitX) < 0.0015) {
      fragColor = vec4(1.0, 1.0, 1.0, 0.9);
      return;
    }
    fragColor = vec4(orig, 1.0);
    return;
  }

  vec3 c = sampleLinear(suv);
  float origLuma = luma709(c);
  vec2 texel = 1.0 / max(uTexSize, vec2(1.0));

  // Lightweight GPU preview of chroma / luma denoise
  if (uChromaNr > 0.001 || uLumaNr > 0.001) {
    vec3 n1 = sampleLinear(suv + vec2(texel.x * 2.0, 0.0));
    vec3 n2 = sampleLinear(suv - vec2(texel.x * 2.0, 0.0));
    vec3 n3 = sampleLinear(suv + vec2(0.0, texel.y * 2.0));
    vec3 n4 = sampleLinear(suv - vec2(0.0, texel.y * 2.0));
    float yc = luma709(c);
    float w1 = exp(-pow(luma709(n1) - yc, 2.0) / 0.008);
    float w2 = exp(-pow(luma709(n2) - yc, 2.0) / 0.008);
    float w3 = exp(-pow(luma709(n3) - yc, 2.0) / 0.008);
    float w4 = exp(-pow(luma709(n4) - yc, 2.0) / 0.008);
    vec3 avg = (c + n1 * w1 + n2 * w2 + n3 * w3 + n4 * w4) / (1.0 + w1 + w2 + w3 + w4);
    if (uChromaNr > 0.001) {
      float ya = luma709(avg);
      vec3 chromaSmooth = max(vec3(yc) + (avg - vec3(ya)), vec3(0.0));
      c = mix(c, chromaSmooth, uChromaNr * 0.75);
    }
    if (uLumaNr > 0.001) {
      c = mix(c, avg, uLumaNr * 0.55);
    }
  }

  // Vignetting gain
  if (abs(uVignetting) > 0.0001) {
    vec2 dc = suv - 0.5;
    float r2 = dot(dc, dc);
    c *= max(0.05, 1.0 + uVignetting * 0.85 * r2 * 2.0);
  }

  // White balance + exposure
  c *= uWbGain * pow(2.0, uExposure);

  // Highlights / Shadows using resolution-independent normalized 5-tap perceptual mask
  // so upgrading p2560 -> full or 2x/4x super-res produces zero tonal shift.
  if (abs(uHighlights) > 0.001 || abs(uShadows) > 0.001) {
    float longEdge = max(uTexSize.x, uTexSize.y);
    vec2 wide = (longEdge * 0.0047) * texel;
    float m0 = pow(clamp(luma709(c), 0.0, 2.0), 0.45);
    float m1 = pow(clamp(luma709(sampleLinear(suv + vec2(wide.x, 0.0)) * uWbGain * pow(2.0, uExposure)), 0.0, 2.0), 0.45);
    float m2 = pow(clamp(luma709(sampleLinear(suv - vec2(wide.x, 0.0)) * uWbGain * pow(2.0, uExposure)), 0.0, 2.0), 0.45);
    float m3 = pow(clamp(luma709(sampleLinear(suv + vec2(0.0, wide.y)) * uWbGain * pow(2.0, uExposure)), 0.0, 2.0), 0.45);
    float m4 = pow(clamp(luma709(sampleLinear(suv - vec2(0.0, wide.y)) * uWbGain * pow(2.0, uExposure)), 0.0, 2.0), 0.45);
    float m = (m0 * 2.0 + m1 + m2 + m3 + m4) / 6.0;
    float shW = pow(1.0 - smoothstep(0.04, 0.58, m), 1.5);
    float hlW = pow(smoothstep(0.38, 0.96, m), 1.4);
    float hlEff = uHighlights < 0.0
      ? uHighlights * (1.0 - 0.58 * smoothstep(0.92, 1.02, max(c.r, max(c.g, c.b))))
      : uHighlights;
    float ev = uShadows * 1.45 * shW + hlEff * 1.35 * hlW;
    c *= pow(2.0, ev);
  }

  // Whites / Blacks / Contrast in perceptual domain
  if (abs(uWhites) > 0.001 || abs(uBlacks) > 0.001 || abs(uContrast) > 0.001) {
    float yLin = max(luma709(c), 0.000001);
    float p = pow(yLin, 0.45);
    if (abs(uBlacks) > 0.001) {
      float wb = pow(1.0 - smoothstep(0.0, 0.45, p), 1.4);
      p = max(0.0, p + uBlacks * 0.14 * wb);
    }
    if (abs(uWhites) > 0.001) {
      float ww = pow(smoothstep(0.42, 1.0, p), 1.2);
      p = max(0.0, p + uWhites * 0.18 * ww);
    }
    if (abs(uContrast) > 0.001) {
      float pivot = 0.46;
      float slope = 1.0 + uContrast * 0.65;
      float delta = p - pivot;
      float sW = 1.0 - pow(min(abs(delta) * 1.35, 0.85), 2.0);
      p = max(0.0, pivot + delta * (1.0 + (slope - 1.0) * sW));
    }
    float yNew = pow(p, 1.0 / 0.45);
    c *= clamp(yNew / yLin, 0.0, 12.0);
  }

  // 5a. Scale-invariant Presence (Dehaze, Clarity, Texture)
  if (abs(uPresence.x) > 0.0005 || abs(uPresence.y) > 0.0005 || abs(uPresence.z) > 0.0005) {
    float longEdge = max(uTexSize.x, uTexSize.y);
    float curLuma = max(luma709(c), 0.0001);
    float gainRatio = clamp(curLuma / max(origLuma, 0.0001), 0.05, 16.0);
    vec2 wide = (longEdge * 0.014) * texel;
    vec3 low = (
      c * 2.0
      + sampleLinear(suv + vec2( wide.x, 0.0)) * gainRatio
      + sampleLinear(suv + vec2(-wide.x, 0.0)) * gainRatio
      + sampleLinear(suv + vec2(0.0,  wide.y)) * gainRatio
      + sampleLinear(suv + vec2(0.0, -wide.y)) * gainRatio
    ) / 6.0;
    if (abs(uPresence.x) > 0.0005) {
      c = applyPerceptualDehaze(c, low, uPresence.x);
      if (abs(uPresence.y) > 0.0005) {
        low = applyPerceptualDehaze(low, low, uPresence.x);
      }
    }
    if (abs(uPresence.y) > 0.0005) {
      float yc = max(luma709(c), 0.0);
      float ylow = max(luma709(low), 0.0);
      float lp = clamp(pow(yc, 0.45), 0.0, 1.0);
      float midW = 4.0 * lp * (1.0 - lp);
      float rel = 0.90 * tanh(((yc - ylow) / max(yc, 0.04)) / 0.90);
      c *= max(1.0 + uPresence.y * 1.15 * midW * rel, 0.0);
    }
    if (abs(uPresence.z) > 0.0005) {
      vec2 midStep = (longEdge * 0.0028) * texel;
      float yc = max(luma709(c), 0.0);
      float yBlur = (
        luma709(sampleLinear(suv + vec2( midStep.x, 0.0)))
        + luma709(sampleLinear(suv + vec2(-midStep.x, 0.0)))
        + luma709(sampleLinear(suv + vec2(0.0,  midStep.y)))
        + luma709(sampleLinear(suv + vec2(0.0, -midStep.y)))
      ) * 0.25 * gainRatio;
      float dog = yc - yBlur;
      float lp = clamp(pow(yc, 0.45), 0.0, 1.0);
      float midW = smoothstep(0.06, 0.24, lp) * (1.0 - smoothstep(0.76, 0.96, lp));
      float dGate = smoothstep(0.002, 0.012, abs(dog));
      vec3 labT = linToOklab(c);
      float chT = length(labT.yz);
      float hT = chT > 0.00001 ? atan(labT.z, labT.y) : 0.0;
      float skinT = (1.0 - smoothstep(0.0, 0.48, abs(hT - 0.88)))
        * smoothstep(0.02, 0.06, chT)
        * (1.0 - smoothstep(0.14, 0.24, chT));
      float rel = clamp(dog / max(yc, 0.04), -0.45, 0.45);
      c *= max(1.0 + uPresence.z * 0.85 * midW * dGate * (1.0 - 0.65 * skinT) * rel, 0.0);
    }
  }

  // Tone Curve (Fritsch-Carlson 256x2 LUT: row 0 = RGB/R/G/B, row 1 = Luma curve)
  if (uHasCurve == 1) {
    float invG = 1.0 / 2.2;
    vec3 pc = clamp(pow(max(c, vec3(0.0)), vec3(invG)), vec3(0.0), vec3(1.0));
    float mr = texture(uCurveLut, vec2((0.5 + pc.r * 255.0) / 256.0, 0.25)).a;
    float mg = texture(uCurveLut, vec2((0.5 + pc.g * 255.0) / 256.0, 0.25)).a;
    float mb = texture(uCurveLut, vec2((0.5 + pc.b * 255.0) / 256.0, 0.25)).a;
    float rr = texture(uCurveLut, vec2((0.5 + clamp(mr, 0.0, 1.0) * 255.0) / 256.0, 0.25)).r;
    float gg = texture(uCurveLut, vec2((0.5 + clamp(mg, 0.0, 1.0) * 255.0) / 256.0, 0.25)).g;
    float bb = texture(uCurveLut, vec2((0.5 + clamp(mb, 0.0, 1.0) * 255.0) / 256.0, 0.25)).b;
    c = pow(max(vec3(rr, gg, bb), vec3(0.0)), vec3(2.2));
  }
  if (uHasLumaCurve == 1) {
    vec3 cc = max(c, vec3(0.0));
    float y = luma709(cc);
    float sy = y <= 1.0 ? linToSrgb1(y) : (1.0 + (y - 1.0) * 0.415);
    float tyS;
    if (sy <= 1.0) {
      tyS = texture(uCurveLut, vec2((0.5 + clamp(sy, 0.0, 1.0) * 255.0) / 256.0, 0.75)).r;
    } else {
      float y1 = texture(uCurveLut, vec2(255.5 / 256.0, 0.75)).r;
      float y0 = texture(uCurveLut, vec2(254.5 / 256.0, 0.75)).r;
      float slope = clamp((y1 - y0) * 255.0, 0.2, 2.5);
      tyS = y1 + (sy - 1.0) * slope;
    }
    float target = tyS <= 1.0 ? srgbToLin1(tyS) : (1.0 + (tyS - 1.0) / 0.415);
    float cap = uLumaBlackLin > 0.0 ? (1.0 + 3.0 * smoothstep(0.0031308, 0.03, y)) : 4.0;
    float chroma = clamp((target - uLumaBlackLin) / max(y, 1e-7), 0.0, cap);
    c = max(vec3(target) + chroma * (cc - vec3(y)), vec3(0.0));
  }

  // 5b-2. Camera Calibration (white-point-preserving 3x3 Rodrigues primaries + shadow tint)
  if (uHasCalibration == 1) {
    vec3 cc = max(c, vec3(0.0));
    vec3 cr = max(vec3(dot(uCalRow0, cc), dot(uCalRow1, cc), dot(uCalRow2, cc)), vec3(0.0));
    if (uHasCalShadowTint == 1) {
      float y = max(luma709(cr), 0.0);
      float p = clamp(pow(y, 0.45), 0.0, 1.0);
      float wSh = 1.0 - smoothstep(0.04, 0.42, p);
      cr = max(cr * (vec3(1.0) + (uCalShadowGain - vec3(1.0)) * wSh), vec3(0.0));
    }
    c = cr;
  }

  // 5c. 3-Way Color Grading
  if (uHasColorGrading == 1) {
    vec3 cc = max(c, vec3(0.0));
    float y = max(luma709(cc), 0.0);
    float p = clamp(pow(y, 0.45), 0.0, 1.0);
    float wSh = 1.0 - smoothstep(uCgEdges.x, uCgEdges.y, p);
    float wHi = smoothstep(uCgEdges.z, uCgEdges.w, p);
    float wMid = clamp(1.0 - wSh - wHi, 0.0, 1.0);
    float amp = min(y * 0.70 + 0.06, 1.5);
    vec3 tint = (wSh * uCgShTint + wMid * uCgMidTint + wHi * uCgHiTint) * amp;
    float lGain = pow(2.0, wSh * uCgLuma.x + wMid * uCgLuma.y + wHi * uCgLuma.z);
    c = max((cc + tint) * lGain, vec3(0.0));
  }

  // 6a. 8-Band HSL Color Mixer
  if (uHasHsl == 1) {
    c = applyHslMixer(c);
  }

  // 6b. OKLab Vibrance (skin-protected) + Saturation + Subtractive Film Dye Density
  if (abs(uVibrance) > 0.001 || abs(uSaturation) > 0.001 || abs(uDensity) > 0.001) {
    vec3 lab = linToOklab(c);
    float chroma = length(lab.yz);
    float hue = chroma > 0.00001 ? atan(lab.z, lab.y) : 0.0;
    float skinW = (1.0 - smoothstep(0.0, 0.48, abs(hue - 0.88)))
      * smoothstep(0.02, 0.06, chroma)
      * (1.0 - smoothstep(0.14, 0.24, chroma));
    float vibTerm = uVibrance >= 0.0
      ? uVibrance * (1.0 - smoothstep(0.04, 0.22, chroma)) * (1.0 - 0.55 * skinW)
      : uVibrance * (1.0 - 0.35 * skinW);
    float scale = clamp((1.0 + uSaturation) * (1.0 + vibTerm * 0.72), 0.0, 2.8);
    float nl = lab.x;
    float na = lab.y * scale;
    float nb = lab.z * scale;
    if (abs(uDensity) > 0.001) {
      float c2 = length(vec2(na, nb));
      float wc = smoothstep(0.025, 0.16, c2);
      float wl = smoothstep(0.12, 0.38, nl) * (1.0 - 0.35 * smoothstep(0.85, 0.98, nl));
      if (uDensity > 0.0) {
        float skinAtten = 1.0 - 0.65 * skinW;
        nl = max(nl * (1.0 - uDensity * 0.32 * wc * wl * skinAtten), 0.0);
        float cEnrich = 1.0 + uDensity * 0.14 * (1.0 - smoothstep(0.14, 0.24, c2)) * skinAtten;
        na *= cEnrich;
        nb *= cEnrich;
      } else {
        nl = min(nl + (-uDensity) * 0.18 * wc * (1.0 - nl), 1.0);
      }
    }
    c = oklabToLinSafe(vec3(nl, na, nb));
  }

  // 6c. Parametric Local Masks (Linear / Radial / Luma Range / Color Range + local grade)
  float overlayMaskAlpha = 0.0;
  if (uMaskCount > 0) {
    bool swappedRot = (uRotate90 == 90 || uRotate90 == 270);
    float orientAspect = swappedRot ? (uTexSize.y / max(uTexSize.x, 1.0)) : (uTexSize.x / max(uTexSize.y, 1.0));
    vec2 nPos = (uCropPreview == 1) ? vUv : (uCrop.xy + vUv * uCrop.zw);

    // Precompute resolution-independent 5-tap wide perceptual luma once if any mask uses highlights/shadows/clarity.
    bool needsLocalBlur = false;
    for (int mi = 0; mi < 8; mi++) {
      if (mi >= uMaskCount) break;
      if (abs(uMaskAdjA[mi].z) > 0.001 || abs(uMaskAdjA[mi].w) > 0.001 || abs(uMaskAdjC[mi].y) > 0.001) {
        needsLocalBlur = true;
      }
    }
    float pBlurBase = pow(clamp(luma709(c), 0.0, 2.0), 0.45);
    if (needsLocalBlur) {
      float longEdge = max(uTexSize.x, uTexSize.y);
      vec2 wide = (longEdge * 0.0047) * texel;
      float curLuma = max(luma709(c), 0.0001);
      float gainRatio = clamp(curLuma / max(origLuma, 0.0001), 0.05, 16.0);
      float m0 = pBlurBase;
      float m1 = pow(clamp(luma709(sampleLinear(suv + vec2(wide.x, 0.0))) * gainRatio, 0.0, 2.0), 0.45);
      float m2 = pow(clamp(luma709(sampleLinear(suv - vec2(wide.x, 0.0))) * gainRatio, 0.0, 2.0), 0.45);
      float m3 = pow(clamp(luma709(sampleLinear(suv + vec2(0.0, wide.y))) * gainRatio, 0.0, 2.0), 0.45);
      float m4 = pow(clamp(luma709(sampleLinear(suv - vec2(0.0, wide.y))) * gainRatio, 0.0, 2.0), 0.45);
      pBlurBase = (m0 * 2.0 + m1 + m2 + m3 + m4) / 6.0;
    }

    for (int mi = 0; mi < 8; mi++) {
      if (mi >= uMaskCount) break;
      float acc = 0.0;
      bool firstShape = true;
      for (int si = 0; si < 32; si++) {
        if (si >= uMaskShapeCount) break;
        if (uMaskShapeMeta[si].x != mi) continue;
        float w = evalMaskShape(si, nPos, orientAspect, c);
        int op = uMaskShapeMeta[si].z;
        if (firstShape) {
          acc = (op == 1) ? (1.0 - w) : w;
          firstShape = false;
        } else if (op == 1) {
          acc *= (1.0 - w);
        } else if (op == 2) {
          acc *= w;
        } else {
          acc = max(acc, w);
        }
      }
      if (!firstShape && uMaskAdjC[mi].w > 0.5) acc = 1.0 - acc;
      float alpha = clamp(acc * uMaskAdjC[mi].z, 0.0, 1.0);
      if (mi == uMaskOverlayIdx) {
        overlayMaskAlpha = alpha;
      }
      if (alpha < 0.0001) continue;

      vec4 adjA = uMaskAdjA[mi];
      vec4 adjB = uMaskAdjB[mi];
      vec4 adjC = uMaskAdjC[mi];
      vec4 adjD = uMaskAdjD[mi];
      bool hasAdj =
        abs(adjA.x) > 0.0001 || abs(adjA.y) > 0.0001 || abs(adjA.z) > 0.0001 || abs(adjA.w) > 0.0001 ||
        abs(adjB.x) > 0.0001 || abs(adjB.y) > 0.0001 || abs(adjB.z) > 0.0001 || abs(adjB.w) > 0.0001 ||
        abs(adjC.x) > 0.0001 || abs(adjC.y) > 0.0001 || abs(adjD.x) > 0.0001 || abs(adjD.y) > 0.0001 || abs(adjD.z) > 0.0001;
      if (!hasAdj) continue;

      float expGain = pow(2.0, adjA.x);
      vec3 adj = c * localWbGains(adjB.z, adjB.w) * expGain;

      if (abs(adjA.z) > 0.0001 || abs(adjA.w) > 0.0001) {
        float m = clamp(pBlurBase * pow(expGain, 0.45), 0.0, 2.0);
        float shW = pow(1.0 - smoothstep(0.04, 0.58, m), 1.5);
        float hlW = pow(smoothstep(0.38, 0.96, m), 1.4);
        float hlEff = adjA.z < 0.0
          ? adjA.z * (1.0 - 0.58 * smoothstep(0.92, 1.02, max(adj.r, max(adj.g, adj.b))))
          : adjA.z;
        adj *= pow(2.0, adjA.w * 1.45 * shW + hlEff * 1.35 * hlW);
      }

      if (abs(adjB.x) > 0.0001 || abs(adjB.y) > 0.0001 || abs(adjA.y) > 0.0001 || abs(adjC.y) > 0.0001) {
        float yLin = max(luma709(adj), 0.000001);
        float p = pow(yLin, 0.45);
        if (abs(adjB.y) > 0.0001) {
          float wbW = pow(1.0 - smoothstep(0.0, 0.45, p), 1.4);
          p = max(0.0, p + adjB.y * 0.14 * wbW);
        }
        if (abs(adjB.x) > 0.0001) {
          float ww = pow(smoothstep(0.42, 1.0, p), 1.2);
          p = max(0.0, p + adjB.x * 0.18 * ww);
        }
        if (abs(adjA.y) > 0.0001) {
          float pivot = 0.46;
          float slope = 1.0 + adjA.y * 0.65;
          float delta = p - pivot;
          float sW = 1.0 - pow(min(abs(delta) * 1.35, 0.85), 2.0);
          p = max(0.0, pivot + delta * (1.0 + (slope - 1.0) * sW));
        }
        if (abs(adjC.y) > 0.0001) {
          float pRef = clamp(pBlurBase * pow(expGain, 0.45), 0.0, 1.0);
          float midW = clamp(4.0 * p * max(1.0 - p, 0.0), 0.0, 1.0);
          p = max(0.0, p + (p - pRef) * adjC.y * 0.65 * midW);
        }
        float yNew = pow(p, 1.0 / 0.45);
        adj *= clamp(yNew / yLin, 0.0, 12.0);
      }

      if (abs(adjC.x) > 0.0001 || abs(adjD.x) > 0.0001) {
        vec3 lab = linToOklab(adj);
        float aOk = lab.y;
        float bOk = lab.z;
        if (abs(adjD.x) > 0.0001) {
          float sr = sin(adjD.x);
          float cr = cos(adjD.x);
          float na = aOk * cr - bOk * sr;
          float nb = aOk * sr + bOk * cr;
          aOk = na;
          bOk = nb;
        }
        if (abs(adjC.x) > 0.0001) {
          float satScale = clamp(1.0 + adjC.x, 0.0, 2.5);
          aOk *= satScale;
          bOk *= satScale;
        }
        adj = oklabToLinSafe(vec3(lab.x, aOk, bOk));
      }

      if (abs(adjD.y) > 0.0001) {
        vec3 lowLoc = vec3(pow(pBlurBase, 1.0 / 0.45));
        adj = applyPerceptualDehaze(adj, lowLoc, adjD.y);
      }

      if (abs(adjD.z) > 0.0001) {
        float yc = max(luma709(adj), 0.0001);
        float longEdgeLoc = max(uTexSize.x, uTexSize.y);
        vec2 midStepLoc = max(longEdgeLoc * 0.0022, 1.0) * texel;
        float gainRatioLoc = clamp(yc / max(origLuma, 0.0001), 0.05, 16.0);
        float yBlurLoc = (
          luma709(sampleLinear(suv + vec2( midStepLoc.x, 0.0)))
          + luma709(sampleLinear(suv + vec2(-midStepLoc.x, 0.0)))
          + luma709(sampleLinear(suv + vec2(0.0,  midStepLoc.y)))
          + luma709(sampleLinear(suv + vec2(0.0, -midStepLoc.y)))
        ) * 0.25 * gainRatioLoc;
        float dogLoc = yc - yBlurLoc;
        float lpLoc = clamp(pow(yc, 0.45), 0.0, 1.0);
        float midWLoc = smoothstep(0.06, 0.24, lpLoc) * (1.0 - smoothstep(0.76, 0.96, lpLoc));
        float dGateLoc = smoothstep(0.002, 0.012, abs(dogLoc));
        float relLoc = clamp(dogLoc / max(yc, 0.04), -0.45, 0.45);
        adj *= max(1.0 + adjD.z * 0.85 * midWLoc * dGateLoc * relLoc, 0.0);
      }

      c = mix(c, adj, alpha);
    }
  }

  // Edge-masked 9-tap Unsharp Mask sharpness (matches Rust pipeline.rs kernel without DC brightness drift)
  if (uSharpness > 0.001) {
    float yc = luma709(c);
    float lTL = luma709(sampleLinear(suv + vec2(-texel.x, -texel.y)));
    float lT  = luma709(sampleLinear(suv + vec2(0.0,      -texel.y)));
    float lTR = luma709(sampleLinear(suv + vec2( texel.x, -texel.y)));
    float lL  = luma709(sampleLinear(suv + vec2(-texel.x,  0.0)));
    float lR  = luma709(sampleLinear(suv + vec2( texel.x,  0.0)));
    float lBL = luma709(sampleLinear(suv + vec2(-texel.x,  texel.y)));
    float lB  = luma709(sampleLinear(suv + vec2(0.0,       texel.y)));
    float lBR = luma709(sampleLinear(suv + vec2( texel.x,  texel.y)));
    float origBlur = (lTL + 2.0 * lT + lTR + 2.0 * lL + 4.0 * origLuma + 2.0 * lR + lBL + 2.0 * lB + lBR) / 16.0;
    float hpOrig = origLuma - origBlur;
    float localGain = clamp(yc / max(origLuma, 0.002), 0.15, 6.0);
    float hp = hpOrig * localGain;
    float edgeW = uSharpMask > 0.0001 ? smoothstep(uSharpMask * 0.5, uSharpMask * 2.0, abs(hp)) : 1.0;
    c = max(vec3(0.0), c + vec3(hp * uSharpness * 0.9 * edgeW));
  }

  // Highlight-gated Orton Glow
  if (uPresence.w > 0.0005) {
    float longEdge = max(uTexSize.x, uTexSize.y);
    vec2 wide = (longEdge * 0.014) * texel;
    float curLuma = max(luma709(c), 0.0001);
    float gainRatio = clamp(curLuma / max(origLuma, 0.0001), 0.05, 16.0);
    vec3 br = (
      c * 2.0
      + sampleLinear(suv + vec2( wide.x, 0.0)) * gainRatio
      + sampleLinear(suv + vec2(-wide.x, 0.0)) * gainRatio
      + sampleLinear(suv + vec2(0.0,  wide.y)) * gainRatio
      + sampleLinear(suv + vec2(0.0, -wide.y)) * gainRatio
    ) / 6.0;
    float bp = clamp(pow(max(luma709(br), 0.0), 0.45), 0.0, 1.0);
    float glowW = smoothstep(0.28, 0.76, bp);
    if (glowW > 0.00001) {
      vec3 sr = br * (0.92 + 0.26 * glowW);
      float kMix = 0.52 * uPresence.w * glowW;
      float kVeil = 0.22 * uPresence.w * glowW;
      vec3 cr = clamp(c, vec3(0.0), vec3(1.0));
      c = max(c + (sr - c) * kMix + sr * kVeil * (vec3(1.0) - cr), vec3(0.0));
    }
  }

  // Organic PCG32 Film Grain
  if (uGrain.x > 0.0005) {
    bool swappedRotG = (uRotate90 == 90 || uRotate90 == 270);
    float baseW = swappedRotG ? uTexSize.y : uTexSize.x;
    float baseH = swappedRotG ? uTexSize.x : uTexSize.y;
    float aspectG = (baseW * (uCropPreview == 1 ? 1.0 : uCrop.z)) / max(baseH * (uCropPreview == 1 ? 1.0 : uCrop.w), 1.0);
    vec3 cc = max(c, vec3(0.0));
    float origY = max(luma709(cc), 0.0);
    float ySrgb = linToSrgb1(clamp(origY, 0.0, 1.0));
    float bell = smoothstep(0.06, 0.32, ySrgb) * (1.0 - smoothstep(0.68, 0.96, ySrgb));
    if (bell > 0.00001) {
      float n = evalFilmGrainNoise(vUv, aspectG, uGrain.y, uGrain.z);
      float newYSrgb = clamp(ySrgb + n * (uGrain.x * 0.068) * bell, 0.0, 1.0);
      float newYLin = srgbToLin1(newYSrgb);
      if (origY > 0.00001) {
        c = max(cc * clamp(newYLin / origY, 0.25, 4.0), vec3(0.0));
      } else {
        c = max(cc + vec3(newYLin - origY), vec3(0.0));
      }
    }
  }

  // Post-crop Optical Vignette
  if (abs(uVignette.x) > 0.0005) {
    bool swappedRotV = (uRotate90 == 90 || uRotate90 == 270);
    float baseW = swappedRotV ? uTexSize.y : uTexSize.x;
    float baseH = swappedRotV ? uTexSize.x : uTexSize.y;
    float aspectV = (baseW * (uCropPreview == 1 ? 1.0 : uCrop.z)) / max(baseH * (uCropPreview == 1 ? 1.0 : uCrop.w), 1.0);
    float rnd = uVignette.z;
    float mid = 0.25 + uVignette.y * 0.75;
    float fw = 0.08 + uVignette.w * 0.62;
    vec2 d = (vUv - vec2(0.5)) * 2.0;
    float rv;
    if (rnd > 0.0) {
      float sx = aspectV >= 1.0 ? (1.0 + (aspectV - 1.0) * rnd) : 1.0;
      float sy = aspectV < 1.0 ? (1.0 + (1.0 / max(aspectV, 0.0001) - 1.0) * rnd) : 1.0;
      rv = length(vec2(d.x * sx, d.y * sy)) / max(sx, sy);
    } else {
      float pExp = 2.0 + 3.0 * (-rnd);
      rv = pow(pow(abs(d.x), pExp) + pow(abs(d.y), pExp), 1.0 / pExp);
    }
    float maskV = smoothstep(mid - fw * 0.5, mid + fw * 0.5, rv);
    if (maskV > 0.00001) {
      float effMask = maskV;
      if (uVignette.x < 0.0) {
        float lum = max(luma709(max(c, vec3(0.0))), 0.0);
        float hp = uVignetteHp * smoothstep(0.45, 1.0, clamp(lum, 0.0, 1.2));
        effMask = maskV * (1.0 - 0.75 * hp);
      }
      c = max(c * pow(2.0, uVignette.x * 1.80 * effMask), vec3(0.0));
    }
  }

  vec3 srgb = linToSrgb(softRolloff(c));

  // Translucent ruby mask coverage overlay when hovering/editing a mask layer
  if (uMaskOverlayIdx >= 0 && overlayMaskAlpha > 0.005) {
    srgb = mix(srgb, vec3(0.90, 0.28, 0.30), overlayMaskAlpha * 0.48);
  }

  // Alt-drag Whites / Blacks threshold mask
  if (uThreshold == 1) {
    vec3 over = step(vec3(0.985), srgb);
    fragColor = vec4(over, 1.0);
    return;
  }
  if (uThreshold == 2) {
    vec3 under = vec3(1.0) - step(vec3(0.015), srgb);
    fragColor = vec4(vec3(1.0) - under, 1.0);
    return;
  }

  // J clipping zebra
  if (uClipping == 1) {
    if (srgb.r >= 0.992 || srgb.g >= 0.992 || srgb.b >= 0.992) {
      fragColor = vec4(0.93, 0.30, 0.26, 1.0);
      return;
    }
    if (srgb.r <= 0.008 && srgb.g <= 0.008 && srgb.b <= 0.008) {
      fragColor = vec4(0.24, 0.49, 0.95, 1.0);
      return;
    }
  }

  fragColor = vec4(srgb, 1.0);
}
`;

export function computeWbLinearGains(recipe: EditRecipe): [number, number, number] {
  const { mode, temp, tint } = recipe.wb;
  if (mode === 'as_shot' && Math.abs(temp - 5500) < 1e-3 && Math.abs(tint) < 1e-3) {
    return [1, 1, 1];
  }
  const t = Math.max(2000, Math.min(20000, temp));
  const ti = Math.max(-150, Math.min(150, tint));
  const miredRef = 1_000_000 / 5500;
  const miredCur = 1_000_000 / t;
  const warm = Math.max(-1.35, Math.min(1.35, (miredRef - miredCur) / 140));
  const tintNorm = Math.max(-1, Math.min(1, ti / 150));
  const r = Math.pow(2, warm * 0.52 + tintNorm * 0.22);
  const g = Math.pow(2, -tintNorm * 0.34);
  const b = Math.pow(2, -warm * 0.58 + tintNorm * 0.22);
  const norm = Math.max(1e-4, 0.2126 * r + 0.7152 * g + 0.0722 * b);
  return [r / norm, g / norm, b / norm];
}

export function histogramRenderParams(recipe: EditRecipe): RenderParams {
  return {
    recipe,
    cropPreviewMode: false,
    showOriginal: false,
    splitPosition: null,
    splitAxis: 'vertical',
    splitSwap: false,
    clippingWarning: false,
    thresholdMode: 'none',
  };
}

export function computeHistogramSurfaceSize(
  texWidth: number,
  texHeight: number,
  recipe: EditRecipe,
  maxEdge = 256,
): { width: number; height: number } {
  const rot = recipe.geometry.rotate_90;
  const swapped = rot === 90 || rot === 270;
  const baseW = Math.max(1, swapped ? texHeight : texWidth);
  const baseH = Math.max(1, swapped ? texWidth : texHeight);
  const crop = recipe.geometry.crop;
  const effW = Math.max(1, baseW * (crop ? Math.max(0.01, crop.width) : 1));
  const effH = Math.max(1, baseH * (crop ? Math.max(0.01, crop.height) : 1));
  const scale = maxEdge / Math.max(effW, effH);
  return {
    width: Math.max(16, Math.round(effW * scale)),
    height: Math.max(16, Math.round(effH * scale)),
  };
}

export function computeHistogramFromRgba(data: ArrayLike<number>): LiveHistogram | null {
  const red = new Array<number>(256).fill(0);
  const green = new Array<number>(256).fill(0);
  const blue = new Array<number>(256).fill(0);
  const luma = new Array<number>(256).fill(0);
  let shadowClip = 0;
  let highlightClip = 0;
  let total = 0;
  for (let i = 0; i + 3 < data.length; i += 4) {
    if (data[i + 3] === 0) continue;
    const r = data[i];
    const g = data[i + 1];
    const b = data[i + 2];
    red[r]++;
    green[g]++;
    blue[b]++;
    const y = Math.min(255, Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b));
    luma[y]++;
    if (r <= 2 && g <= 2 && b <= 2) shadowClip++;
    if (r >= 253 || g >= 253 || b >= 253) highlightClip++;
    total++;
  }
  if (total === 0) return null;
  return {
    red,
    green,
    blue,
    luma,
    shadowClipped: shadowClip / total > 0.005,
    highlightClipped: highlightClip / total > 0.005,
  };
}

export class EditWebglEngine {
  private canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext | null = null;
  private program: WebGLProgram | null = null;
  private texture: WebGLTexture | null = null;
  private beforeTexture: WebGLTexture | null = null;
  private beforeImage: HTMLImageElement | null = null;
  private curveTexture: WebGLTexture | null = null;
  private histFbo: WebGLFramebuffer | null = null;
  private histTex: WebGLTexture | null = null;
  private histFboW = 0;
  private histFboH = 0;
  private histPixels: Uint8Array | null = null;
  private lastCurveKey = '';
  private curveFloatSupported: boolean | null = null;
  private vao: WebGLVertexArrayObject | null = null;
  private uniforms: Record<string, WebGLUniformLocation | null> = {};
  private sourceImage: HTMLImageElement | null = null;
  private texWidth = 1;
  private texHeight = 1;
  private sampleCanvas: HTMLCanvasElement;
  private sampleCtx: CanvasRenderingContext2D | null;
  private histCanvas: HTMLCanvasElement;
  private histCtx: CanvasRenderingContext2D | null;
  private lastRenderArgs: { params: RenderParams; width: number; height: number } | null = null;
  private onContextLostHandler: (e: Event) => void;
  private onContextRestoredHandler: () => void;

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    this.sampleCanvas = document.createElement('canvas');
    this.sampleCtx = this.sampleCanvas.getContext('2d', { willReadFrequently: true });
    this.histCanvas = document.createElement('canvas');
    this.histCanvas.width = 256;
    this.histCanvas.height = 170;
    this.histCtx = this.histCanvas.getContext('2d', { willReadFrequently: true });
    this.onContextLostHandler = (e: Event) => {
      e.preventDefault();
      this.texture = null;
      this.beforeTexture = null;
      this.curveTexture = null;
      this.histFbo = null;
      this.histTex = null;
      this.histFboW = 0;
      this.histFboH = 0;
      this.vao = null;
      this.program = null;
      this.lastCurveKey = '';
      this.curveFloatSupported = null;
    };
    this.onContextRestoredHandler = () => {
      this.initWebgl();
      if (this.sourceImage) {
        this.uploadSourceTexture(this.sourceImage, false);
      }
      if (this.beforeImage && this.gl && !this.gl.isContextLost()) {
        const uploaded = this.createUploadedTexture(this.gl, this.beforeImage);
        if (uploaded) this.beforeTexture = uploaded.tex;
      }
      if (this.lastRenderArgs) {
        this.render(
          this.lastRenderArgs.params,
          this.lastRenderArgs.width,
          this.lastRenderArgs.height,
        );
      }
    };
    this.canvas.addEventListener('webglcontextlost', this.onContextLostHandler);
    this.canvas.addEventListener('webglcontextrestored', this.onContextRestoredHandler);
    this.initWebgl();
  }

  private initWebgl(): void {
    try {
      const gl = this.canvas.getContext('webgl2', {
        alpha: false,
        antialias: false,
        premultipliedAlpha: false,
        preserveDrawingBuffer: true,
      });
      if (!gl) return;
      const vs = compileShader(gl, gl.VERTEX_SHADER, VERT_SRC);
      const fs = compileShader(gl, gl.FRAGMENT_SHADER, FRAG_SRC);
      if (!vs || !fs) return;
      const prog = gl.createProgram();
      if (!prog) return;
      gl.attachShader(prog, vs);
      gl.attachShader(prog, fs);
      gl.linkProgram(prog);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
        gl.deleteProgram(prog);
        return;
      }
      this.gl = gl;
      this.program = prog;
      this.vao = gl.createVertexArray();
      const names = [
        'uTex', 'uBeforeTex', 'uHasBeforeTex', 'uTexSize', 'uCrop', 'uAngleRad', 'uRotate90', 'uFlip',
        'uCropPreview', 'uShowOriginal', 'uSplitX', 'uSplitAxis', 'uSplitSwap', 'uClipping', 'uThreshold',
        'uDistortion', 'uVignetting', 'uTca', 'uWbGain', 'uExposure',
        'uContrast', 'uHighlights', 'uShadows', 'uWhites', 'uBlacks', 'uPresence',
        'uVibrance', 'uSaturation', 'uDensity',
        'uHasCalibration', 'uCalRow0', 'uCalRow1', 'uCalRow2', 'uHasCalShadowTint', 'uCalShadowGain',
        'uHasColorGrading', 'uCgShTint', 'uCgMidTint', 'uCgHiTint', 'uCgLuma', 'uCgEdges',
        'uVignette', 'uVignetteHp', 'uGrain',
        'uChromaNr', 'uLumaNr', 'uSharpness', 'uSharpMask',
        'uCurveLut', 'uHasCurve', 'uHasLumaCurve', 'uLumaBlackLin',
        'uHasHsl', 'uHsl',
        'uMaskCount', 'uMaskOverlayIdx', 'uMaskAdjA', 'uMaskAdjB', 'uMaskAdjC', 'uMaskAdjD',
        'uMaskShapeCount', 'uMaskShapeMeta', 'uMaskShapeA', 'uMaskShapeB',
      ];
      for (const n of names) {
        this.uniforms[n] = gl.getUniformLocation(prog, n);
      }
    } catch {
      this.gl = null;
    }
  }

  public isWebglActive(): boolean {
    return this.gl !== null && this.program !== null;
  }

  public getMaxTextureSize(): number {
    const gl = this.gl;
    if (!gl || gl.isContextLost()) return 8192;
    return Math.min(Math.max(1024, Number(gl.getParameter(gl.MAX_TEXTURE_SIZE)) || 8192), 16384);
  }

  public setImage(image: HTMLImageElement): void {
    this.sourceImage = image;
    this.texWidth = Math.max(1, image.naturalWidth || image.width || 1);
    this.texHeight = Math.max(1, image.naturalHeight || image.height || 1);

    // Populate small sampling canvas for W eyedropper
    const sMax = 512;
    const scale = Math.min(1, sMax / Math.max(this.texWidth, this.texHeight));
    this.sampleCanvas.width = Math.max(1, Math.round(this.texWidth * scale));
    this.sampleCanvas.height = Math.max(1, Math.round(this.texHeight * scale));
    this.sampleCtx?.drawImage(image, 0, 0, this.sampleCanvas.width, this.sampleCanvas.height);

    this.uploadSourceTexture(image, false);
  }

  /**
   * Seamlessly hot-swaps a higher-resolution source texture (`p2560` -> `full` or super-res)
   * without touching `sampleCanvas`, clearing the screen, or resetting zoom/histogram.
   */
  public upgradeSourceImage(image: HTMLImageElement): void {
    this.sourceImage = image;
    this.uploadSourceTexture(image, true);
  }

  /**
   * Optional 1× original comparison texture used when super-resolution is active so holding `\`
   * or dragging the `Y` split divider compares 1× original vs 2×/4× super-resolved pixels.
   */
  public setBeforeImage(image: HTMLImageElement | null): void {
    if (this.beforeImage === image) return;
    this.beforeImage = image;
    const gl = this.gl;
    if (!gl || gl.isContextLost()) return;
    if (!image) {
      if (this.beforeTexture) {
        gl.deleteTexture(this.beforeTexture);
        this.beforeTexture = null;
      }
      return;
    }
    const nextTex = this.createUploadedTexture(gl, image);
    if (!nextTex) return;
    const oldTex = this.beforeTexture;
    this.beforeTexture = nextTex.tex;
    if (oldTex) gl.deleteTexture(oldTex);
    if (
      this.lastRenderArgs &&
      (this.lastRenderArgs.params.showOriginal || this.lastRenderArgs.params.splitPosition !== null)
    ) {
      this.render(
        this.lastRenderArgs.params,
        this.lastRenderArgs.width,
        this.lastRenderArgs.height,
      );
    }
  }

  private createUploadedTexture(
    gl: WebGL2RenderingContext,
    image: HTMLImageElement,
  ): { tex: WebGLTexture; width: number; height: number } | null {
    const tex = gl.createTexture();
    if (!tex) return null;
    const srcW = Math.max(1, image.naturalWidth || image.width || 1);
    const srcH = Math.max(1, image.naturalHeight || image.height || 1);
    let width = srcW;
    let height = srcH;
    const maxTex = this.getMaxTextureSize();
    let source: TexImageSource = image;
    if (srcW > maxTex || srcH > maxTex) {
      const s = maxTex / Math.max(srcW, srcH);
      const dw = Math.max(1, Math.round(srcW * s));
      const dh = Math.max(1, Math.round(srcH * s));
      const off = document.createElement('canvas');
      off.width = dw;
      off.height = dh;
      const ctx = off.getContext('2d');
      if (ctx) {
        ctx.drawImage(image, 0, 0, dw, dh);
        source = off;
        width = dw;
        height = dh;
      }
    }
    // Drain any pre-existing GL error before checking our upload.
    while (gl.getError() !== gl.NO_ERROR) {
      /* drain */
    }
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
    gl.generateMipmap(gl.TEXTURE_2D);
    if (gl.getError() !== gl.NO_ERROR) {
      gl.deleteTexture(tex);
      return null;
    }
    return { tex, width, height };
  }

  private uploadSourceTexture(image: HTMLImageElement, redrawImmediately: boolean): void {
    const gl = this.gl;
    if (!gl || gl.isContextLost()) return;
    const uploaded = this.createUploadedTexture(gl, image);
    if (!uploaded) return;
    const oldTex = this.texture;
    this.texture = uploaded.tex;
    this.texWidth = uploaded.width;
    this.texHeight = uploaded.height;
    if (redrawImmediately && this.lastRenderArgs && this.program) {
      // Re-run full render() so backing canvas expands past 4096px when upgrading p2560 -> full/super-res
      // while preserving zero-flicker atomic swap in the exact same JS turn.
      this.render(
        this.lastRenderArgs.params,
        this.lastRenderArgs.width,
        this.lastRenderArgs.height,
      );
    }
    if (oldTex) gl.deleteTexture(oldTex);
  }

  /** Maps displayed normalized coordinates through geometry/optics inverse transform into source UV. */
  private mapDisplayToSourceUv(
    normX: number,
    normY: number,
    recipe?: EditRecipe,
    cropPreviewMode = false,
  ): [number, number] {
    if (!recipe) return [normX, normY];
    const g = recipe.geometry;
    const swapped = g.rotate_90 === 90 || g.rotate_90 === 270;
    const orientAspect = swapped
      ? this.texHeight / Math.max(this.texWidth, 1)
      : this.texWidth / Math.max(this.texHeight, 1);
    const crop = g.crop ?? { x: 0, y: 0, width: 1, height: 1 };
    let px = cropPreviewMode ? normX : crop.x + normX * crop.width;
    let py = cropPreviewMode ? normY : crop.y + normY * crop.height;

    const angleRad = (g.angle * Math.PI) / 180;
    if (Math.abs(angleRad) > 0.0001) {
      const ca = Math.cos(-angleRad);
      const sa = Math.sin(-angleRad);
      const dx = (px - 0.5) * orientAspect;
      const dy = py - 0.5;
      const rx = dx * ca - dy * sa;
      const ry = dx * sa + dy * ca;
      px = rx / orientAspect + 0.5;
      py = ry + 0.5;
    }
    if (g.flip_h) px = 1 - px;
    if (g.flip_v) py = 1 - py;

    let sx = px;
    let sy = py;
    if (g.rotate_90 === 90) {
      sx = py;
      sy = 1 - px;
    } else if (g.rotate_90 === 180) {
      sx = 1 - px;
      sy = 1 - py;
    } else if (g.rotate_90 === 270) {
      sx = 1 - py;
      sy = px;
    }

    if (recipe.optics.enabled && Math.abs(recipe.optics.distortion) > 0.001) {
      const k1 = (recipe.optics.distortion / 100) * 0.22;
      let dcx = sx - 0.5;
      let dcy = sy - 0.5;
      if (k1 > 0) {
        dcx /= 1 + 2 * k1;
        dcy /= 1 + 2 * k1;
      }
      const r2 = dcx * dcx + dcy * dcy;
      sx = 0.5 + dcx * (1 + k1 * r2 * 4);
      sy = 0.5 + dcy * (1 + k1 * r2 * 4);
    }
    return [Math.max(0, Math.min(1, sx)), Math.max(0, Math.min(1, sy))];
  }

  /** Samples a 5x5 average sRGB triplet from the unedited base image for WB eyedropper. */
  public sampleSourceRgb(
    normX: number,
    normY: number,
    recipe?: EditRecipe,
    cropPreviewMode = false,
  ): [number, number, number] | null {
    if (!this.sampleCtx || !this.sourceImage) return null;
    const [sx, sy] = this.mapDisplayToSourceUv(normX, normY, recipe, cropPreviewMode);
    const w = this.sampleCanvas.width;
    const h = this.sampleCanvas.height;
    const cx = Math.max(0, Math.min(w - 1, Math.round(sx * w)));
    const cy = Math.max(0, Math.min(h - 1, Math.round(sy * h)));
    const x0 = Math.max(0, cx - 2);
    const y0 = Math.max(0, cy - 2);
    const sw = Math.min(5, w - x0);
    const sh = Math.min(5, h - y0);
    try {
      const data = this.sampleCtx.getImageData(x0, y0, sw, sh).data;
      let r = 0;
      let g = 0;
      let b = 0;
      const count = sw * sh;
      for (let i = 0; i < data.length; i += 4) {
        r += data[i];
        g += data[i + 1];
        b += data[i + 2];
      }
      return [r / count, g / count, b / count];
    } catch {
      return null;
    }
  }

  public render(params: RenderParams, displayWidth: number, displayHeight: number): void {
    this.lastRenderArgs = { params, width: displayWidth, height: displayHeight };
    if (!this.sourceImage) return;
    const gl = this.gl;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    let targetW = Math.max(1, Math.round(displayWidth * dpr));
    let targetH = Math.max(1, Math.round(displayHeight * dpr));

    // Clamp backing buffer cleanly below GPU MAX_RENDERBUFFER_SIZE and browser canvas pixel ceiling
    // while preserving exact aspect ratio, so zooming to 200%–800% never triggers silent buffer clamping
    // or shifts cursor-anchored coordinates.
    const glMax = gl
      ? Math.min(
          Number(gl.getParameter(gl.MAX_RENDERBUFFER_SIZE)) || 8192,
          Number(gl.getParameter(gl.MAX_TEXTURE_SIZE)) || 8192,
          8192,
        )
      : 4096;
    const maxEdge = Math.min(glMax, Math.max(this.texWidth, this.texHeight, 4096));
    const longest = Math.max(targetW, targetH);
    if (longest > maxEdge) {
      const s = maxEdge / longest;
      targetW = Math.max(1, Math.round(targetW * s));
      targetH = Math.max(1, Math.round(targetH * s));
    }
    const maxPixels = 36_000_000;
    if (targetW * targetH > maxPixels) {
      const s = Math.sqrt(maxPixels / (targetW * targetH));
      targetW = Math.max(1, Math.round(targetW * s));
      targetH = Math.max(1, Math.round(targetH * s));
    }

    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
    }

    if (!gl || !this.program || !this.texture) {
      this.renderCanvas2dFallback(params);
      return;
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    this.drawWebgl(params, gl.drawingBufferWidth, gl.drawingBufferHeight);
  }

  private drawWebgl(params: RenderParams, viewportW: number, viewportH: number): void {
    const gl = this.gl;
    if (!gl || !this.program || !this.texture) return;

    const r = params.recipe;
    const crop: Crop = r.geometry.crop ?? { x: 0, y: 0, width: 1, height: 1 };
    const wb = computeWbLinearGains(r);

    gl.viewport(0, 0, viewportW, viewportH);
    gl.useProgram(this.program);
    gl.bindVertexArray(this.vao);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.uniform1i(this.uniforms.uTex, 0);

    if (this.beforeTexture) {
      gl.activeTexture(gl.TEXTURE2);
      gl.bindTexture(gl.TEXTURE_2D, this.beforeTexture);
      gl.uniform1i(this.uniforms.uBeforeTex, 2);
      gl.uniform1i(this.uniforms.uHasBeforeTex, 1);
    } else {
      gl.uniform1i(this.uniforms.uHasBeforeTex, 0);
    }
    gl.uniform2f(this.uniforms.uTexSize, this.texWidth, this.texHeight);
    gl.uniform4f(this.uniforms.uCrop, crop.x, crop.y, crop.width, crop.height);
    gl.uniform1f(this.uniforms.uAngleRad, (r.geometry.angle * Math.PI) / 180);
    gl.uniform1i(this.uniforms.uRotate90, r.geometry.rotate_90);
    gl.uniform2f(this.uniforms.uFlip, r.geometry.flip_h ? 1 : 0, r.geometry.flip_v ? 1 : 0);
    gl.uniform1i(this.uniforms.uCropPreview, params.cropPreviewMode ? 1 : 0);
    gl.uniform1i(this.uniforms.uShowOriginal, params.showOriginal ? 1 : 0);
    gl.uniform1f(this.uniforms.uSplitX, params.splitPosition ?? -1);
    gl.uniform1i(this.uniforms.uSplitAxis, params.splitAxis === 'horizontal' ? 1 : 0);
    gl.uniform1i(this.uniforms.uSplitSwap, params.splitSwap ? 1 : 0);
    gl.uniform1i(this.uniforms.uClipping, params.clippingWarning ? 1 : 0);
    gl.uniform1i(
      this.uniforms.uThreshold,
      params.thresholdMode === 'whites' ? 1 : params.thresholdMode === 'blacks' ? 2 : 0,
    );

    gl.uniform1f(this.uniforms.uDistortion, r.optics.enabled ? r.optics.distortion / 100 : 0);
    gl.uniform1f(this.uniforms.uVignetting, r.optics.enabled ? r.optics.vignetting / 100 : 0);
    gl.uniform1i(this.uniforms.uTca, r.optics.enabled && r.optics.tca_enabled ? 1 : 0);

    gl.uniform3f(this.uniforms.uWbGain, wb[0], wb[1], wb[2]);
    gl.uniform1f(this.uniforms.uExposure, r.tone.exposure);
    gl.uniform1f(this.uniforms.uContrast, r.tone.contrast / 100);
    gl.uniform1f(this.uniforms.uHighlights, r.tone.highlights / 100);
    gl.uniform1f(this.uniforms.uShadows, r.tone.shadows / 100);
    gl.uniform1f(this.uniforms.uWhites, r.tone.whites / 100);
    gl.uniform1f(this.uniforms.uBlacks, r.tone.blacks / 100);
    gl.uniform4f(
      this.uniforms.uPresence,
      (r.presence?.dehaze ?? 0) / 100,
      (r.presence?.clarity ?? 0) / 100,
      (r.presence?.texture ?? 0) / 100,
      (r.presence?.orton ?? 0) / 100,
    );
    gl.uniform1f(this.uniforms.uVibrance, r.color.vibrance / 100);
    gl.uniform1f(this.uniforms.uSaturation, r.color.saturation / 100);
    gl.uniform1f(this.uniforms.uDensity, (r.color.density ?? 0) / 100);

    const hasCal = !isCalibrationIdentity(r.calibration);
    gl.uniform1i(this.uniforms.uHasCalibration, hasCal ? 1 : 0);
    if (hasCal && r.calibration) {
      const cal: CalibrationEdit = r.calibration;
      const nVal = 1 / Math.sqrt(3);
      const prims: Array<[[number, number, number], number, number]> = [
        [[1, 0, 0], cal.red.hue, cal.red.sat],
        [[0, 1, 0], cal.green.hue, cal.green.sat],
        [[0, 0, 1], cal.blue.hue, cal.blue.sat],
      ];
      const cols: Array<[number, number, number]> = [
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 1],
      ];
      for (let ci = 0; ci < 3; ci++) {
        const [e, hue, sat] = prims[ci];
        const theta = (hue / 100) * 0.43633231;
        const st = Math.sin(theta);
        const ct = Math.cos(theta);
        const cross: [number, number, number] = [
          nVal * e[2] - nVal * e[1],
          nVal * e[0] - nVal * e[2],
          nVal * e[1] - nVal * e[0],
        ];
        const dotNe = nVal * (e[0] + e[1] + e[2]);
        const vr: [number, number, number] = [
          e[0] * ct + cross[0] * st + nVal * dotNe * (1 - ct),
          e[1] * ct + cross[1] * st + nVal * dotNe * (1 - ct),
          e[2] * ct + cross[2] * st + nVal * dotNe * (1 - ct),
        ];
        const yi = 0.2126 * vr[0] + 0.7152 * vr[1] + 0.0722 * vr[2];
        const ks = Math.max(0.25, Math.min(1.75, 1 + (sat / 100) * 0.65));
        cols[ci] = [yi + (vr[0] - yi) * ks, yi + (vr[1] - yi) * ks, yi + (vr[2] - yi) * ks];
      }
      const rows: Array<[number, number, number]> = [
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 1],
      ];
      for (let ri = 0; ri < 3; ri++) {
        const wOut = Math.max(1e-4, cols[0][ri] + cols[1][ri] + cols[2][ri]);
        rows[ri] = [cols[0][ri] / wOut, cols[1][ri] / wOut, cols[2][ri] / wOut];
      }
      gl.uniform3f(this.uniforms.uCalRow0, rows[0][0], rows[0][1], rows[0][2]);
      gl.uniform3f(this.uniforms.uCalRow1, rows[1][0], rows[1][1], rows[1][2]);
      gl.uniform3f(this.uniforms.uCalRow2, rows[2][0], rows[2][1], rows[2][2]);
      const stNorm = cal.shadow_tint / 100;
      const hasSt = Math.abs(stNorm) > 1e-4;
      gl.uniform1i(this.uniforms.uHasCalShadowTint, hasSt ? 1 : 0);
      if (hasSt) {
        const gr = Math.pow(2, stNorm * 0.16);
        const gg = Math.pow(2, -stNorm * 0.24);
        const gb = Math.pow(2, stNorm * 0.16);
        const norm = Math.max(1e-4, 0.2126 * gr + 0.7152 * gg + 0.0722 * gb);
        gl.uniform3f(this.uniforms.uCalShadowGain, gr / norm, gg / norm, gb / norm);
      }
    }

    const hasCg = !isColorGradingIdentity(r.color_grading);
    gl.uniform1i(this.uniforms.uHasColorGrading, hasCg ? 1 : 0);
    if (hasCg && r.color_grading) {
      const wheelTint = (w: ColorWheel): [number, number, number] => {
        const sat = w.sat / 100;
        if (sat <= 1e-4) return [0, 0, 0];
        const rad = (w.hue * Math.PI) / 180;
        const a = Math.cos(rad);
        const b = Math.sin(rad);
        const dl = 0.39633778 * a + 0.21580376 * b;
        const dm = -0.10556135 * a - 0.06385417 * b;
        const ds = -0.08948418 * a - 1.29148555 * b;
        const tr = 4.07674166 * dl - 3.30771159 * dm + 0.23096993 * ds;
        const tg = -1.268438 * dl + 2.6097574 * dm - 0.3413194 * ds;
        const tb = -0.00419609 * dl - 0.70341861 * dm + 1.7076147 * ds;
        const y = 0.2126 * tr + 0.7152 * tg + 0.0722 * tb;
        const zr = tr - y;
        const zg = tg - y;
        const zb = tb - y;
        const len = Math.max(1e-5, Math.hypot(zr, zg, zb));
        const sc = (sat * 0.22) / len;
        return [zr * sc, zg * sc, zb * sc];
      };
      const shT = wheelTint(r.color_grading.shadows);
      const midT = wheelTint(r.color_grading.midtones);
      const hiT = wheelTint(r.color_grading.highlights);
      const bal = (r.color_grading.balance / 100) * 0.25;
      const bw = 0.18 + (r.color_grading.blending / 100) * 0.32;
      gl.uniform3f(this.uniforms.uCgShTint, shT[0], shT[1], shT[2]);
      gl.uniform3f(this.uniforms.uCgMidTint, midT[0], midT[1], midT[2]);
      gl.uniform3f(this.uniforms.uCgHiTint, hiT[0], hiT[1], hiT[2]);
      gl.uniform3f(
        this.uniforms.uCgLuma,
        (r.color_grading.shadows.luma / 100) * 0.35,
        (r.color_grading.midtones.luma / 100) * 0.35,
        (r.color_grading.highlights.luma / 100) * 0.35,
      );
      gl.uniform4f(
        this.uniforms.uCgEdges,
        0.15 + bal - bw * 0.5,
        0.5 + bal + bw * 0.5,
        0.5 + bal - bw * 0.5,
        0.85 + bal + bw * 0.5,
      );
    }

    gl.uniform4f(
      this.uniforms.uVignette,
      (r.vignette?.amount ?? 0) / 100,
      (r.vignette?.midpoint ?? 50) / 100,
      (r.vignette?.roundness ?? 0) / 100,
      (r.vignette?.feather ?? 50) / 100,
    );
    gl.uniform1f(this.uniforms.uVignetteHp, (r.vignette?.highlight_protect ?? 50) / 100);
    gl.uniform3f(
      this.uniforms.uGrain,
      (r.grain?.amount ?? 0) / 100,
      r.grain?.size ?? 25,
      r.grain?.roughness ?? 50,
    );

    gl.uniform1f(this.uniforms.uChromaNr, r.detail.chroma / 100);
    gl.uniform1f(this.uniforms.uLumaNr, r.detail.luma / 100);
    gl.uniform1f(this.uniforms.uSharpness, r.detail.sharpness / 100);
    gl.uniform1f(this.uniforms.uSharpMask, (r.detail.sharpness_mask / 100) * 0.08);

    const hasChannelCurve =
      !isCurveChannelIdentity(r.curve.rgb) ||
      !isCurveChannelIdentity(r.curve.red) ||
      !isCurveChannelIdentity(r.curve.green) ||
      !isCurveChannelIdentity(r.curve.blue);
    const hasLumaCurve = !isCurveChannelIdentity(r.curve.luma);
    const hasCurve = hasChannelCurve || hasLumaCurve;
    gl.uniform1i(this.uniforms.uHasCurve, hasChannelCurve ? 1 : 0);
    gl.uniform1i(this.uniforms.uHasLumaCurve, hasLumaCurve ? 1 : 0);
    if (hasCurve) {
      const lumaLut = buildCurveLut(r.curve.luma);
      const lbS = lumaLut[0];
      const lbLin = lbS <= 0.04045 ? lbS / 12.92 : Math.pow((lbS + 0.055) / 1.055, 2.4);
      gl.uniform1f(this.uniforms.uLumaBlackLin, lbLin);
      const curveKey = JSON.stringify(r.curve);
      if (!this.curveTexture) {
        this.curveTexture = gl.createTexture();
      }
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, this.curveTexture);
      if (curveKey !== this.lastCurveKey) {
        this.lastCurveKey = curveKey;
        const rgbLut = buildCurveLut(r.curve.rgb);
        const rLut = buildCurveLut(r.curve.red);
        const gLut = buildCurveLut(r.curve.green);
        const bLut = buildCurveLut(r.curve.blue);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
        if (this.curveFloatSupported !== false) {
          const lutFloats = new Float32Array(256 * 2 * 4);
          for (let i = 0; i < 256; i++) {
            lutFloats[i * 4] = rLut[i];
            lutFloats[i * 4 + 1] = gLut[i];
            lutFloats[i * 4 + 2] = bLut[i];
            lutFloats[i * 4 + 3] = rgbLut[i];
            const row1 = (256 + i) * 4;
            lutFloats[row1] = lumaLut[i];
            lutFloats[row1 + 1] = lumaLut[i];
            lutFloats[row1 + 2] = lumaLut[i];
            lutFloats[row1 + 3] = 1;
          }
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, 256, 2, 0, gl.RGBA, gl.FLOAT, lutFloats);
          if (this.curveFloatSupported === null) {
            this.curveFloatSupported = gl.getError() === gl.NO_ERROR;
          }
        }
        if (this.curveFloatSupported === false) {
          const lutBytes = new Uint8Array(256 * 2 * 4);
          for (let i = 0; i < 256; i++) {
            lutBytes[i * 4] = Math.round(rLut[i] * 255);
            lutBytes[i * 4 + 1] = Math.round(gLut[i] * 255);
            lutBytes[i * 4 + 2] = Math.round(bLut[i] * 255);
            lutBytes[i * 4 + 3] = Math.round(rgbLut[i] * 255);
            const row1 = (256 + i) * 4;
            const lv = Math.round(lumaLut[i] * 255);
            lutBytes[row1] = lv;
            lutBytes[row1 + 1] = lv;
            lutBytes[row1 + 2] = lv;
            lutBytes[row1 + 3] = 255;
          }
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 2, 0, gl.RGBA, gl.UNSIGNED_BYTE, lutBytes);
        }
      }
      gl.uniform1i(this.uniforms.uCurveLut, 1);
      gl.activeTexture(gl.TEXTURE0);
    }

    // 8-band HSL Color Mixer uniforms
    const hasHsl = !isHslIdentity(r.hsl);
    gl.uniform1i(this.uniforms.uHasHsl, hasHsl ? 1 : 0);
    if (hasHsl) {
      const hslArr = new Float32Array(8 * 3);
      for (let i = 0; i < 8; i++) {
        const ch = r.hsl[HSL_COLORS[i].key];
        hslArr[i * 3] = ch.h / 100;
        hslArr[i * 3 + 1] = ch.s / 100;
        hslArr[i * 3 + 2] = ch.l / 100;
      }
      gl.uniform3fv(this.uniforms.uHsl, hslArr);
    }

    // Parametric Local Masks uniforms (upload active layers + optional overlay target layer)
    const overlayId = params.maskOverlayId ?? null;
    const renderLayers = (r.masks ?? [])
      .filter((m) => {
        if (!m.shapes.length) return false;
        if (overlayId && m.id === overlayId) return true;
        return m.enabled && m.opacity > 1e-4 && !isMaskAdjustmentsIdentity(m.adjustments);
      })
      .slice(0, MAX_MASKS);

    gl.uniform1i(this.uniforms.uMaskCount, renderLayers.length);
    let overlayIdx = -1;
    if (renderLayers.length > 0) {
      const adjA = new Float32Array(MAX_MASKS * 4);
      const adjB = new Float32Array(MAX_MASKS * 4);
      const adjC = new Float32Array(MAX_MASKS * 4);
      const adjD = new Float32Array(MAX_MASKS * 4);
      const maxTotalShapes = MAX_MASKS * MAX_SHAPES_PER_MASK;
      const shapeMeta = new Int32Array(maxTotalShapes * 4);
      const shapeA = new Float32Array(maxTotalShapes * 4);
      const shapeB = new Float32Array(maxTotalShapes * 4);
      let sCount = 0;

      for (let mi = 0; mi < renderLayers.length; mi++) {
        const layer = renderLayers[mi];
        if (overlayId && layer.id === overlayId) overlayIdx = mi;
        const activeEff = layer.enabled ? 1 : 0;
        const a = layer.adjustments;
        adjA[mi * 4] = a.exposure * activeEff;
        adjA[mi * 4 + 1] = (a.contrast / 100) * activeEff;
        adjA[mi * 4 + 2] = (a.highlights / 100) * activeEff;
        adjA[mi * 4 + 3] = (a.shadows / 100) * activeEff;

        adjB[mi * 4] = (a.whites / 100) * activeEff;
        adjB[mi * 4 + 1] = (a.blacks / 100) * activeEff;
        adjB[mi * 4 + 2] = (a.temp / 100) * activeEff;
        adjB[mi * 4 + 3] = (a.tint / 100) * activeEff;

        adjC[mi * 4] = (a.saturation / 100) * activeEff;
        adjC[mi * 4 + 1] = (a.clarity / 100) * activeEff;
        adjC[mi * 4 + 2] = layer.opacity / 100;
        adjC[mi * 4 + 3] = layer.invert ? 1 : 0;

        adjD[mi * 4] = (((a.hue ?? 0) * Math.PI) / 180) * activeEff;
        adjD[mi * 4 + 1] = ((a.dehaze ?? 0) / 100) * activeEff;
        adjD[mi * 4 + 2] = ((a.texture ?? 0) / 100) * activeEff;
        adjD[mi * 4 + 3] = 0;

        for (let j = 0; j < Math.min(layer.shapes.length, MAX_SHAPES_PER_MASK); j++) {
          if (sCount >= maxTotalShapes) break;
          const sh = layer.shapes[j];
          if (sh.kind === 'semantic') continue;
          const kindCode =
            sh.kind === 'linear' ? 0 : sh.kind === 'radial' ? 1 : sh.kind === 'luma_range' ? 2 : 3;
          const opCode = sh.op === 'subtract' ? 1 : sh.op === 'intersect' ? 2 : 0;
          shapeMeta[sCount * 4] = mi;
          shapeMeta[sCount * 4 + 1] = kindCode;
          shapeMeta[sCount * 4 + 2] = opCode;
          shapeMeta[sCount * 4 + 3] = sh.invert ? 1 : 0;

          if (sh.kind === 'linear') {
            shapeA[sCount * 4] = sh.x0;
            shapeA[sCount * 4 + 1] = sh.y0;
            shapeA[sCount * 4 + 2] = sh.x1;
            shapeA[sCount * 4 + 3] = sh.y1;
          } else if (sh.kind === 'radial') {
            shapeA[sCount * 4] = sh.cx;
            shapeA[sCount * 4 + 1] = sh.cy;
            shapeA[sCount * 4 + 2] = sh.rx;
            shapeA[sCount * 4 + 3] = sh.ry;
            shapeB[sCount * 4] = (-sh.rotation * Math.PI) / 180;
            shapeB[sCount * 4 + 1] = sh.feather / 100;
          } else if (sh.kind === 'luma_range') {
            shapeA[sCount * 4] = sh.min;
            shapeA[sCount * 4 + 1] = sh.max;
            shapeA[sCount * 4 + 2] = sh.feather;
          } else if (sh.kind === 'color_range') {
            shapeA[sCount * 4] = sh.hue;
            shapeA[sCount * 4 + 1] = sh.hue_width;
            shapeA[sCount * 4 + 2] = sh.min_sat;
            shapeA[sCount * 4 + 3] = sh.feather;
          }
          sCount++;
        }
      }
      gl.uniform1i(this.uniforms.uMaskOverlayIdx, overlayIdx);
      gl.uniform4fv(this.uniforms.uMaskAdjA, adjA);
      gl.uniform4fv(this.uniforms.uMaskAdjB, adjB);
      gl.uniform4fv(this.uniforms.uMaskAdjC, adjC);
      gl.uniform4fv(this.uniforms.uMaskAdjD, adjD);
      gl.uniform1i(this.uniforms.uMaskShapeCount, sCount);
      gl.uniform4iv(this.uniforms.uMaskShapeMeta, shapeMeta);
      gl.uniform4fv(this.uniforms.uMaskShapeA, shapeA);
      gl.uniform4fv(this.uniforms.uMaskShapeB, shapeB);
    } else {
      gl.uniform1i(this.uniforms.uMaskOverlayIdx, -1);
      gl.uniform1i(this.uniforms.uMaskShapeCount, 0);
    }

    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private renderCanvas2dToContext(
    ctx: CanvasRenderingContext2D,
    w: number,
    h: number,
    params: RenderParams,
  ): void {
    if (!this.sourceImage) return;
    ctx.save();
    ctx.clearRect(0, 0, w, h);
    if (!params.showOriginal) {
      const r = params.recipe;
      const brightness = Math.pow(2, r.tone.exposure * 0.65);
      const contrast = 1 + r.tone.contrast / 150;
      const saturate = Math.max(0, 1 + (r.color.saturation + r.color.vibrance * 0.5) / 100);
      ctx.filter = `brightness(${brightness.toFixed(3)}) contrast(${contrast.toFixed(3)}) saturate(${saturate.toFixed(3)})`;
      ctx.translate(w / 2, h / 2);
      ctx.rotate(((r.geometry.rotate_90 + r.geometry.angle) * Math.PI) / 180);
      ctx.scale(r.geometry.flip_h ? -1 : 1, r.geometry.flip_v ? -1 : 1);
      const crop = !params.cropPreviewMode ? r.geometry.crop : null;
      if (crop && (crop.width < 0.999 || crop.height < 0.999)) {
        const sw = this.sourceImage.naturalWidth || this.sourceImage.width;
        const sh = this.sourceImage.naturalHeight || this.sourceImage.height;
        ctx.drawImage(
          this.sourceImage,
          crop.x * sw,
          crop.y * sh,
          crop.width * sw,
          crop.height * sh,
          -w / 2,
          -h / 2,
          w,
          h,
        );
      } else {
        ctx.drawImage(this.sourceImage, -w / 2, -h / 2, w, h);
      }
    } else {
      ctx.drawImage(this.sourceImage, 0, 0, w, h);
    }
    ctx.restore();
  }

  private renderCanvas2dFallback(params: RenderParams): void {
    const ctx = this.canvas.getContext('2d');
    if (!ctx || !this.sourceImage) return;
    this.renderCanvas2dToContext(ctx, this.canvas.width, this.canvas.height, params);
  }

  private ensureHistogramFbo(gl: WebGL2RenderingContext, width: number, height: number): boolean {
    if (this.histFbo && this.histTex && this.histFboW === width && this.histFboH === height) {
      return true;
    }
    if (!this.histFbo) {
      this.histFbo = gl.createFramebuffer();
    }
    if (!this.histTex) {
      this.histTex = gl.createTexture();
    }
    if (!this.histFbo || !this.histTex) return false;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.histTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.histFbo);
    gl.framebufferTexture2D(
      gl.FRAMEBUFFER,
      gl.COLOR_ATTACHMENT0,
      gl.TEXTURE_2D,
      this.histTex,
      0,
    );
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      return false;
    }
    this.histFboW = width;
    this.histFboH = height;
    this.histPixels = new Uint8Array(width * height * 4);
    return true;
  }

  /**
   * Computes a 256-bin live histogram from a fixed-resolution offscreen render of the developed
   * full-frame (cropped) image. Completely decoupled from display zoom, split compare, showBefore,
   * clipping zebra overlay, threshold masks, and crop preview mode.
   */
  public computeLiveHistogram(
    recipeOverride?: EditRecipe,
    onSurface?: (surface: DevelopedSurface) => void,
  ): LiveHistogram | null {
    const recipe = recipeOverride ?? this.lastRenderArgs?.params.recipe;
    if (!this.sourceImage || !recipe) {
      return null;
    }
    const { width: hw, height: hh } = computeHistogramSurfaceSize(
      this.texWidth,
      this.texHeight,
      recipe,
    );
    const histParams = histogramRenderParams(recipe);
    const gl = this.gl;

    if (gl && this.program && this.texture && !gl.isContextLost()) {
      try {
        if (this.ensureHistogramFbo(gl, hw, hh) && this.histFbo && this.histPixels) {
          gl.bindFramebuffer(gl.FRAMEBUFFER, this.histFbo);
          try {
            this.drawWebgl(histParams, hw, hh);
            gl.readPixels(0, 0, hw, hh, gl.RGBA, gl.UNSIGNED_BYTE, this.histPixels);
          } finally {
            gl.bindFramebuffer(gl.FRAMEBUFFER, null);
          }
          onSurface?.({ width: hw, height: hh, data: this.histPixels, bottomUp: true });
          return computeHistogramFromRgba(this.histPixels);
        }
      } catch {
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      }
    }

    // Fallback when WebGL2 is unavailable: render directly from source image to offscreen 2D canvas.
    if (!this.histCtx) return null;
    try {
      if (this.histCanvas.width !== hw || this.histCanvas.height !== hh) {
        this.histCanvas.width = hw;
        this.histCanvas.height = hh;
      }
      this.renderCanvas2dToContext(this.histCtx, hw, hh, histParams);
      const data = this.histCtx.getImageData(0, 0, hw, hh).data;
      onSurface?.({ width: hw, height: hh, data, bottomUp: false });
      return computeHistogramFromRgba(data);
    } catch {
      return null;
    }
  }

  public dispose(): void {
    this.canvas.removeEventListener('webglcontextlost', this.onContextLostHandler);
    this.canvas.removeEventListener('webglcontextrestored', this.onContextRestoredHandler);
    const gl = this.gl;
    if (gl && !gl.isContextLost()) {
      if (this.texture) gl.deleteTexture(this.texture);
      if (this.beforeTexture) gl.deleteTexture(this.beforeTexture);
      if (this.curveTexture) gl.deleteTexture(this.curveTexture);
      if (this.histFbo) gl.deleteFramebuffer(this.histFbo);
      if (this.histTex) gl.deleteTexture(this.histTex);
      if (this.vao) gl.deleteVertexArray(this.vao);
      if (this.program) gl.deleteProgram(this.program);
    }
    this.texture = null;
    this.beforeTexture = null;
    this.beforeImage = null;
    this.curveTexture = null;
    this.histFbo = null;
    this.histTex = null;
    this.histFboW = 0;
    this.histFboH = 0;
    this.histPixels = null;
    this.lastCurveKey = '';
    this.vao = null;
    this.program = null;
    this.gl = null;
    this.sourceImage = null;
    this.lastRenderArgs = null;
  }
}

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader | null {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}
