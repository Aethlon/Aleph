import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ChatCircleDotsIcon, FrameCornersIcon, PlusIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import type { ComponentInfo } from '../../../lib/api/components';
import type { ComponentElementSelection } from '../../../lib/api/componentInspector';
import FrameCard from './FrameCard';
import CommentPin from './CommentPin';
import { clampCoord, clampFrameRect, frameFromDrag, rectContainsPoint } from '../model/geometry';
import { selectPreviewTargets } from '../model/previewTargets';
import { panBy, screenToWorld, worldToScreen, zoomAt } from '../model/viewport';
import {
  DEFAULT_FRAME_SIZE,
  GRID_SIZE,
  type CanvasComment,
  type CanvasDocument,
  type CanvasFrame,
  type Point,
  type Rect,
  type Size,
  type Tool,
  type Viewport,
} from '../model/types';
import { buildComponentCreatePrompt } from '../model/context';

type Gesture =
  | { kind: 'pan'; startX: number; startY: number; startVp: Viewport }
  | { kind: 'draw'; start: Point; current: Point; moved: boolean };

export interface CanvasStageProps {
  projectDir: string;
  doc: CanvasDocument;
  tool: Tool;
  selection: readonly string[];
  componentsById: ReadonlyMap<string, ComponentInfo>;
  componentNonces: Readonly<Record<string, number>>;
  activeCommentId: string | null;
  onSizeChange: (size: Size) => void;
  onSelectFrames: (ids: string[]) => void;
  onSelectFrame: (id: string, additive: boolean) => void;
  onViewportChange: (viewport: Viewport) => void;
  onCreateFrame: (rect: Rect) => void;
  onFrameRect: (id: string, rect: Rect) => void;
  onOpenPicker: (id: string) => void;
  onDuplicate: (id: string) => void;
  onDelete: (id: string) => void;
  onBringToFront: (id: string) => void;
  onSendToBack: (id: string) => void;
  onAddSimilar: (id: string) => void;
  onElementSelect: (frameId: string, selection: ComponentElementSelection) => void;
  onSeedChat: (text: string) => void;
  onPlaceComment: (at: Point, frameId: string | null) => void;
  onOpenComment: (id: string) => void;
  onSaveComment: (id: string, text: string) => void;
  onDeleteComment: (id: string) => void;
  onCloseComment: () => void;
}

/**
 * The infinite canvas itself.
 *
 * Pan (hand tool, space, middle button or Alt+drag) and cursor-anchored zoom
 * mutate the world transform directly in one rAF; React state is committed
 * when the gesture ends. Frames are positioned in world coordinates and only
 * the visible ones mount a preview (see `selectPreviewTargets`).
 */
export default function CanvasStage(props: CanvasStageProps) {
  const {
    doc,
    tool,
    selection,
    projectDir,
    componentsById,
    componentNonces,
    activeCommentId,
  } = props;
  const stageRef = useRef<HTMLDivElement | null>(null);
  const worldRef = useRef<HTMLDivElement | null>(null);
  const drawRef = useRef<HTMLDivElement | null>(null);
  const gestureRef = useRef<Gesture | null>(null);
  const liveViewportRef = useRef<Viewport>(doc.viewport);
  const propsRef = useRef(props);
  propsRef.current = props;
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });
  const [spacePressed, setSpacePressed] = useState(false);

  const panMode = tool === 'hand' || spacePressed;
  const gestureLocked = panMode || tool === 'comment' || tool === 'frame';

  const applyViewport = useCallback((viewport: Viewport) => {
    const world = worldRef.current;
    if (world) {
      world.style.transform =
        `translate(${-viewport.x * viewport.zoom}px, ${-viewport.y * viewport.zoom}px) ` +
        `scale(${viewport.zoom})`;
    }
    const stage = stageRef.current;
    if (stage) {
      stage.style.setProperty('--hp-grid-size', `${GRID_SIZE * viewport.zoom}px`);
      stage.style.setProperty('--hp-grid-x', `${-viewport.x * viewport.zoom}px`);
      stage.style.setProperty('--hp-grid-y', `${-viewport.y * viewport.zoom}px`);
    }
  }, []);

  // A committed viewport resets the live one unless a gesture is still open;
  // the layout effect re-applies it so a re-render mid-pan cannot jump.
  useLayoutEffect(() => {
    if (!gestureRef.current) liveViewportRef.current = doc.viewport;
    applyViewport(liveViewportRef.current);
  }, [applyViewport, doc.viewport]);

  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const measure = () => {
      const rect = stage.getBoundingClientRect();
      const next = { width: rect.width, height: rect.height };
      setSize((previous) =>
        previous.width === next.width && previous.height === next.height ? previous : next,
      );
      propsRef.current.onSizeChange(next);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(stage);
    return () => observer.disconnect();
  }, []);

  // One listener pair for the life of the canvas. Handlers read refs so a
  // gesture never re-subscribes or re-renders the frame tree.
  useEffect(() => {
    let raf: number | null = null;
    const flush = () => {
      raf = null;
      const gesture = gestureRef.current;
      if (!gesture) return;
      if (gesture.kind === 'pan') {
        applyViewport(liveViewportRef.current);
        return;
      }
      const element = drawRef.current;
      if (!element) return;
      const viewport = liveViewportRef.current;
      const a = worldToScreen(viewport, gesture.start);
      const b = worldToScreen(viewport, gesture.current);
      element.style.display = 'block';
      element.style.left = `${Math.min(a.x, b.x)}px`;
      element.style.top = `${Math.min(a.y, b.y)}px`;
      element.style.width = `${Math.abs(b.x - a.x)}px`;
      element.style.height = `${Math.abs(b.y - a.y)}px`;
    };
    const schedule = () => {
      if (raf === null) raf = window.requestAnimationFrame(flush);
    };
    const onMove = (event: PointerEvent) => {
      const gesture = gestureRef.current;
      if (!gesture) return;
      if (gesture.kind === 'pan') {
        liveViewportRef.current = panBy(gesture.startVp, {
          x: event.clientX - gesture.startX,
          y: event.clientY - gesture.startY,
        });
        schedule();
        return;
      }
      const rect = stageRef.current?.getBoundingClientRect();
      if (!rect) return;
      gesture.current = screenToWorld(liveViewportRef.current, {
        x: event.clientX - rect.left,
        y: event.clientY - rect.top,
      });
      gesture.moved =
        Math.hypot(
          gesture.current.x - gesture.start.x,
          gesture.current.y - gesture.start.y,
        ) > 4 / liveViewportRef.current.zoom;
      schedule();
    };
    const onUp = () => {
      const gesture = gestureRef.current;
      gestureRef.current = null;
      if (raf !== null) {
        window.cancelAnimationFrame(raf);
        raf = null;
      }
      if (!gesture) return;
      if (gesture.kind === 'pan') {
        propsRef.current.onViewportChange(liveViewportRef.current);
        return;
      }
      const element = drawRef.current;
      if (element) element.style.display = 'none';
      if (gesture.moved) {
        propsRef.current.onCreateFrame(frameFromDrag(gesture.start, gesture.current));
      } else {
        propsRef.current.onCreateFrame(
          clampFrameRect({ x: gesture.start.x, y: gesture.start.y, ...DEFAULT_FRAME_SIZE }),
        );
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      if (raf !== null) window.cancelAnimationFrame(raf);
    };
  }, [applyViewport]);

  // Wheel is registered natively: React's synthetic wheel listener is passive
  // and could not prevent the page from scrolling.
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = stage.getBoundingClientRect();
      const anchor = { x: event.clientX - rect.left, y: event.clientY - rect.top };
      const factor = Math.exp(-event.deltaY * 0.0015);
      const next = zoomAt(
        liveViewportRef.current,
        anchor,
        liveViewportRef.current.zoom * factor,
      );
      liveViewportRef.current = next;
      propsRef.current.onViewportChange(next);
    };
    stage.addEventListener('wheel', onWheel, { passive: false });
    return () => stage.removeEventListener('wheel', onWheel);
  }, []);

  // Hold space to pan, like a design tool. Never steal space from a control or
  // a text field that uses it for activation/typing.
  useEffect(() => {
    const isControl = (target: EventTarget | null) => {
      const element = target as HTMLElement | null;
      return Boolean(
        element?.closest(
          'button, [role="button"], input, textarea, select, [contenteditable="true"]',
        ),
      );
    };
    const down = (event: KeyboardEvent) => {
      if (event.code !== 'Space' || event.repeat || isControl(event.target)) return;
      event.preventDefault();
      setSpacePressed(true);
    };
    const up = (event: KeyboardEvent) => {
      if (event.code === 'Space') setSpacePressed(false);
    };
    const blur = () => setSpacePressed(false);
    window.addEventListener('keydown', down);
    window.addEventListener('keyup', up);
    window.addEventListener('blur', blur);
    return () => {
      window.removeEventListener('keydown', down);
      window.removeEventListener('keyup', up);
      window.removeEventListener('blur', blur);
    };
  }, []);

  const previewTargets = useMemo(
    () => new Set(selectPreviewTargets(doc.frames, doc.viewport, size)),
    [doc.frames, doc.viewport, size],
  );

  const createAtCenter = () => {
    const center = screenToWorld(liveViewportRef.current, {
      x: size.width / 2,
      y: size.height / 2,
    });
    props.onCreateFrame(
      clampFrameRect({
        x: center.x - DEFAULT_FRAME_SIZE.width / 2,
        y: center.y - DEFAULT_FRAME_SIZE.height / 2,
        ...DEFAULT_FRAME_SIZE,
      }),
    );
  };

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 && event.button !== 1) return;
    const pan = panMode || event.button === 1 || event.altKey;
    if (pan) {
      event.preventDefault();
      gestureRef.current = {
        kind: 'pan',
        startX: event.clientX,
        startY: event.clientY,
        startVp: liveViewportRef.current,
      };
      event.currentTarget.setPointerCapture?.(event.pointerId);
      return;
    }
    if (tool === 'frame') {
      const rect = stageRef.current?.getBoundingClientRect();
      if (!rect) return;
      const start = screenToWorld(liveViewportRef.current, {
        x: event.clientX - rect.left,
        y: event.clientY - rect.top,
      });
      gestureRef.current = { kind: 'draw', start, current: start, moved: false };
      return;
    }
    if (tool === 'comment') return;
    if (event.target === event.currentTarget) props.onSelectFrames([]);
  };

  const onClick = (event: React.MouseEvent<HTMLDivElement>) => {
    if (tool !== 'comment') return;
    const rect = stageRef.current?.getBoundingClientRect();
    if (!rect) return;
    const point = screenToWorld(liveViewportRef.current, {
      x: event.clientX - rect.left,
      y: event.clientY - rect.top,
    });
    const frame = [...doc.frames]
      .reverse()
      .find((candidate) => rectContainsPoint(candidate, point));
    props.onPlaceComment(
      { x: clampCoord(point.x), y: clampCoord(point.y) },
      frame?.id ?? null,
    );
  };

  const frameById = useMemo(
    () => new Map<string, CanvasFrame>(doc.frames.map((frame) => [frame.id, frame])),
    [doc.frames],
  );

  return (
    <div
      ref={stageRef}
      className="hp-stage"
      data-tool={panMode ? 'hand' : tool}
      data-capture={gestureLocked || undefined}
      data-space={spacePressed || undefined}
      onPointerDown={onPointerDown}
      onClick={onClick}
      role="application"
      aria-label="Prototype canvas"
      tabIndex={0}
    >
      <div ref={worldRef} className="hp-world">
        {doc.frames.map((frame) => (
          <FrameCard
            key={frame.id}
            frame={frame}
            projectDir={projectDir}
            zoom={doc.viewport.zoom}
            selected={selection.includes(frame.id)}
            previewMounted={previewTargets.has(frame.id)}
            inspect={tool === 'inspect'}
            component={frame.componentId ? componentsById.get(frame.componentId) ?? null : null}
            gestureLocked={gestureLocked}
            targetNonce={frame.componentId ? componentNonces[frame.componentId] ?? 0 : 0}
            onSelect={props.onSelectFrame}
            onRectChange={props.onFrameRect}
            onOpenPicker={props.onOpenPicker}
            onDuplicate={props.onDuplicate}
            onDelete={props.onDelete}
            onBringToFront={props.onBringToFront}
            onSendToBack={props.onSendToBack}
            onAddSimilar={props.onAddSimilar}
            onElementSelect={props.onElementSelect}
            onSeedChat={props.onSeedChat}
          />
        ))}

        {doc.comments.map((comment: CanvasComment, index: number) => (
          <CommentPin
            key={comment.id}
            comment={comment}
            index={index}
            zoom={doc.viewport.zoom}
            active={activeCommentId === comment.id}
            onOpen={() => props.onOpenComment(comment.id)}
            onSave={(text) => props.onSaveComment(comment.id, text)}
            onDelete={() => props.onDeleteComment(comment.id)}
            onClose={props.onCloseComment}
          />
        ))}
      </div>

      <div ref={drawRef} className="hp-frame-draw" aria-hidden="true" />

      {doc.frames.length === 0 && (
        <div className="hp-canvas-empty">
          <span className="hp-canvas-empty-icon" aria-hidden="true">
            <PhosphorIcon icon={FrameCornersIcon} size={26} strokeWidth={1.3} color="currentColor" />
          </span>
          <strong>No prototypes yet - ask the agent to create one</strong>
          <p>
            Frames host your components from <code>.haru/components/</code>. Ask the
            agent for a component, or start with an empty frame.
          </p>
          <div className="hp-canvas-empty-actions">
            <button type="button" className="hp-btn-primary" onClick={createAtCenter}>
              <PhosphorIcon icon={PlusIcon} size={12} strokeWidth={2} color="currentColor" />
              New frame
            </button>
            <button
              type="button"
              className="hp-btn-ghost"
              onClick={() => props.onSeedChat(buildComponentCreatePrompt())}
            >
              <PhosphorIcon icon={ChatCircleDotsIcon} size={12} strokeWidth={1.8} color="currentColor" />
              Ask the agent
            </button>
          </div>
        </div>
      )}

      {selection.length > 0 && (
        <div className="hp-selection-readout" aria-live="polite">
          {selection.length === 1
            ? (frameById.get(selection[0])?.title ?? '1 frame')
            : `${selection.length} frames`}
        </div>
      )}
    </div>
  );
}
