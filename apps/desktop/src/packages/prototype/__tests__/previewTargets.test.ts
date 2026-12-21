import { describe, expect, it } from 'vitest';
import { selectPreviewTargets } from '../model/previewTargets';
import {
  MAX_MOUNTED_PREVIEWS,
  PREVIEW_MIN_ZOOM,
  type CanvasFrame,
} from '../model/types';

function frame(
  id: string,
  x: number,
  y: number,
  componentId: string | null = 'component',
): CanvasFrame {
  return { id, title: id, componentId, x, y, width: 300, height: 300, z: 0 };
}

const SIZE = { width: 800, height: 600 };

describe('prototype preview culling', () => {
  it('mounts only frames intersecting the visible world rect', () => {
    const frames = [frame('in', 100, 100), frame('far', 2000, 2000), frame('edge', 900, 100)];
    expect(selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, SIZE)).toEqual([
      'in',
      'edge',
    ]);
  });

  it('skips frames without a component', () => {
    const frames = [frame('empty', 10, 10, null), frame('full', 20, 20, 'hero')];
    expect(selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, SIZE)).toEqual(['full']);
  });

  it('returns nothing below the preview zoom threshold', () => {
    const frames = [frame('a', 0, 0)];
    expect(PREVIEW_MIN_ZOOM).toBeGreaterThan(0.1);
    expect(
      selectPreviewTargets(frames, { x: 0, y: 0, zoom: PREVIEW_MIN_ZOOM - 0.05 }, SIZE),
    ).toEqual([]);
    expect(
      selectPreviewTargets(frames, { x: 0, y: 0, zoom: PREVIEW_MIN_ZOOM }, SIZE),
    ).toEqual(['a']);
  });

  it('caps at the mounted-preview limit, nearest to the viewport centre first', () => {
    // A row of frames across the visible area; the far-right one is the most
    // distant from the centre and must be the one dropped.
    const frames = Array.from({ length: MAX_MOUNTED_PREVIEWS + 4 }, (_, index) =>
      frame(`f${index}`, index * 60, 280),
    );
    const result = selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, SIZE);
    expect(result).toHaveLength(MAX_MOUNTED_PREVIEWS);
    expect(result).not.toContain(`f${MAX_MOUNTED_PREVIEWS + 3}`);
  });

  it('honours an explicit cap and an unmeasured stage', () => {
    const frames = [frame('a', 0, 0), frame('b', 100, 0)];
    expect(selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, SIZE, { cap: 0 })).toEqual([]);
    expect(selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, SIZE, { cap: 1 })).toHaveLength(1);
    expect(
      selectPreviewTargets(frames, { x: 0, y: 0, zoom: 1 }, { width: 0, height: 0 }),
    ).toEqual([]);
  });
});
