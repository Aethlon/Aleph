/**
 * Pure canvas geometry: rect intersection, bounds, clamping and resize math.
 * No DOM, no React - every function is deterministic so the interaction layer
 * can be verified without a browser.
 */

import {
  FRAME_MAX_SIZE,
  FRAME_MIN_HEIGHT,
  FRAME_MIN_WIDTH,
  GRID_SIZE,
  MAX_WORLD_COORD,
  type Point,
  type Rect,
} from './types';

export type ResizeHandle = 'nw' | 'ne' | 'se' | 'sw';

export const RESIZE_HANDLES: readonly ResizeHandle[] = ['nw', 'ne', 'se', 'sw'];

export function rectCenter(rect: Rect): Point {
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
}

export function normalizeRect(rect: Rect): Rect {
  return {
    x: Math.min(rect.x, rect.x + rect.width),
    y: Math.min(rect.y, rect.y + rect.height),
    width: Math.abs(rect.width),
    height: Math.abs(rect.height),
  };
}

/** Half-open intersection: touching edges do not count, zero-size rects never match. */
export function rectsIntersect(a: Rect, b: Rect): boolean {
  return (
    a.width > 0 &&
    a.height > 0 &&
    b.width > 0 &&
    b.height > 0 &&
    a.x < b.x + b.width &&
    a.x + a.width > b.x &&
    a.y < b.y + b.height &&
    a.y + a.height > b.y
  );
}

export function rectContainsPoint(rect: Rect, point: Point): boolean {
  return (
    point.x >= rect.x &&
    point.x <= rect.x + rect.width &&
    point.y >= rect.y &&
    point.y <= rect.y + rect.height
  );
}

export function unionBounds(rects: readonly Rect[]): Rect | null {
  if (rects.length === 0) return null;
  let left = Infinity;
  let top = Infinity;
  let right = -Infinity;
  let bottom = -Infinity;
  for (const rect of rects) {
    left = Math.min(left, rect.x);
    top = Math.min(top, rect.y);
    right = Math.max(right, rect.x + rect.width);
    bottom = Math.max(bottom, rect.y + rect.height);
  }
  if (!Number.isFinite(left) || !Number.isFinite(top)) return null;
  return { x: left, y: top, width: right - left, height: bottom - top };
}

export function snapToGrid(value: number, grid: number = GRID_SIZE): number {
  if (grid <= 0) return value;
  return Math.round(value / grid) * grid;
}

export function clampCoord(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(MAX_WORLD_COORD, Math.max(-MAX_WORLD_COORD, value));
}

/** Bound a rect's position and size to the world and artboard limits. */
export function clampFrameRect(rect: Rect): Rect {
  return {
    x: clampCoord(rect.x),
    y: clampCoord(rect.y),
    width: Math.min(FRAME_MAX_SIZE, Math.max(FRAME_MIN_WIDTH, finiteOr(rect.width, FRAME_MIN_WIDTH))),
    height: Math.min(FRAME_MAX_SIZE, Math.max(FRAME_MIN_HEIGHT, finiteOr(rect.height, FRAME_MIN_HEIGHT))),
  };
}

function finiteOr(value: number, fallback: number): number {
  return Number.isFinite(value) ? value : fallback;
}

/**
 * Resize a rect by dragging one corner. The opposite corner stays pinned and
 * the result is clamped to the minimum size (and the world bounds).
 */
export function resizeFromHandle(
  start: Rect,
  handle: ResizeHandle,
  dx: number,
  dy: number,
  min: { width: number; height: number } = {
    width: FRAME_MIN_WIDTH,
    height: FRAME_MIN_HEIGHT,
  },
): Rect {
  let left = start.x;
  let top = start.y;
  let right = start.x + start.width;
  let bottom = start.y + start.height;

  if (handle.includes('e')) right = Math.max(left + min.width, right + dx);
  if (handle.includes('w')) left = Math.min(right - min.width, left + dx);
  if (handle.includes('s')) bottom = Math.max(top + min.height, bottom + dy);
  if (handle.includes('n')) top = Math.min(bottom - min.height, top + dy);

  return clampFrameRect({ x: left, y: top, width: right - left, height: bottom - top });
}

/** The world rect a frame tool drag produced (normalized and minimum-sized). */
export function frameFromDrag(start: Point, end: Point): Rect {
  const drag = normalizeRect({
    x: start.x,
    y: start.y,
    width: end.x - start.x,
    height: end.y - start.y,
  });
  return clampFrameRect({
    x: snapToGrid(drag.x),
    y: snapToGrid(drag.y),
    width: snapToGrid(Math.max(FRAME_MIN_WIDTH, drag.width)),
    height: snapToGrid(Math.max(FRAME_MIN_HEIGHT, drag.height)),
  });
}
