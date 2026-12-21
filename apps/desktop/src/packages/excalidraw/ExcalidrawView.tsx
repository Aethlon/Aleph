import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import rough from 'roughjs';
import {
  ArrowClockwiseIcon,
  CopyIcon,
  MinusIcon,
  PlusIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  elementBounds,
  isLinear,
  isShape,
  measureText,
  parseDiagramJson,
  parseScene,
  sceneBounds,
  seedFor,
  textHeight,
  textLineHeight,
  type ExcalidrawElement,
} from './scene';
import { buildCardScene, normalizeDiagramDocument, type DiagramDocument } from './cardDiagram';
import './excalidraw.css';

/**
 * ExcalidrawView - read-only rendering of an Excalidraw scene (or a card
 * diagram document) in chat, in the workspace panel, and in artifacts.
 *
 * Shapes are drawn with roughjs on an SVG so the hand-drawn Excalidraw look is
 * preserved without shipping the editor. Colors come from the scene when it
 * carries them (a real .excalidraw file is content, not theme) and from theme
 * tokens through role classes when the element is one of ours.
 */

export interface ExcalidrawViewProps {
  /** Scene JSON, a bare elements array, or a card document. Strings parse. */
  source: unknown;
  title?: string;
  caption?: string;
  artifactId?: string;
  /** Cap for the drawing's height in inline chat. */
  maxHeight?: number;
  /** Inline chat gets a framed widget; artifacts get a full-bleed canvas. */
  variant?: 'inline' | 'artifact';
  className?: string;
}

type Resolved =
  | { ok: true; elements: ExcalidrawElement[]; document?: DiagramDocument }
  | { ok: false; error: string };

function resolveSource(source: unknown): Resolved {
  if (source === null || source === undefined || source === '') {
    return { ok: false, error: 'No diagram data.' };
  }
  const value = typeof source === 'string' ? parseDiagramJson(source) : source;
  const scene = parseScene(value);
  if (scene) return { ok: true, elements: scene.elements };
  const document = normalizeDiagramDocument(value);
  if (document) {
    const built = buildCardScene(document);
    if (built.elements.length > 0) return { ok: true, elements: built.elements, document };
  }
  return { ok: false, error: 'This diagram has no elements or nodes.' };
}

// -- rough path extraction ---------------------------------------------------

interface RoughOp {
  op: string;
  data: number[];
}

interface RoughSet {
  type?: string;
  ops: RoughOp[];
}

const generator = rough.generator();

function opsToPath(ops: RoughOp[]): string {
  let path = '';
  for (const entry of ops) {
    const data = entry.data;
    if (entry.op === 'move') path += `M${data[0]} ${data[1]} `;
    else if (entry.op === 'lineTo') path += `L${data[0]} ${data[1]} `;
    else if (entry.op === 'bcurveTo') {
      path += `C${data[0]} ${data[1]} ${data[2]} ${data[3]} ${data[4]} ${data[5]} `;
    }
  }
  return path.trim();
}

function splitPaths(sets: RoughSet[]): { stroke: string; fill: string } {
  const stroke: string[] = [];
  const fill: string[] = [];
  for (const set of sets) {
    const path = opsToPath(set.ops ?? []);
    if (!path) continue;
    if (set.type === 'fillPath' || set.type === 'fillSketch') fill.push(path);
    else stroke.push(path);
  }
  return { stroke: stroke.join(' '), fill: fill.join(' ') };
}

function roughOptions(element: ExcalidrawElement) {
  return {
    seed: element.seed ?? seedFor(element.id),
    roughness: element.roughness ?? 1,
    strokeWidth: element.strokeWidth ?? 1.4,
    // Geometry only: the real colors are applied by the path styles below.
    stroke: 'currentColor',
    fill: 'currentColor',
    // Cards read as solid surfaces; a real scene's own fillStyle still wins.
    fillStyle: element.fillStyle ?? 'solid',
    preserveVertices: true,
  };
}

function shapePaths(element: ExcalidrawElement): { stroke: string; fill: string } {
  const options = roughOptions(element);
  const draws = (() => {
    if (element.type === 'ellipse') {
      return [generator.ellipse(element.x + element.width / 2, element.y + element.height / 2, element.width, element.height, options)];
    }
    if (element.type === 'diamond') {
      const cx = element.x + element.width / 2;
      const cy = element.y + element.height / 2;
      return [
        generator.polygon(
          [
            [cx, element.y],
            [element.x + element.width, cy],
            [cx, element.y + element.height],
            [element.x, cy],
          ],
          options,
        ),
      ];
    }
    return [generator.rectangle(element.x, element.y, element.width, element.height, options)];
  })();
  const sets = draws.flatMap((drawable) => (drawable as unknown as { sets: RoughSet[] }).sets);
  return splitPaths(sets);
}

function linearPath(element: ExcalidrawElement): string {
  const points = (element.points ?? [[0, 0]]).map(
    ([px, py]) => [element.x + px, element.y + py] as [number, number],
  );
  if (points.length < 2) return '';
  const drawable = generator.linearPath(points, roughOptions(element));
  return splitPaths((drawable as unknown as { sets: RoughSet[] }).sets).stroke;
}

/** Two short strokes at the arrow end, pointing along the last segment. */
function arrowhead(element: ExcalidrawElement): string {
  if (element.type !== 'arrow' || element.endArrowhead === null) return '';
  const points = element.points ?? [];
  if (points.length < 2) return '';
  const [ax, ay] = points[points.length - 2];
  const [bx, by] = points[points.length - 1];
  const angle = Math.atan2(by - ay, bx - ax);
  const size = 9;
  const wing = (delta: number) => {
    const theta = angle + delta;
    return `${element.x + bx - Math.cos(theta) * size},${element.y + by - Math.sin(theta) * size}`;
  };
  return `M${element.x + bx} ${element.y + by} L${wing(0.45)} M${element.x + bx} ${element.y + by} L${wing(-0.45)}`;
}

function roleClass(element: ExcalidrawElement): string {
  const role = element.customData?.role;
  return role ? ` ex-role-${String(role).replace(/[^a-zA-Z0-9_-]/g, '')}` : '';
}

function hasColor(value: string | undefined): value is string {
  return Boolean(value) && value !== 'transparent';
}

function SceneElement({ element }: { element: ExcalidrawElement }) {
  const shape = useMemo(
    () => (isShape(element) ? shapePaths(element) : null),
    [element],
  );
  const line = useMemo(
    () => (isLinear(element) ? linearPath(element) : ''),
    [element],
  );
  const head = useMemo(() => arrowhead(element), [element]);
  const opacity = element.opacity !== undefined ? element.opacity / 100 : 1;
  const rotate = element.angle
    ? `rotate(${(element.angle * 180) / Math.PI} ${element.x + element.width / 2} ${element.y + element.height / 2})`
    : undefined;
  const strokeStyle = {
    ...(hasColor(element.strokeColor) ? { stroke: element.strokeColor } : {}),
    strokeWidth: element.strokeWidth ?? 1.4,
  };
  const fillStyle = hasColor(element.backgroundColor) ? { fill: element.backgroundColor } : undefined;
  const className = `ex-element ex-type-${element.type}${roleClass(element)}`;

  if (element.type === 'text') {
    const fontSize = element.fontSize ?? 14;
    const lineHeight = textLineHeight(fontSize);
    const lines = (element.text ?? '').split('\n');
    return (
      <text
        className={`${className} ex-text`}
        x={element.x}
        y={element.y + fontSize * 0.92}
        fontSize={fontSize}
        opacity={opacity}
        style={{ fill: hasColor(element.strokeColor) ? element.strokeColor : undefined }}
        transform={rotate}
      >
        {lines.map((lineText, index) => (
          <tspan key={index} x={element.x} dy={index === 0 ? 0 : lineHeight}>
            {lineText || ' '}
          </tspan>
        ))}
      </text>
    );
  }

  return (
    <g className={className} opacity={opacity} transform={rotate}>
      {shape?.fill && (
        <path d={shape.fill} className="ex-fill" style={fillStyle} fillRule="evenodd" />
      )}
      {shape?.stroke && <path d={shape.stroke} className="ex-stroke" style={strokeStyle} />}
      {line && <path d={line} className="ex-stroke" style={strokeStyle} />}
      {head && <path d={head} className="ex-stroke ex-arrowhead" style={strokeStyle} />}
    </g>
  );
}

const MIN_ZOOM = 0.4;
const MAX_ZOOM = 4;

function clampZoom(value: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, value));
}

export default function ExcalidrawView({
  source,
  title,
  caption,
  artifactId,
  maxHeight = 460,
  variant = 'inline',
  className,
}: ExcalidrawViewProps) {
  const resolved = useMemo(() => resolveSource(source), [source]);
  const bounds = useMemo(
    () => (resolved.ok ? sceneBounds(resolved.elements) : null),
    [resolved],
  );
  const padding = 14;
  const box = bounds
    ? {
        x: bounds.x - padding,
        y: bounds.y - padding,
        width: bounds.width + padding * 2,
        height: bounds.height + padding * 2,
      }
    : null;

  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [copied, setCopied] = useState(false);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const dragRef = useRef<{ pointerId: number; startX: number; startY: number; panX: number; panY: number } | null>(null);

  const reset = useCallback(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, []);

  useEffect(() => {
    reset();
  }, [source, reset]);

  // Wheel zoom needs a non-passive listener; React's onWheel is passive.
  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12;
      setZoom((current) => clampZoom(current * factor));
    };
    svg.addEventListener('wheel', onWheel, { passive: false });
    return () => svg.removeEventListener('wheel', onWheel);
  }, [resolved.ok]);

  if (!resolved.ok || !box) {
    return (
      <div
        className={`excalidraw-view excalidraw-view--${variant} ex-empty${className ? ` ${className}` : ''}`}
        role="note"
      >
        <span>Diagram unavailable</span>
        <code>{resolved.ok ? 'The scene is empty.' : resolved.error}</code>
      </div>
    );
  }

  const document = resolved.document;
  const tables = document?.nodes.length ?? 0;
  const relations = document?.edges.length ?? 0;
  const meta = document
    ? `${tables} ${document.kind === 'database' ? (tables === 1 ? 'table' : 'tables') : tables === 1 ? 'node' : 'nodes'}${
        relations > 0 ? ` · ${relations} ${relations === 1 ? 'link' : 'links'}` : ''
      }`
    : `${resolved.elements.length} elements`;
  const heading = title ?? document?.title;
  const subCaption = caption ?? document?.caption;
  const dirty = zoom !== 1 || pan.x !== 0 || pan.y !== 0;

  const copySource = async () => {
    try {
      await navigator.clipboard.writeText(
        typeof source === 'string' ? source : JSON.stringify(source, null, 2),
      );
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1300);
    } catch {
      setCopied(false);
    }
  };

  const viewWidth = box.width / zoom;
  const viewHeight = box.height / zoom;
  const viewX = box.x + (box.width - viewWidth) / 2 + pan.x;
  const viewY = box.y + (box.height - viewHeight) / 2 + pan.y;

  return (
    <figure
      className={`excalidraw-view excalidraw-view--${variant}${className ? ` ${className}` : ''}`}
      aria-label={heading ?? 'Diagram'}
    >
      <div className="excalidraw-view-head">
        <div className="excalidraw-view-heading">
          <strong>{heading ?? 'Diagram'}</strong>
          <span className="excalidraw-view-meta">{meta}</span>
          {artifactId ? <code className="excalidraw-view-id">{artifactId}</code> : null}
        </div>
        <div className="excalidraw-view-actions">
          <button type="button" aria-label="Zoom out" title="Zoom out" onClick={() => setZoom((z) => clampZoom(z / 1.2))}>
            <PhosphorIcon icon={MinusIcon} size={13} strokeWidth={2} color="currentColor" />
          </button>
          <button type="button" aria-label="Zoom in" title="Zoom in" onClick={() => setZoom((z) => clampZoom(z * 1.2))}>
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={2} color="currentColor" />
          </button>
          <button type="button" aria-label="Reset view" title="Reset view" onClick={reset} disabled={!dirty}>
            <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={2} color="currentColor" />
          </button>
          <button type="button" aria-label="Copy diagram JSON" title="Copy diagram JSON" onClick={() => void copySource()}>
            <PhosphorIcon icon={CopyIcon} size={13} strokeWidth={2} color="currentColor" />
          </button>
          {copied ? <span className="excalidraw-view-copied" role="status">Copied</span> : null}
        </div>
      </div>
      <div
        className="excalidraw-view-canvas"
        style={variant === 'artifact' ? undefined : { maxHeight }}
      >
        <svg
          ref={svgRef}
          className="excalidraw-view-svg"
          viewBox={`${viewX} ${viewY} ${viewWidth} ${viewHeight}`}
          preserveAspectRatio="xMidYMid meet"
          role="img"
          aria-label={`${heading ?? 'Diagram'}: ${meta}`}
          style={{ cursor: dirty ? 'grab' : 'default' }}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            dragRef.current = {
              pointerId: event.pointerId,
              startX: event.clientX,
              startY: event.clientY,
              panX: pan.x,
              panY: pan.y,
            };
            event.currentTarget.setPointerCapture(event.pointerId);
          }}
          onPointerMove={(event) => {
            const drag = dragRef.current;
            if (!drag || drag.pointerId !== event.pointerId) return;
            const scaleX = viewWidth / Math.max(1, event.currentTarget.clientWidth);
            const scaleY = viewHeight / Math.max(1, event.currentTarget.clientHeight);
            setPan({
              x: drag.panX - (event.clientX - drag.startX) * scaleX,
              y: drag.panY - (event.clientY - drag.startY) * scaleY,
            });
          }}
          onPointerUp={(event) => {
            if (dragRef.current?.pointerId === event.pointerId) dragRef.current = null;
            try {
              event.currentTarget.releasePointerCapture(event.pointerId);
            } catch {
              // Capture may already be gone; nothing to release.
            }
          }}
          onPointerCancel={() => {
            dragRef.current = null;
          }}
        >
          {resolved.elements.map((element) => (
            <SceneElement key={element.id} element={element} />
          ))}
        </svg>
      </div>
      {subCaption ? <figcaption className="excalidraw-view-caption">{subCaption}</figcaption> : null}
      {document && document.notes.length > 0 ? (
        <ul className="excalidraw-view-notes">
          {document.notes.slice(0, 4).map((note, index) => (
            <li key={index}>{note}</li>
          ))}
        </ul>
      ) : null}
    </figure>
  );
}

/** Scene bounds without padding, exported for callers that size their own frame. */
export function diagramContentSize(source: unknown): { width: number; height: number } | null {
  const resolved = resolveSource(source);
  if (!resolved.ok) return null;
  const bounds = sceneBounds(resolved.elements);
  return bounds ? { width: bounds.width, height: bounds.height } : null;
}

/** Human summary used by tool one-liners. */
export function diagramSummary(source: unknown): string {
  const resolved = resolveSource(source);
  if (!resolved.ok) return resolved.error;
  const document = resolved.document;
  if (document) {
    const tables = document.nodes.length;
    return `${tables} ${document.kind === 'database' ? (tables === 1 ? 'table' : 'tables') : tables === 1 ? 'node' : 'nodes'}`;
  }
  return `${resolved.elements.length} elements`;
}

// Referenced so the measured width/height helpers stay part of the public
// surface used by card layout without importing scene twice.
export { elementBounds, measureText, textHeight };
