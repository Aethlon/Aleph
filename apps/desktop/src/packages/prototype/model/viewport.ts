/**
 * Viewport math for the infinite canvas.
 *
 * `Viewport.x/y` is the world point shown at the viewport's top-left corner and
 * `zoom` is world→screen scale, so:
 *
 *   screen = (world - offset) * zoom
 *   world  = screen / zoom + offset
 *
 * Cursor-anchored zoom solves for the offset that keeps the world point under
 * the cursor on the same screen pixel. Every function is pure.
 */

import {
  MAX_ZOOM,
  MIN_ZOOM,
  type Point,
  type Rect,
  type Size,
  type Viewport,
  DEFAULT_VIEWPORT,
} from './types';

export function clampZoom(zoom: number): number {
  if (!Number.isFinite(zoom)) return 1;
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

export function screenToWorld(viewport: Viewport, point: Point): Point {
  return {
    x: viewport.x + point.x / viewport.zoom,
    y: viewport.y + point.y / viewport.zoom,
  };
}

export function worldToScreen(viewport: Viewport, point: Point): Point {
  return {
    x: (point.x - viewport.x) * viewport.zoom,
    y: (point.y - viewport.y) * viewport.zoom,
  };
}

/** Pan by a screen-space delta (drag distance), keeping zoom fixed. */
export function panBy(viewport: Viewport, delta: Point): Viewport {
  return {
    x: viewport.x - delta.x / viewport.zoom,
    y: viewport.y - delta.y / viewport.zoom,
    zoom: viewport.zoom,
  };
}

/** Zoom so the world point under `anchor` (screen px) stays under it. */
export function zoomAt(viewport: Viewport, anchor: Point, nextZoom: number): Viewport {
  const zoom = clampZoom(nextZoom);
  if (zoom === viewport.zoom) return viewport;
  const world = screenToWorld(viewport, anchor);
  return {
    x: world.x - anchor.x / zoom,
    y: world.y - anchor.y / zoom,
    zoom,
  };
}

/** Zoom around the middle of a `size`-sized viewport. */
export function zoomAroundCenter(viewport: Viewport, size: Size, nextZoom: number): Viewport {
  return zoomAt(viewport, { x: size.width / 2, y: size.height / 2 }, nextZoom);
}

/** The world rect currently visible (plus an optional world-space margin). */
export function visibleWorldRect(viewport: Viewport, size: Size, margin = 0): Rect {
  return {
    x: viewport.x - margin,
    y: viewport.y - margin,
    width: size.width / viewport.zoom + margin * 2,
    height: size.height / viewport.zoom + margin * 2,
  };
}

/**
 * Fit a set of world rects into the viewport with padding. Never magnifies a
 * single small frame beyond `maxZoom` (1 by default) and never goes below
 * `MIN_ZOOM`. An empty set returns the identity viewport.
 */
export function fitBounds(
  rects: readonly Rect[],
  size: Size,
  padding = 64,
  maxZoom = 1,
): Viewport {
  if (rects.length === 0 || size.width <= 0 || size.height <= 0) return { ...DEFAULT_VIEWPORT };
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
  if (!Number.isFinite(left) || !Number.isFinite(top)) return { ...DEFAULT_VIEWPORT };
  const width = Math.max(1, right - left);
  const height = Math.max(1, bottom - top);
  const pad = Math.min(padding, size.width / 4, size.height / 4);
  const zoom = clampZoom(
    Math.min(maxZoom, (size.width - pad * 2) / width, (size.height - pad * 2) / height),
  );
  return {
    x: left + width / 2 - size.width / (2 * zoom),
    y: top + height / 2 - size.height / (2 * zoom),
    zoom,
  };
}

/** Centre a world rect in the viewport at a given zoom. */
export function centerOn(rect: Rect, size: Size, zoom = 1): Viewport {
  const nextZoom = clampZoom(zoom);
  return {
    x: rect.x + rect.width / 2 - size.width / (2 * nextZoom),
    y: rect.y + rect.height / 2 - size.height / (2 * nextZoom),
    zoom: nextZoom,
  };
}
