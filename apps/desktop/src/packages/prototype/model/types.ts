/**
 * Prototype canvas data model.
 *
 * The surface is one infinite canvas of artboard frames. A frame hosts at most
 * one component from `<project>/.haru/components/<id>/`, is positioned in world
 * coordinates and participates in a paint order (z). Comments are pins in the
 * same world space with a bounded text body.
 *
 * Everything persisted is plain JSON, versioned, and bounded by the caps below
 * so a hand-edited or runaway blob can never grow the canvas without limit.
 */

export const CANVAS_STORAGE_VERSION = 1;

/** Viewport. `x`/`y` is the world point at the viewport's top-left corner. */
export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 3;

/**
 * Below this zoom a frame is a wireframe only: mounting a live sandboxed
 * preview for every visible frame while zoomed out would spin up dozens of
 * documents nobody can read.
 */
export const PREVIEW_MIN_ZOOM = 0.35;
/** At most this many live previews are mounted at once (nearest first). */
export const MAX_MOUNTED_PREVIEWS = 12;

/** Hard caps for one project's canvas document. */
export const MAX_FRAMES = 100;
export const MAX_COMMENTS = 200;

/** Frame geometry (world units). */
export const FRAME_HEADER_HEIGHT = 28;
export const FRAME_MIN_WIDTH = 220;
export const FRAME_MIN_HEIGHT = 180;
export const FRAME_MAX_SIZE = 4096;
export const GRID_SIZE = 8;
export const DEFAULT_FRAME_SIZE = { width: 420, height: 360 } as const;

/** Bounds for persisted text and coordinates. */
export const MAX_TITLE_LENGTH = 80;
export const MAX_COMMENT_LENGTH = 2000;
export const MAX_COMPONENT_ID_LENGTH = 160;
export const MAX_WORLD_COORD = 1_000_000;

export interface Point {
  x: number;
  y: number;
}

export interface Size {
  width: number;
  height: number;
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Viewport {
  x: number;
  y: number;
  zoom: number;
}

export const DEFAULT_VIEWPORT: Viewport = { x: 0, y: 0, zoom: 1 };

/** One artboard. Array order is paint order; `z` is its normalized index. */
export interface CanvasFrame extends Rect {
  id: string;
  title: string;
  /** Component id under `.haru/components/<id>/`; null renders the empty state. */
  componentId: string | null;
  z: number;
}

export interface CanvasComment {
  id: string;
  /** World position of the pin. */
  x: number;
  y: number;
  text: string;
  /** Frame the comment was dropped on, when it was dropped over one. */
  frameId: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface CanvasDocument {
  viewport: Viewport;
  frames: CanvasFrame[];
  comments: CanvasComment[];
}

export type Tool = 'select' | 'hand' | 'inspect' | 'comment' | 'frame';

export const TOOL_SHORTCUTS: Record<Tool, string> = {
  select: 'V',
  hand: 'H',
  inspect: 'I',
  comment: 'C',
  frame: 'F',
};

/** Map one bare key to a tool. Case-insensitive; modifiers are the caller's job. */
export function toolForShortcut(key: string): Tool | null {
  const normalized = key.toLowerCase();
  for (const tool of Object.keys(TOOL_SHORTCUTS) as Tool[]) {
    if (TOOL_SHORTCUTS[tool].toLowerCase() === normalized) return tool;
  }
  return null;
}

/** True when a keyboard event target is a text field the canvas must not steal. */
export function isTextEntryTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  const tag = element.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || element.isContentEditable === true;
}
