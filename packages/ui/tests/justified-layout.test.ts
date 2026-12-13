import { describe, expect, it } from 'vitest';
import { createGridLayout, inView, rowEnd, sectionEnd } from '../src/wall/justified-layout';

const photos = Array.from({ length: 10000 }, (_, index) => ({
  group: String(Math.floor(index / 20)),
  ratio: [1.5, 2, 0.667, 1.5, 1][index % 5],
}));
const metrics = {
  measure: (photo: (typeof photos)[number]) => photo,
  section: (group: string) => ({ label: group, detail: '20 张' }),
};

describe('justified layout visibility index', () => {
  it('matches an exhaustive scan at boundaries and across section gaps', () => {
    const arrange = createGridLayout<(typeof photos)[number]>();
    const layout = arrange(1150, 200, photos, metrics);
    for (const top of [0, 46, 888, layout.height / 2, layout.height - 600, layout.height]) {
      const viewport = { top, height: 600 };
      const rows = inView(layout.rows, viewport, rowEnd);
      expect(rows).toEqual(
        layout.rows.filter((row) => rowEnd(row) >= top - 600 && row.top <= top + 1200),
      );
      const sections = inView(layout.sections, viewport, sectionEnd);
      expect(sections).toEqual(
        layout.sections.filter((s) => s.bottom >= top - 600 && s.top <= top + 1200),
      );
    }
    for (const index of [0, 1, 20, 5555, 9999]) {
      const { row, tile } = layout.rowOf[index];
      expect(row).toBe(layout.rows[row.order]);
      expect(tile.index).toEqual(index);
      expect(tile.left + tile.width).toBeLessThanOrEqual(1150.01);
    }
    const again = arrange(1150, 200, photos, metrics);
    expect(again.rowOf[5555].row).toBe(layout.rowOf[5555].row);
  });

  it('does logarithmic lookup plus visible rows even at the end of 100k rows', () => {
    const rows = Array.from({ length: 100000 }, (_, i) => ({ top: i * 50 }));
    let probes = 0;
    const end = (row: { top: number }) => {
      probes++;
      return row.top + 50;
    };
    const window = inView(rows, { top: 4999900, height: 100 }, end, 0);
    expect(probes).toBeLessThan(20);
    expect(window).toEqual(rows.slice(-3));
    expect(inView([], { top: 0, height: 600 }, end)).toEqual([]);
  });
});
