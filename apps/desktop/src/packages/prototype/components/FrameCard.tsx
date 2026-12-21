import { useEffect, useRef, useState } from 'react';
import {
  ArrowDownIcon,
  ArrowUpIcon,
  ChatCircleDotsIcon,
  CopyIcon,
  DotsThreeIcon,
  PaintBrushIcon,
  SquaresFourIcon,
  TrashIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import ComponentCanvas from '../../../agent-window/right/ComponentCanvas';
import type { ComponentInfo } from '../../../lib/api/components';
import type { ComponentElementSelection } from '../../../lib/api/componentInspector';
import {
  RESIZE_HANDLES,
  clampFrameRect,
  resizeFromHandle,
  type ResizeHandle,
} from '../model/geometry';
import type { CanvasFrame, Rect } from '../model/types';
import { buildComponentCreatePrompt } from '../model/context';

type GestureMode = 'move' | ResizeHandle;

interface Gesture {
  mode: GestureMode;
  startX: number;
  startY: number;
  rect: Rect;
}

export interface FrameCardProps {
  frame: CanvasFrame;
  projectDir: string;
  zoom: number;
  selected: boolean;
  previewMounted: boolean;
  inspect: boolean;
  component: ComponentInfo | null;
  /** Hand/comment/frame tools suspend frame move and resize. */
  gestureLocked: boolean;
  targetNonce: number;
  onSelect: (id: string, additive: boolean) => void;
  onRectChange: (id: string, rect: Rect) => void;
  onOpenPicker: (id: string) => void;
  onDuplicate: (id: string) => void;
  onDelete: (id: string) => void;
  onBringToFront: (id: string) => void;
  onSendToBack: (id: string) => void;
  onAddSimilar: (id: string) => void;
  onElementSelect: (frameId: string, selection: ComponentElementSelection) => void;
  onSeedChat: (text: string) => void;
}

/**
 * One artboard on the canvas.
 *
 * The header drags, the corner handles resize, and both write the pending rect
 * straight to the DOM in one rAF while the gesture runs; React state is only
 * committed on pointer up, so a drag never re-renders the whole canvas per
 * frame. The body hosts exactly one component through the shared preview
 * engine (`ComponentCanvas` embed).
 */
export default function FrameCard({
  frame,
  projectDir,
  zoom,
  selected,
  previewMounted,
  inspect,
  component,
  gestureLocked,
  targetNonce,
  onSelect,
  onRectChange,
  onOpenPicker,
  onDuplicate,
  onDelete,
  onBringToFront,
  onSendToBack,
  onAddSimilar,
  onElementSelect,
  onSeedChat,
}: FrameCardProps) {
  const nodeRef = useRef<HTMLDivElement | null>(null);
  const [gesture, setGesture] = useState<Gesture | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const pendingRef = useRef<Rect | null>(null);
  const rafRef = useRef<number | null>(null);

  // One rAF writes the pending rect; pointer up flushes it and commits state.
  useEffect(() => {
    if (!gesture) return;
    const apply = () => {
      rafRef.current = null;
      const rect = pendingRef.current;
      const node = nodeRef.current;
      if (!rect || !node) return;
      node.style.left = `${rect.x}px`;
      node.style.top = `${rect.y}px`;
      node.style.width = `${rect.width}px`;
      node.style.height = `${rect.height}px`;
    };
    const schedule = () => {
      if (rafRef.current === null) rafRef.current = window.requestAnimationFrame(apply);
    };
    const onMove = (event: PointerEvent) => {
      const dx = (event.clientX - gesture.startX) / zoom;
      const dy = (event.clientY - gesture.startY) / zoom;
      pendingRef.current =
        gesture.mode === 'move'
          ? clampFrameRect({
              ...gesture.rect,
              x: gesture.rect.x + dx,
              y: gesture.rect.y + dy,
            })
          : resizeFromHandle(gesture.rect, gesture.mode, dx, dy);
      schedule();
    };
    const onUp = () => {
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
        apply();
      }
      const rect = pendingRef.current;
      pendingRef.current = null;
      setGesture(null);
      if (rect) onRectChange(frame.id, rect);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [gesture, zoom, frame.id, onRectChange]);

  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!nodeRef.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      setMenuOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [menuOpen]);

  const beginGesture = (event: React.PointerEvent, mode: GestureMode) => {
    if (gestureLocked || event.button !== 0 || event.altKey) return;
    event.stopPropagation();
    onSelect(frame.id, event.shiftKey);
    setGesture({
      mode,
      startX: event.clientX,
      startY: event.clientY,
      rect: { x: frame.x, y: frame.y, width: frame.width, height: frame.height },
    });
  };

  const runMenu = (action: () => void) => {
    setMenuOpen(false);
    action();
  };

  return (
    <div
      ref={nodeRef}
      className={`hp-frame${selected ? ' is-selected' : ''}`}
      style={{
        left: frame.x,
        top: frame.y,
        width: frame.width,
        height: frame.height,
        zIndex: frame.z + 1,
      }}
      data-frame-id={frame.id}
      role="group"
      aria-label={`Frame ${frame.title}`}
    >
      <header
        className="hp-frame-head"
        onPointerDown={(event) => beginGesture(event, 'move')}
        onDoubleClick={() => onOpenPicker(frame.id)}
        title={`${frame.title} - drag to move, double-click to choose a component`}
      >
        <span
          className="hp-frame-dot"
          data-filled={frame.componentId ? true : undefined}
          aria-hidden="true"
        />
        <span className="hp-frame-title">{frame.title}</span>
        <span className="hp-frame-meta">{component?.name ?? 'Empty'}</span>
        <button
          type="button"
          className="hp-frame-menu-btn"
          aria-label={`Frame actions for ${frame.title}`}
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          onPointerDown={(event) => event.stopPropagation()}
          onClick={(event) => {
            event.stopPropagation();
            setMenuOpen((value) => !value);
          }}
        >
          <PhosphorIcon icon={DotsThreeIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
      </header>

      {menuOpen && (
        <div
          className="hp-frame-menu hp-popover"
          role="menu"
          aria-label="Frame actions"
          onClick={(event) => event.stopPropagation()}
        >
          <button type="button" role="menuitem" className="hp-menu-item" onClick={() => runMenu(() => onOpenPicker(frame.id))}>
            <PhosphorIcon icon={PaintBrushIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">{frame.componentId ? 'Change component…' : 'Set component…'}</span>
          </button>
          <button type="button" role="menuitem" className="hp-menu-item" onClick={() => runMenu(() => onAddSimilar(frame.id))}>
            <PhosphorIcon icon={SquaresFourIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">Add similar frame</span>
          </button>
          <button type="button" role="menuitem" className="hp-menu-item" onClick={() => runMenu(() => onDuplicate(frame.id))}>
            <PhosphorIcon icon={CopyIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">Duplicate</span>
          </button>
          <span className="hp-menu-sep" role="separator" />
          <button type="button" role="menuitem" className="hp-menu-item" onClick={() => runMenu(() => onBringToFront(frame.id))}>
            <PhosphorIcon icon={ArrowUpIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">Bring to front</span>
          </button>
          <button type="button" role="menuitem" className="hp-menu-item" onClick={() => runMenu(() => onSendToBack(frame.id))}>
            <PhosphorIcon icon={ArrowDownIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">Send to back</span>
          </button>
          <span className="hp-menu-sep" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="hp-menu-item is-danger"
            onClick={() => runMenu(() => onDelete(frame.id))}
          >
            <PhosphorIcon icon={TrashIcon} size={12} strokeWidth={1.7} color="currentColor" />
            <span className="hp-menu-item-label">Delete frame</span>
          </button>
        </div>
      )}

      <div className="hp-frame-body">
        {frame.componentId && previewMounted && (
          <ComponentCanvas
            root={projectDir}
            targetId={frame.componentId}
            targetNonce={targetNonce}
            variant="embed"
            inspect={inspect}
            onElementSelect={(selection) => onElementSelect(frame.id, selection)}
          />
        )}

        {frame.componentId && !previewMounted && (
          <div className="hp-frame-veil">
            <span className="hp-frame-veil-name">{component?.name ?? frame.componentId}</span>
            <span className="hp-muted">
              {inspect ? 'Inspect needs a closer zoom.' : 'Zoom in to load the live preview.'}
            </span>
          </div>
        )}

        {!frame.componentId && (
          <div className="hp-frame-empty">
            <span className="hp-frame-empty-icon" aria-hidden="true">
              <PhosphorIcon icon={PaintBrushIcon} size={20} strokeWidth={1.4} color="currentColor" />
            </span>
            <strong>Empty frame</strong>
            <span className="hp-muted">Host one component, then ask the agent for more.</span>
            <div className="hp-frame-empty-actions">
              <button type="button" className="hp-btn-primary" onClick={() => onOpenPicker(frame.id)}>
                Choose component
              </button>
              <button
                type="button"
                className="hp-btn-ghost"
                onClick={() => onSeedChat(buildComponentCreatePrompt())}
              >
                <PhosphorIcon icon={ChatCircleDotsIcon} size={11} strokeWidth={1.8} color="currentColor" />
                Ask agent
              </button>
            </div>
          </div>
        )}
      </div>

      {selected &&
        !gestureLocked &&
        RESIZE_HANDLES.map((handle) => (
          <span
            key={handle}
            className={`hp-frame-handle is-${handle}`}
            aria-hidden="true"
            onPointerDown={(event) => beginGesture(event, handle)}
          />
        ))}
    </div>
  );
}
