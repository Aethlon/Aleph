/**
 * Per-project persistence for the prototype canvas.
 *
 * One versioned blob per project: `haru:prototype:canvas:v1:<projectDir>`.
 * The version lives both in the key and inside the JSON, every field is
 * validated and clamped on read, and the caps from `types.ts` are enforced
 * here - a hand-edited blob with 10 000 frames loads as 100.
 *
 * Migration: v1 is the current shape. An unversioned or v0 blob with
 * `artboards` (the first sketch of this surface) is upgraded by renaming
 * `artboards` to `frames`; anything newer than this build is ignored instead
 * of guessed. Storage failures (private mode, quota) are never surfaced:
 * losing a remembered canvas is not an error.
 */

import {
  CANVAS_STORAGE_VERSION,
  MAX_COMMENTS,
  MAX_COMMENT_LENGTH,
  MAX_COMPONENT_ID_LENGTH,
  MAX_FRAMES,
  MAX_TITLE_LENGTH,
  type CanvasComment,
  type CanvasDocument,
  type CanvasFrame,
  type Viewport,
} from './types';
import { clampZoom } from './viewport';
import { clampCoord, clampFrameRect } from './geometry';
import { createCanvasDocument, normalizeFrames } from './document';

export interface CanvasStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function canvasStorageKey(projectDir: string): string {
  return `haru:prototype:canvas:v${CANVAS_STORAGE_VERSION}:${projectDir}`;
}

function defaultStorage(): CanvasStorage | null {
  try {
    return typeof window !== 'undefined' && window.localStorage ? window.localStorage : null;
  } catch {
    return null;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function finite(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function boundedText(value: unknown, max: number): string | undefined {
  if (typeof value !== 'string') return undefined;
  const text = value.trim();
  if (!text) return undefined;
  return text.slice(0, max);
}

function idOf(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const id = value.trim();
  return id ? id.slice(0, 120) : null;
}

function parseViewport(raw: unknown): Viewport {
  if (!isRecord(raw)) return { x: 0, y: 0, zoom: 1 };
  return {
    x: clampCoord(finite(raw.x, 0)),
    y: clampCoord(finite(raw.y, 0)),
    zoom: clampZoom(finite(raw.zoom, 1)),
  };
}

function parseFrame(raw: unknown, index: number, seen: Set<string>): CanvasFrame | null {
  if (!isRecord(raw)) return null;
  const id = idOf(raw.id);
  if (!id || seen.has(id)) return null;
  seen.add(id);
  // `component`/`label` are the legacy field names.
  const component = raw.componentId ?? raw.component;
  const componentId =
    typeof component === 'string' && component.trim()
      ? component.trim().slice(0, MAX_COMPONENT_ID_LENGTH)
      : null;
  const rect = clampFrameRect({
    x: clampCoord(finite(raw.x, index * 40)),
    y: clampCoord(finite(raw.y, index * 40)),
    width: finite(raw.width, 420),
    height: finite(raw.height, 360),
  });
  return {
    id,
    title: boundedText(raw.title ?? raw.label, MAX_TITLE_LENGTH) ?? `Frame ${index + 1}`,
    componentId,
    z: Math.max(0, Math.floor(finite(raw.z, index))),
    ...rect,
  };
}

function parseComment(raw: unknown, seen: Set<string>): CanvasComment | null {
  if (!isRecord(raw)) return null;
  const id = idOf(raw.id);
  if (!id || seen.has(id)) return null;
  seen.add(id);
  const frameId = idOf(raw.frameId);
  const createdAt = Math.min(9e15, Math.max(0, finite(raw.createdAt, 0)));
  const updatedAt = Math.min(9e15, Math.max(0, finite(raw.updatedAt, createdAt)));
  return {
    id,
    x: clampCoord(finite(raw.x, 0)),
    y: clampCoord(finite(raw.y, 0)),
    text: typeof raw.text === 'string' ? raw.text.slice(0, MAX_COMMENT_LENGTH) : '',
    frameId: frameId ?? null,
    createdAt,
    updatedAt,
  };
}

/**
 * Validate and bound one persisted blob. Returns null for unreadable,
 * malformed or future-version data; a v1 blob missing newer fields is filled
 * with defaults instead of rejected.
 */
export function migrateCanvasDocument(raw: unknown): CanvasDocument | null {
  if (!isRecord(raw)) return null;
  const version = raw.version;
  if (typeof version === 'number' && Number.isFinite(version)) {
    if (version > CANVAS_STORAGE_VERSION) return null;
  }
  // v0 stored frames as `artboards`.
  const source =
    version === 0 || (version === undefined && raw.artboards !== undefined)
      ? { ...raw, frames: raw.frames ?? raw.artboards }
      : raw;

  const frameSeen = new Set<string>();
  const frames = (Array.isArray(source.frames) ? source.frames : [])
    .map((entry, index) => parseFrame(entry, index, frameSeen))
    .filter((entry): entry is CanvasFrame => entry !== null)
    .slice(0, MAX_FRAMES);

  const commentSeen = new Set<string>();
  const comments = (Array.isArray(source.comments) ? source.comments : [])
    .map((entry) => parseComment(entry, commentSeen))
    .filter((entry): entry is CanvasComment => entry !== null)
    .slice(0, MAX_COMMENTS);

  return {
    viewport: parseViewport(source.viewport),
    frames: normalizeFrames(frames),
    comments,
  };
}

export function readCanvasDocument(
  projectDir: string,
  storage: CanvasStorage | null = defaultStorage(),
): CanvasDocument | null {
  if (!storage || !projectDir) return null;
  try {
    const raw = storage.getItem(canvasStorageKey(projectDir));
    if (!raw) return null;
    return migrateCanvasDocument(JSON.parse(raw) as unknown);
  } catch {
    return null;
  }
}

export function writeCanvasDocument(
  projectDir: string,
  doc: CanvasDocument,
  storage: CanvasStorage | null = defaultStorage(),
): void {
  if (!storage || !projectDir) return;
  try {
    storage.setItem(
      canvasStorageKey(projectDir),
      JSON.stringify({
        version: CANVAS_STORAGE_VERSION,
        viewport: doc.viewport,
        frames: normalizeFrames(doc.frames).map((frame) => ({
          id: frame.id,
          title: frame.title,
          componentId: frame.componentId,
          x: frame.x,
          y: frame.y,
          width: frame.width,
          height: frame.height,
          z: frame.z,
        })),
        comments: doc.comments.slice(0, MAX_COMMENTS).map((comment) => ({
          id: comment.id,
          x: comment.x,
          y: comment.y,
          text: comment.text.slice(0, MAX_COMMENT_LENGTH),
          frameId: comment.frameId,
          createdAt: comment.createdAt,
          updatedAt: comment.updatedAt,
        })),
      }),
    );
  } catch {
    /* quota or private mode: the canvas simply does not survive a reload */
  }
}

export function loadCanvasDocument(projectDir: string): CanvasDocument {
  return readCanvasDocument(projectDir) ?? createCanvasDocument();
}
