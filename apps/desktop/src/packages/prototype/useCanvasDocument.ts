/**
 * Prototype canvas state: the persisted document (viewport, frames, comments)
 * plus the transient selection, with bounded mutations.
 *
 * Every command goes through the pure reducers in `model/document.ts`, which
 * enforce the caps. Persistence is debounced so a pan or resize gesture does
 * not write localStorage on every frame, and the latest document is flushed
 * when the workspace unmounts.
 */

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  MAX_COMMENTS,
  MAX_FRAMES,
  type CanvasComment,
  type CanvasDocument,
  type CanvasFrame,
  type Point,
  type Rect,
  type Size,
  type Viewport,
} from './model/types';
import {
  addComment,
  addFrame,
  bringFramesToFront,
  duplicateFrames,
  makeFrame,
  newCanvasId,
  normalizeFrames,
  removeComment,
  removeFrames,
  sendFramesToBack,
  setFrameRect,
  setViewport as setDocViewport,
  updateComment,
  updateFrame,
  assignFrameComponent,
} from './model/document';
import { loadCanvasDocument, writeCanvasDocument } from './model/persistence';

const PERSIST_DEBOUNCE_MS = 300;

export interface CanvasCommands {
  doc: CanvasDocument;
  selection: string[];
  selectedFrames: CanvasFrame[];
  setSelection: (ids: string[]) => void;
  selectFrame: (id: string, additive?: boolean) => void;
  clearSelection: () => void;
  setViewport: (viewport: Viewport) => void;
  createFrame: (input: {
    at: Point;
    size?: Size;
    componentId?: string | null;
    title?: string;
  }) => string | null;
  setFrameRect: (id: string, rect: Rect) => void;
  updateFrame: (
    id: string,
    patch: Partial<Pick<CanvasFrame, 'title' | 'componentId' | 'x' | 'y' | 'width' | 'height'>>,
  ) => void;
  removeSelected: (ids?: readonly string[]) => void;
  duplicateSelected: (ids?: readonly string[]) => void;
  bringSelectedToFront: (ids?: readonly string[]) => void;
  sendSelectedToBack: (ids?: readonly string[]) => void;
  assignComponent: (id: string, componentId: string | null, title?: string) => void;
  addComment: (at: Point, frameId?: string | null) => string | null;
  updateComment: (id: string, text: string) => void;
  deleteComment: (id: string) => void;
}

export function useCanvasDocument(projectDir: string): CanvasCommands {
  const [doc, setDoc] = useState<CanvasDocument>(() => loadCanvasDocument(projectDir));
  const [selection, setSelectionState] = useState<string[]>([]);
  const docRef = useRef(doc);
  docRef.current = doc;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const projectRef = useRef(projectDir);
  const persistedRef = useRef<CanvasDocument | null>(null);

  // A project switch loads that project's canvas and drops the selection. The
  // stored blob is per project; nothing leaks from one scope to the next.
  useEffect(() => {
    if (projectRef.current === projectDir) return;
    projectRef.current = projectDir;
    const next = loadCanvasDocument(projectDir);
    persistedRef.current = next;
    setDoc(next);
    setSelectionState([]);
  }, [projectDir]);

  // Debounced write; skip the initial load so opening a project cannot
  // rewrite it with a default document before the read has been applied.
  useEffect(() => {
    if (persistedRef.current === null) {
      persistedRef.current = doc;
      return;
    }
    if (persistedRef.current === doc) return;
    const timer = window.setTimeout(() => {
      writeCanvasDocument(projectRef.current, docRef.current);
      persistedRef.current = docRef.current;
    }, PERSIST_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [doc]);

  // Flush the last document (a pan ended right before unmount) exactly once.
  useEffect(
    () => () => {
      writeCanvasDocument(projectRef.current, docRef.current);
    },
    [],
  );

  const setSelection = useCallback((ids: string[]) => {
    setSelectionState([...new Set(ids)]);
  }, []);

  const selectFrame = useCallback((id: string, additive = false) => {
    setSelectionState((previous) => {
      if (!additive) return [id];
      return previous.includes(id)
        ? previous.filter((entry) => entry !== id)
        : [...previous, id];
    });
  }, []);

  const clearSelection = useCallback(() => setSelectionState([]), []);

  const setViewport = useCallback((viewport: Viewport) => {
    setDoc((previous) => setDocViewport(previous, viewport));
  }, []);

  const createFrame = useCallback<CanvasCommands['createFrame']>((input) => {
    if (docRef.current.frames.length >= MAX_FRAMES) return null;
    const frame = makeFrame(input);
    setDoc((previous) => addFrame(previous, frame));
    setSelectionState([frame.id]);
    return frame.id;
  }, []);

  const commitFrameRect = useCallback((id: string, rect: Rect) => {
    setDoc((previous) => setFrameRect(previous, id, rect));
  }, []);

  const patchFrame = useCallback<CanvasCommands['updateFrame']>((id, patch) => {
    setDoc((previous) => updateFrame(previous, id, patch));
  }, []);

  const removeSelected = useCallback((ids?: readonly string[]) => {
    const target = ids ?? selectionRef.current;
    if (target.length === 0) return;
    setDoc((previous) => removeFrames(previous, target));
    setSelectionState((previous) => previous.filter((id) => !target.includes(id)));
  }, []);

  const duplicateSelected = useCallback((ids?: readonly string[]) => {
    const target = ids ?? selectionRef.current;
    if (target.length === 0) return;
    setDoc((previous) => duplicateFrames(previous, target));
  }, []);

  const bringSelectedToFront = useCallback((ids?: readonly string[]) => {
    setDoc((previous) => bringFramesToFront(previous, ids ?? selectionRef.current));
  }, []);

  const sendSelectedToBack = useCallback((ids?: readonly string[]) => {
    setDoc((previous) => sendFramesToBack(previous, ids ?? selectionRef.current));
  }, []);

  const assignComponent = useCallback<CanvasCommands['assignComponent']>((id, componentId, title) => {
    setDoc((previous) => assignFrameComponent(previous, id, componentId, title));
  }, []);

  const addCommentAt = useCallback<CanvasCommands['addComment']>((at, frameId = null) => {
    if (docRef.current.comments.length >= MAX_COMMENTS) return null;
    const now = Date.now();
    const comment: CanvasComment = {
      id: newCanvasId('comment'),
      x: at.x,
      y: at.y,
      text: '',
      frameId: frameId ?? null,
      createdAt: now,
      updatedAt: now,
    };
    setDoc((previous) => addComment(previous, comment));
    return comment.id;
  }, []);

  const editComment = useCallback((id: string, text: string) => {
    setDoc((previous) => updateComment(previous, id, { text }));
  }, []);

  const deleteComment = useCallback((id: string) => {
    setDoc((previous) => removeComment(previous, id));
  }, []);

  const selectedFrames = normalizeFrames(doc.frames).filter((frame) =>
    selection.includes(frame.id),
  );

  return {
    doc,
    selection,
    selectedFrames,
    setSelection,
    selectFrame,
    clearSelection,
    setViewport,
    createFrame,
    setFrameRect: commitFrameRect,
    updateFrame: patchFrame,
    removeSelected,
    duplicateSelected,
    bringSelectedToFront,
    sendSelectedToBack,
    assignComponent,
    addComment: addCommentAt,
    updateComment: editComment,
    deleteComment,
  };
}
