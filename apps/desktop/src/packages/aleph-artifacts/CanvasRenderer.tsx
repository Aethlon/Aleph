import { useEffect, useMemo, useRef, useState } from 'react';
import { FloppyDiskIcon, PlusIcon, TrashIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { normalizeArtifactGraph, type GraphNode } from './model';
import type { RendererProps } from './rendererTypes';

const VIEW_W = 680;
const VIEW_H = 380;
const NODE_W = 132;
const NODE_H = 52;

interface DragState {
  id: string;
  offsetX: number;
  offsetY: number;
}

function edgePoints(from: GraphNode, to: GraphNode) {
  const x1 = from.x + NODE_W / 2;
  const y1 = from.y + NODE_H / 2;
  const x2 = to.x + NODE_W / 2;
  const y2 = to.y + NODE_H / 2;
  return { x1, y1, x2, y2 };
}

export default function CanvasRenderer({
  artifact,
  state,
  source,
  readOnly,
  saving,
  onSaveState,
}: RendererProps) {
  const initial = useMemo(() => normalizeArtifactGraph(state, source, 'canvas'), [state, source]);
  const [nodes, setNodes] = useState<GraphNode[]>(initial.nodes);
  const [edges, setEdges] = useState(initial.edges);
  const [selectedId, setSelectedId] = useState<string | null>(initial.nodes[0]?.id ?? null);
  const dragRef = useRef<DragState | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);

  // A saved patch reloads the detail (new version / state) — adopt it.
  useEffect(() => {
    const next = normalizeArtifactGraph(state, source, 'canvas');
    setNodes(next.nodes);
    setEdges(next.edges);
    setSelectedId((current) =>
      current && next.nodes.some((node) => node.id === current) ? current : next.nodes[0]?.id ?? null,
    );
  }, [artifact.id, artifact.version, state, source]);

  const selected = nodes.find((node) => node.id === selectedId) ?? null;

  const toViewPoint = (clientX: number, clientY: number) => {
    const rect = svgRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      return { x: clientX, y: clientY };
    }
    return {
      x: ((clientX - rect.left) / rect.width) * VIEW_W,
      y: ((clientY - rect.top) / rect.height) * VIEW_H,
    };
  };

  const addNode = () => {
    if (readOnly) return;
    const index = nodes.length;
    const id = `n-${Date.now().toString(36)}-${index}`;
    const node: GraphNode = {
      id,
      label: `Node ${index + 1}`,
      x: Math.min(VIEW_W - NODE_W - 12, 40 + (index % 4) * 150),
      y: Math.min(VIEW_H - NODE_H - 12, 40 + Math.floor(index / 4) * 90 + (index % 2) * 24),
    };
    setNodes((current) => [...current, node]);
    setSelectedId(id);
  };

  const updateSelectedLabel = (label: string) => {
    if (!selectedId) return;
    setNodes((current) => current.map((node) => (node.id === selectedId ? { ...node, label } : node)));
  };

  const deleteSelected = () => {
    if (!selectedId || readOnly) return;
    const remaining = nodes.filter((node) => node.id !== selectedId);
    setNodes(remaining);
    setEdges((current) => current.filter((edge) => edge.from !== selectedId && edge.to !== selectedId));
    setSelectedId(remaining[0]?.id ?? null);
  };

  const startDrag = (event: React.PointerEvent<SVGGElement>, node: GraphNode) => {
    event.stopPropagation();
    setSelectedId(node.id);
    if (readOnly) return;
    const point = toViewPoint(event.clientX, event.clientY);
    dragRef.current = { id: node.id, offsetX: point.x - node.x, offsetY: point.y - node.y };
    (event.currentTarget as Element).setPointerCapture?.(event.pointerId);
  };

  const moveDrag = (event: React.PointerEvent<SVGSVGElement>) => {
    const drag = dragRef.current;
    if (!drag || readOnly) return;
    const point = toViewPoint(event.clientX, event.clientY);
    const x = Math.max(0, Math.min(VIEW_W - NODE_W, point.x - drag.offsetX));
    const y = Math.max(0, Math.min(VIEW_H - NODE_H, point.y - drag.offsetY));
    setNodes((current) => current.map((node) => (node.id === drag.id ? { ...node, x, y } : node)));
  };

  const endDrag = () => {
    dragRef.current = null;
  };

  const save = () => {
    void onSaveState({
      ...state,
      nodes: nodes.map((node) => ({ id: node.id, label: node.label, x: node.x, y: node.y })),
      edges: edges.map((edge) => ({ id: edge.id, from: edge.from, to: edge.to, ...(edge.label ? { label: edge.label } : {}) })),
    });
  };

  return (
    <div className="haru-artifact-split">
      <section className="haru-artifact-pane" aria-label="Canvas diagram">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Diagram</span>
          <div className="haru-artifact-inline-actions">
            <button type="button" className="haru-artifact-btn" onClick={addNode} disabled={readOnly}>
              <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Add node
            </button>
            <button
              type="button"
              className="haru-artifact-btn"
              onClick={deleteSelected}
              disabled={readOnly || !selectedId}
            >
              <PhosphorIcon icon={TrashIcon} size={13} strokeWidth={1.7} color="currentColor" />
              Delete
            </button>
            {!readOnly && (
              <button
                type="button"
                className="haru-artifact-btn haru-artifact-btn-primary"
                onClick={save}
                disabled={saving}
              >
                <PhosphorIcon icon={FloppyDiskIcon} size={13} strokeWidth={1.7} color="currentColor" />
                {saving ? 'Saving…' : 'Save diagram'}
              </button>
            )}
          </div>
        </header>
        <div className="haru-artifact-pane-body haru-artifact-canvas-body">
          <svg
            ref={svgRef}
            className="haru-artifact-canvas-svg"
            viewBox={`0 0 ${VIEW_W} ${VIEW_H}`}
            role="img"
            aria-label="Interactive canvas diagram"
            onPointerMove={moveDrag}
            onPointerUp={endDrag}
            onPointerLeave={endDrag}
            onPointerDown={() => setSelectedId(null)}
          >
            <defs>
              <marker id="haru-artifact-arrow" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
                <path d="M0,0 L8,4 L0,8 Z" fill="var(--text-dim)" />
              </marker>
            </defs>
            {edges.map((edge) => {
              const from = nodes.find((node) => node.id === edge.from);
              const to = nodes.find((node) => node.id === edge.to);
              if (!from || !to) return null;
              const { x1, y1, x2, y2 } = edgePoints(from, to);
              return (
                <line
                  key={edge.id}
                  x1={x1}
                  y1={y1}
                  x2={x2}
                  y2={y2}
                  stroke="var(--border-strong)"
                  strokeWidth={1.5}
                  markerEnd="url(#haru-artifact-arrow)"
                />
              );
            })}
            {nodes.map((node) => {
              const active = node.id === selectedId;
              return (
                <g
                  key={node.id}
                  className="haru-artifact-canvas-node"
                  transform={`translate(${node.x}, ${node.y})`}
                  onPointerDown={(event) => startDrag(event, node)}
                  data-selected={active ? 'true' : 'false'}
                >
                  <rect
                    width={NODE_W}
                    height={NODE_H}
                    rx={10}
                    fill="var(--bg-surface)"
                    stroke={active ? 'var(--accent)' : 'var(--border-strong)'}
                    strokeWidth={active ? 2 : 1.25}
                  />
                  <text
                    x={NODE_W / 2}
                    y={NODE_H / 2 + 4}
                    textAnchor="middle"
                    fill="var(--text-main)"
                    fontSize={12}
                    fontFamily="var(--font-sans)"
                  >
                    {node.label.length > 18 ? `${node.label.slice(0, 17)}…` : node.label}
                  </text>
                </g>
              );
            })}
          </svg>
          <div className="haru-artifact-node-inspector">
            <label className="haru-artifact-field">
              <span>Selected node label</span>
              <input
                type="text"
                aria-label="Node label"
                value={selected?.label ?? ''}
                readOnly={readOnly || !selected}
                disabled={!selected}
                onChange={(event) => updateSelectedLabel(event.target.value)}
              />
            </label>
            <span className="haru-artifact-muted">
              {nodes.length} node{nodes.length === 1 ? '' : 's'} · {edges.length} edge
              {edges.length === 1 ? '' : 's'} · drag nodes to arrange
            </span>
          </div>
        </div>
      </section>
      <section className="haru-artifact-pane" aria-label="Canvas source">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">State</span>
        </header>
        <div className="haru-artifact-pane-body">
          <pre className="haru-artifact-code">{JSON.stringify({ nodes, edges }, null, 2)}</pre>
        </div>
      </section>
    </div>
  );
}
