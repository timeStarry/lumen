import type { Crop } from '../model';
import type { AspectPresetKey } from './recipe';

export type CropHandle = 'nw' | 'n' | 'ne' | 'e' | 'se' | 's' | 'sw' | 'w';

export type CropOverlayKind = 'thirds' | 'golden' | 'diagonal' | 'grid' | 'none';

export const CROP_OVERLAY_CYCLE: CropOverlayKind[] = ['thirds', 'golden', 'diagonal', 'grid', 'none'];

export const CROP_OVERLAY_LABELS: Record<CropOverlayKind, string> = {
  thirds: '三分线',
  golden: '黄金分割',
  diagonal: '对角线',
  grid: '九宫网格',
  none: '隐藏参考线',
};

export const CROP_ASPECT_PRESETS: Array<{ key: AspectPresetKey; label: string; ratio?: number }> = [
  { key: 'free', label: '自由' },
  { key: 'original', label: '原比例' },
  { key: '3:2', label: '3:2', ratio: 3 / 2 },
  { key: '4:3', label: '4:3', ratio: 4 / 3 },
  { key: '16:9', label: '16:9', ratio: 16 / 9 },
  { key: '4:5', label: '4:5', ratio: 4 / 5 },
  { key: '1:1', label: '1:1', ratio: 1 },
];

const MIN_CROP_SIZE = 0.05;

export function nextCropOverlay(current: CropOverlayKind): CropOverlayKind {
  const idx = CROP_OVERLAY_CYCLE.indexOf(current);
  return CROP_OVERLAY_CYCLE[(idx + 1) % CROP_OVERLAY_CYCLE.length];
}

export function resolveCropAspectRatio(
  preset: AspectPresetKey,
  imageAspect: number,
  swapped: boolean,
): number | null {
  if (preset === 'free') return null;
  let base = imageAspect;
  const found = CROP_ASPECT_PRESETS.find((p) => p.key === preset);
  if (found?.ratio) base = found.ratio;
  if (!Number.isFinite(base) || base <= 0) return null;
  return swapped && preset !== '1:1' ? 1 / base : base;
}

/**
 * Computes the maximum axis-aligned crop box inscribed inside an image of
 * `imageAspect = width / height` rotated by `angleDeg` (`-45..=45`), matching
 * Rust's `neb_core::constrain_rotated_crop` so corners never show black triangles.
 */
export function constrainRotatedCrop(crop: Crop, angleDeg: number, imageAspect: number): Crop {
  const aspect = Math.max(0.05, Math.min(20, imageAspect || 1.5));
  const radSigned = (-angleDeg * Math.PI) / 180;
  const rad = Math.abs(radSigned);
  if (rad < 1e-6) {
    return clampAxisCrop(crop);
  }
  const cosS = Math.cos(radSigned);
  const sinS = Math.sin(radSigned);
  const cosA = Math.cos(rad);
  const sinA = Math.sin(rad);
  const maxCx = aspect * 0.5;
  const maxCy = 0.5;

  const cxCrop = (crop.x + crop.width * 0.5 - 0.5) * aspect;
  const cyCrop = crop.y + crop.height * 0.5 - 0.5;
  const halfW = crop.width * 0.5 * aspect;
  const halfH = crop.height * 0.5;

  const dx = halfW * cosA + halfH * sinA;
  const dy = halfW * sinA + halfH * cosA;

  const scale =
    maxCx >= dx && maxCy >= dy
      ? 1
      : Math.max(0.02, Math.min(1, dx > 1e-9 ? maxCx / dx : 1, dy > 1e-9 ? maxCy / dy : 1));

  const hw = halfW * scale;
  const hh = halfH * scale;
  const limSrcX = Math.max(0, maxCx - dx * scale);
  const limSrcY = Math.max(0, maxCy - dy * scale);
  const limCropX = Math.max(0, maxCx - hw);
  const limCropY = Math.max(0, maxCy - hh);

  // Jointly project center into the intersection of rotated source bounds and normalized crop bounds
  // (exact mathematical parity with Rust neb_core::constrain_rotated_crop).
  let cx = cxCrop;
  let cy = cyCrop;
  for (let i = 0; i < 8; i++) {
    const rcx = Math.max(-limSrcX, Math.min(limSrcX, cx * cosS - cy * sinS));
    const rcy = Math.max(-limSrcY, Math.min(limSrcY, cx * sinS + cy * cosS));
    cx = Math.max(-limCropX, Math.min(limCropX, rcx * cosS + rcy * sinS));
    cy = Math.max(-limCropY, Math.min(limCropY, -rcx * sinS + rcy * cosS));
  }
  const rcxF = cx * cosS - cy * sinS;
  const rcyF = cx * sinS + cy * cosS;
  let t = 1;
  if (Math.abs(rcxF) > limSrcX) t = Math.min(t, limSrcX / Math.abs(rcxF));
  if (Math.abs(rcyF) > limSrcY) t = Math.min(t, limSrcY / Math.abs(rcyF));
  if (Math.abs(cx) > limCropX) t = Math.min(t, limCropX / Math.abs(cx));
  if (Math.abs(cy) > limCropY) t = Math.min(t, limCropY / Math.abs(cy));
  cx *= t;
  cy *= t;

  const nw = Math.max(MIN_CROP_SIZE, Math.min(1, (hw * 2) / aspect));
  const nh = Math.max(MIN_CROP_SIZE, Math.min(1, hh * 2));
  const nx = Math.max(0, Math.min(1 - nw, cx / aspect + 0.5 - nw * 0.5));
  const ny = Math.max(0, Math.min(1 - nh, cy + 0.5 - nh * 0.5));
  return { x: nx, y: ny, width: nw, height: nh };
}

export function clampAxisCrop(crop: Crop): Crop {
  const width = Math.max(MIN_CROP_SIZE, Math.min(1, crop.width));
  const height = Math.max(MIN_CROP_SIZE, Math.min(1, crop.height));
  const x = Math.max(0, Math.min(1 - width, crop.x));
  const y = Math.max(0, Math.min(1 - height, crop.y));
  return { x, y, width, height };
}

export function moveCropRect(crop: Crop, dx: number, dy: number, angleDeg: number, imageAspect: number): Crop {
  const moved: Crop = {
    x: Math.max(0, Math.min(1 - crop.width, crop.x + dx)),
    y: Math.max(0, Math.min(1 - crop.height, crop.y + dy)),
    width: crop.width,
    height: crop.height,
  };
  return constrainRotatedCrop(moved, angleDeg, imageAspect);
}

/**
 * Fits a centered crop inside the current crop (or full frame) to match a target
 * pixel aspect ratio (`targetAspect = outW / outH`).
 */
export function fitCropToAspect(
  current: Crop,
  targetAspect: number,
  imageAspect: number,
  angleDeg: number,
): Crop {
  const cx = current.x + current.width * 0.5;
  const cy = current.y + current.height * 0.5;
  // In normalized coords, `(w * imageAspect) / h = targetAspect` => `w / h = targetAspect / imageAspect`
  const normRatio = targetAspect / Math.max(0.05, imageAspect);
  let w = current.width;
  let h = w / normRatio;
  if (h > current.height) {
    h = current.height;
    w = h * normRatio;
  }
  if (w > 1) {
    w = 1;
    h = w / normRatio;
  }
  if (h > 1) {
    h = 1;
    w = h * normRatio;
  }
  const candidate: Crop = {
    x: Math.max(0, Math.min(1 - w, cx - w * 0.5)),
    y: Math.max(0, Math.min(1 - h, cy - h * 0.5)),
    width: Math.max(MIN_CROP_SIZE, w),
    height: Math.max(MIN_CROP_SIZE, h),
  };
  return constrainRotatedCrop(candidate, angleDeg, imageAspect);
}

/**
 * Computes an updated normalized crop rect while dragging one of the 8 handles,
 * optionally locking pixel aspect ratio (`targetAspect`) and constraining inside
 * the rotated image bounds.
 */
export function applyCropHandleDrag(
  start: Crop,
  handle: CropHandle,
  dx: number,
  dy: number,
  targetAspect: number | null,
  imageAspect: number,
  angleDeg: number,
): Crop {
  let left = start.x;
  let right = start.x + start.width;
  let top = start.y;
  let bottom = start.y + start.height;

  const hasW = handle.includes('w');
  const hasE = handle.includes('e');
  const hasN = handle.includes('n');
  const hasS = handle.includes('s');

  if (hasW) left = Math.max(0, Math.min(right - MIN_CROP_SIZE, start.x + dx));
  if (hasE) right = Math.min(1, Math.max(left + MIN_CROP_SIZE, start.x + start.width + dx));
  if (hasN) top = Math.max(0, Math.min(bottom - MIN_CROP_SIZE, start.y + dy));
  if (hasS) bottom = Math.min(1, Math.max(top + MIN_CROP_SIZE, start.y + start.height + dy));

  let width = right - left;
  let height = bottom - top;

  if (targetAspect !== null && targetAspect > 0) {
    const normRatio = targetAspect / Math.max(0.05, imageAspect);
    if ((hasW || hasE) && !(hasN || hasS)) {
      const cy = (top + bottom) * 0.5;
      height = width / normRatio;
      if (height > 1) {
        height = 1;
        width = height * normRatio;
      }
      top = Math.max(0, Math.min(1 - height, cy - height * 0.5));
      bottom = top + height;
      if (hasW) left = right - width;
      else right = left + width;
    } else if ((hasN || hasS) && !(hasW || hasE)) {
      const cx = (left + right) * 0.5;
      width = height * normRatio;
      if (width > 1) {
        width = 1;
        height = width / normRatio;
      }
      left = Math.max(0, Math.min(1 - width, cx - width * 0.5));
      right = left + width;
      if (hasN) top = bottom - height;
      else bottom = top + height;
    } else {
      // Corner drag: drive from whichever axis moved proportionally further
      const hFromW = width / normRatio;
      const wFromH = height * normRatio;
      if (Math.abs(width - start.width) >= Math.abs(height - start.height)) {
        height = hFromW;
      } else {
        width = wFromH;
      }
      // Keep anchor corner fixed & clamp inside [0, 1]
      const maxW = hasW ? right : 1 - left;
      const maxH = hasN ? bottom : 1 - top;
      if (width > maxW) {
        width = maxW;
        height = width / normRatio;
      }
      if (height > maxH) {
        height = maxH;
        width = height * normRatio;
      }
      if (hasW) left = right - width;
      if (hasN) top = bottom - height;
    }
  }

  return constrainRotatedCrop(
    {
      x: Math.max(0, Math.min(1 - MIN_CROP_SIZE, left)),
      y: Math.max(0, Math.min(1 - MIN_CROP_SIZE, top)),
      width: Math.max(MIN_CROP_SIZE, Math.min(1, width)),
      height: Math.max(MIN_CROP_SIZE, Math.min(1, height)),
    },
    angleDeg,
    imageAspect,
  );
}

/**
 * Given two points `(x1, y1)` and `(x2, y2)` drawn by the user along a tilted horizon
 * or vertical architectural edge, returns the straighten rotation delta in degrees
 * (`-45..=45`) needed to level that line horizontally or vertically.
 */
export function straightenDeltaFromLine(x1: number, y1: number, x2: number, y2: number): number {
  const dx = x2 - x1;
  const dy = y2 - y1;
  if (Math.hypot(dx, dy) < 6) return 0;
  let deg = (Math.atan2(dy, dx) * 180) / Math.PI;
  // Normalize to [-45, +45] relative to nearest horizontal or vertical axis
  while (deg > 45) deg -= 90;
  while (deg < -45) deg += 90;
  // Negate to counter-rotate the image so the line becomes level
  return Math.max(-45, Math.min(45, -Number(deg.toFixed(2))));
}
