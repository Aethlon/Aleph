/**
 * Which frames may mount a live preview right now.
 *
 * A preview is a sandboxed iframe with its own document build, so the canvas
 * only mounts them for frames that are (a) carrying a component, (b) inside the
 * visible world rect plus a small margin, (c) readable at the current zoom, and
 * (d) within the global cap, nearest to the viewport centre first.
 */

import {
  MAX_MOUNTED_PREVIEWS,
  PREVIEW_MIN_ZOOM,
  type CanvasFrame,
  type Size,
  type Viewport,
} from './types';
import { rectsIntersect } from './geometry';
import { visibleWorldRect } from './viewport';

export interface PreviewTargetOptions {
  margin?: number;
  minZoom?: number;
  cap?: number;
}

export function selectPreviewTargets(
  frames: readonly CanvasFrame[],
  viewport: Viewport,
  size: Size,
  options: PreviewTargetOptions = {},
): string[] {
  const margin = options.margin ?? 160;
  const minZoom = options.minZoom ?? PREVIEW_MIN_ZOOM;
  const cap = Math.max(0, options.cap ?? MAX_MOUNTED_PREVIEWS);
  if (cap === 0 || viewport.zoom < minZoom || size.width <= 0 || size.height <= 0) return [];

  const visible = visibleWorldRect(viewport, size, margin);
  const centerX = viewport.x + size.width / (2 * viewport.zoom);
  const centerY = viewport.y + size.height / (2 * viewport.zoom);

  return frames
    .filter((frame) => frame.componentId && rectsIntersect(frame, visible))
    .map((frame) => ({
      id: frame.id,
      distance: Math.hypot(
        frame.x + frame.width / 2 - centerX,
        frame.y + frame.height / 2 - centerY,
      ),
    }))
    .sort((a, b) => a.distance - b.distance)
    .slice(0, cap)
    .map((entry) => entry.id);
}
