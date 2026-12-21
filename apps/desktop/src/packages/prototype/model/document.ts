/**
 * Pure document reducers for the prototype canvas.
 *
 * Every command is a function from one bounded document to the next, so the
 * caps live in exactly one place and the interaction layer can be tested
 * without a browser. `frames` is always kept in paint order with `z` equal to
 * its index; comments keep their own array order.
 */

import {
  FRAME_HEADER_HEIGHT,
  MAX_COMMENT_LENGTH,
  MAX_COMMENTS,
  MAX_FRAMES,
  MAX_TITLE_LENGTH,
  DEFAULT_FRAME_SIZE,
  DEFAULT_VIEWPORT,
  type CanvasComment,
  type CanvasDocument,
  type CanvasFrame,
  type Point,
  type Rect,
  type Size,
  type Viewport,
} from './types';
import { clampCoord, clampFrameRect } from './geometry';

export function createCanvasDocument(): CanvasDocument {
  return { viewport: { ...DEFAULT_VIEWPORT }, frames: [], comments: [] };
}

let idSeq = 0;

/** A collision-resistant id with a readable prefix. */
export function newCanvasId(prefix: string): string {
  idSeq += 1;
  const random =
    typeof crypto !== 'undefined' && 'randomUUID' in crypto
      ? crypto.randomUUID().slice(0, 8)
      : Math.random().toString(36).slice(2, 10);
  return `${prefix}-${Date.now().toString(36)}-${random}${idSeq}`;
}

/** First free `${prefix}-N`. Used by duplicate and by tests. */
export function uniqueId(prefix: string, taken: ReadonlySet<string>): string {
  for (let index = 1; ; index += 1) {
    const candidate = `${prefix}-${index}`;
    if (!taken.has(candidate)) return candidate;
  }
}

function boundedTitle(value: string | undefined, fallback: string): string {
  const text = (value ?? '').trim().slice(0, MAX_TITLE_LENGTH);
  return text || fallback;
}

function boundedComponentId(value: string | null | undefined): string | null {
  if (typeof value !== 'string') return null;
  const text = value.trim();
  return text || null;
}

/** Sort by z, enforce the cap, and rewrite z as the array index. */
export function normalizeFrames(frames: readonly CanvasFrame[]): CanvasFrame[] {
  return [...frames]
    .sort((a, b) => a.z - b.z)
    .slice(0, MAX_FRAMES)
    .map((frame, index) => ({ ...frame, z: index }));
}

/**
 * Keep the given paint order and rewrite z from it. Mutations that reorder
 * frames must not go through `normalizeFrames`: it sorts by the *old* z and
 * would undo the move.
 */
function paintOrder(frames: readonly CanvasFrame[]): CanvasFrame[] {
  return frames.slice(0, MAX_FRAMES).map((frame, index) => ({ ...frame, z: index }));
}

export function makeFrame(input: {
  at: Point;
  size?: Size;
  componentId?: string | null;
  title?: string;
  id?: string;
}): CanvasFrame {
  const width = input.size?.width ?? DEFAULT_FRAME_SIZE.width;
  const height = input.size?.height ?? DEFAULT_FRAME_SIZE.height;
  const rect = clampFrameRect({ x: input.at.x, y: input.at.y, width, height });
  return {
    id: input.id ?? newCanvasId('frame'),
    title: boundedTitle(input.title, 'Frame'),
    componentId: boundedComponentId(input.componentId),
    z: 0,
    ...rect,
  };
}

export function addFrame(doc: CanvasDocument, frame: CanvasFrame): CanvasDocument {
  if (doc.frames.length >= MAX_FRAMES) return doc;
  return { ...doc, frames: paintOrder([...doc.frames, frame]) };
}

export function updateFrame(
  doc: CanvasDocument,
  id: string,
  patch: Partial<Pick<CanvasFrame, 'title' | 'componentId' | 'x' | 'y' | 'width' | 'height'>>,
): CanvasDocument {
  return {
    ...doc,
    frames: paintOrder(
      doc.frames.map((frame) => {
        if (frame.id !== id) return frame;
        const next = { ...frame, ...patch };
        if (patch.title !== undefined) next.title = boundedTitle(patch.title, frame.title);
        if (patch.componentId !== undefined) next.componentId = boundedComponentId(patch.componentId);
        if (
          patch.x !== undefined ||
          patch.y !== undefined ||
          patch.width !== undefined ||
          patch.height !== undefined
        ) {
          Object.assign(next, clampFrameRect(next));
        }
        return next;
      }),
    ),
  };
}

export function setFrameRect(doc: CanvasDocument, id: string, rect: Rect): CanvasDocument {
  return updateFrame(doc, id, rect);
}

export function removeFrames(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  const drop = new Set(ids);
  if (drop.size === 0) return doc;
  return {
    ...doc,
    frames: paintOrder(doc.frames.filter((frame) => !drop.has(frame.id))),
    comments: doc.comments.map((comment) =>
      comment.frameId && drop.has(comment.frameId) ? { ...comment, frameId: null } : comment,
    ),
  };
}

/** Clone frames (same component - the "similar" copy) with a small offset. */
export function duplicateFrames(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  const wanted = new Set(ids);
  const source = doc.frames.filter((frame) => wanted.has(frame.id));
  if (source.length === 0 || doc.frames.length >= MAX_FRAMES) return doc;
  const room = MAX_FRAMES - doc.frames.length;
  const taken = new Set(doc.frames.map((frame) => frame.id));
  const clones = source.slice(0, room).map((frame) => {
    const id = uniqueId('frame', taken);
    taken.add(id);
    return {
      ...frame,
      id,
      title: boundedTitle(`${frame.title} copy`, 'Frame copy'),
      x: frame.x + 24,
      y: frame.y + 24,
      z: doc.frames.length,
    };
  });
  return { ...doc, frames: paintOrder([...doc.frames, ...clones]) };
}

function reorder(
  doc: CanvasDocument,
  ids: readonly string[],
  place: (selected: CanvasFrame[], rest: CanvasFrame[]) => CanvasFrame[],
): CanvasDocument {
  const wanted = new Set(ids);
  if (wanted.size === 0) return doc;
  const selected = doc.frames.filter((frame) => wanted.has(frame.id));
  const rest = doc.frames.filter((frame) => !wanted.has(frame.id));
  return { ...doc, frames: paintOrder(place(selected, rest)) };
}

export function bringFramesToFront(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  return reorder(doc, ids, (selected, rest) => [...rest, ...selected]);
}

export function sendFramesToBack(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  return reorder(doc, ids, (selected, rest) => [...selected, ...rest]);
}

export function raiseFrames(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  const wanted = new Set(ids);
  const next = [...doc.frames];
  for (let index = next.length - 2; index >= 0; index -= 1) {
    if (wanted.has(next[index].id) && !wanted.has(next[index + 1].id)) {
      [next[index], next[index + 1]] = [next[index + 1], next[index]];
    }
  }
  return { ...doc, frames: paintOrder(next) };
}

export function lowerFrames(doc: CanvasDocument, ids: readonly string[]): CanvasDocument {
  const wanted = new Set(ids);
  const next = [...doc.frames];
  for (let index = 1; index < next.length; index += 1) {
    if (wanted.has(next[index].id) && !wanted.has(next[index - 1].id)) {
      [next[index], next[index - 1]] = [next[index - 1], next[index]];
    }
  }
  return { ...doc, frames: paintOrder(next) };
}

export function assignFrameComponent(
  doc: CanvasDocument,
  id: string,
  componentId: string | null,
  title?: string,
): CanvasDocument {
  const frame = doc.frames.find((entry) => entry.id === id);
  if (!frame) return doc;
  return updateFrame(doc, id, { componentId, title: title ?? frame.title });
}

export function setViewport(doc: CanvasDocument, viewport: Viewport): CanvasDocument {
  return { ...doc, viewport };
}

/** Frame body height for one card (header excluded). */
export function frameBodyHeight(frame: Pick<CanvasFrame, 'height'>): number {
  return Math.max(0, frame.height - FRAME_HEADER_HEIGHT);
}

export function addComment(doc: CanvasDocument, comment: CanvasComment): CanvasDocument {
  if (doc.comments.length >= MAX_COMMENTS) return doc;
  const text = comment.text.slice(0, MAX_COMMENT_LENGTH);
  return {
    ...doc,
    comments: [
      ...doc.comments,
      {
        ...comment,
        x: clampCoord(comment.x),
        y: clampCoord(comment.y),
        text,
      },
    ],
  };
}

export function updateComment(
  doc: CanvasDocument,
  id: string,
  patch: { text?: string },
): CanvasDocument {
  return {
    ...doc,
    comments: doc.comments.map((comment) =>
      comment.id === id
        ? {
            ...comment,
            text: (patch.text ?? comment.text).slice(0, MAX_COMMENT_LENGTH),
            updatedAt: Date.now(),
          }
        : comment,
    ),
  };
}

export function removeComment(doc: CanvasDocument, id: string): CanvasDocument {
  return { ...doc, comments: doc.comments.filter((comment) => comment.id !== id) };
}
