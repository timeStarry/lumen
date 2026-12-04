import { describe, expect, it } from 'vitest';
import {
  applyCropHandleDrag,
  constrainRotatedCrop,
  fitCropToAspect,
  moveCropRect,
  nextCropOverlay,
  resolveCropAspectRatio,
  straightenDeltaFromLine,
} from '../src/edit/crop-geometry';

describe('crop-geometry', () => {
  it('constrains rotated crop boxes so all four rotated corners stay strictly inside [0, 1]', () => {
    const aspect = 1.5;
    for (const angle of [-25, -7.5, 4.2, 18]) {
      const constrained = constrainRotatedCrop({ x: 0, y: 0, width: 1, height: 1 }, angle, aspect);
      const rad = (angle * Math.PI) / 180;
      const cosA = Math.cos(rad);
      const sinA = Math.sin(rad);
      const corners = [
        [constrained.x, constrained.y],
        [constrained.x + constrained.width, constrained.y],
        [constrained.x, constrained.y + constrained.height],
        [constrained.x + constrained.width, constrained.y + constrained.height],
      ];
      for (const [cx, cy] of corners) {
        const dx = (cx - 0.5) * aspect;
        const dy = cy - 0.5;
        const rx = (dx * cosA - dy * sinA) / aspect + 0.5;
        const ry = dx * sinA + dy * cosA + 0.5;
        expect(rx).toBeGreaterThanOrEqual(-1e-4);
        expect(rx).toBeLessThanOrEqual(1 + 1e-4);
        expect(ry).toBeGreaterThanOrEqual(-1e-4);
        expect(ry).toBeLessThanOrEqual(1 + 1e-4);
      }
    }
  });

  it('supports aspect-locked handle drags and interior panning', () => {
    const start = fitCropToAspect({ x: 0, y: 0, width: 1, height: 1 }, 1, 1.5, 0);
    expect((start.width * 1.5) / start.height).toBeCloseTo(1, 3);

    const dragged = applyCropHandleDrag(start, 'se', -0.1, -0.05, 1, 1.5, 0);
    expect((dragged.width * 1.5) / dragged.height).toBeCloseTo(1, 2);

    const panned = moveCropRect(dragged, 0.1, 0.05, 0, 1.5);
    expect(panned.width).toBeCloseTo(dragged.width, 5);
    expect(panned.x).toBeGreaterThan(dragged.x);
  });

  it('computes horizon/vertical straighten delta and cycles overlays', () => {
    // Horizon tilted downward by +5 deg -> needs -5 deg rotation to level
    const dx = 200;
    const dy = dx * Math.tan((5 * Math.PI) / 180);
    expect(straightenDeltaFromLine(0, 0, dx, dy)).toBeCloseTo(-5, 1);

    // Nearly vertical pillar tilted +3 deg from 90 deg -> needs -3 deg rotation
    const vdx = -200 * Math.tan((3 * Math.PI) / 180);
    expect(straightenDeltaFromLine(0, 0, vdx, 200)).toBeCloseTo(-3, 1);

    expect(resolveCropAspectRatio('3:2', 1.5, true)).toBeCloseTo(2 / 3, 4);
    expect(nextCropOverlay('thirds')).toBe('golden');
    expect(nextCropOverlay('none')).toBe('thirds');
  });
});
