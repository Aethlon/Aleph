import { useEffect, useMemo, useState } from 'react';
import { FloppyDiskIcon, PlusIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { normalizeArtifactGraph, type GraphNode } from './model';
import type { RendererProps } from './rendererTypes';

const VIEW_W = 620;
const VIEW_H = 220;
const NODE_W = 132;
const NODE_H = 48;

export default function WorkflowRenderer({
  artifact,
  state,
  source,
  readOnly,
  saving,
  onSaveState,
}: RendererProps) {
  const initial = useMemo(() => normalizeArtifactGraph(state, source, 'workflow'), [state, source]);
  const [nodes, setNodes] = useState<GraphNode[]>(initial.nodes);
  const edges = initial.edges;

  useEffect(() => {
    setNodes(normalizeArtifactGraph(state, source, 'workflow').nodes);
  }, [artifact.id, artifact.version, state, source]);

  const updateTitle = (id: string, label: string) => {
    if (readOnly) return;
    setNodes((current) => current.map((node) => (node.id === id ? { ...node, label } : node)));
  };

  const addStep = () => {
    if (readOnly) return;
    const index = nodes.length;
    setNodes((current) => [
      ...current,
      {
        id: `n-${Date.now().toString(36)}-${index}`,
        label: `Step ${index + 1}`,
        x: 40 + (index % 4) * 140,
        y: 40 + Math.floor(index / 4) * 80,
      },
    ]);
  };

  const save = () => {
    void onSaveState({
      ...state,
      nodes: nodes.map((node) => ({ id: node.id, title: node.label, x: node.x, y: node.y })),
      edges: edges.map((edge) => ({ id: edge.id, from: edge.from, to: edge.to })),
    });
  };

  return (
    <div className="haru-artifact-split">
      <section className="haru-artifact-pane" aria-label="Workflow diagram">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Workflow</span>
          <div className="haru-artifact-inline-actions">
            <button type="button" className="haru-artifact-btn" onClick={addStep} disabled={readOnly}>
              <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Add step
            </button>
            {!readOnly && (
              <button
                type="button"
                className="haru-artifact-btn haru-artifact-btn-primary"
                onClick={save}
                disabled={saving}
              >
                <PhosphorIcon icon={FloppyDiskIcon} size={13} strokeWidth={1.7} color="currentColor" />
                {saving ? 'Saving…' : 'Save workflow'}
              </button>
            )}
          </div>
        </header>
        <div className="haru-artifact-pane-body">
          <svg
            className="haru-artifact-canvas-svg"
            viewBox={`0 0 ${VIEW_W} ${VIEW_H}`}
            role="img"
            aria-label="Workflow flow diagram"
          >
            <defs>
              <marker id="haru-artifact-workflow-arrow" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto">
                <path d="M0,0 L8,4 L0,8 Z" fill="var(--text-dim)" />
              </marker>
            </defs>
            {edges.map((edge) => {
              const from = nodes.find((node) => node.id === edge.from);
              const to = nodes.find((node) => node.id === edge.to);
              if (!from || !to) return null;
              return (
                <line
                  key={edge.id}
                  x1={from.x + NODE_W / 2}
                  y1={from.y + NODE_H / 2}
                  x2={to.x + NODE_W / 2}
                  y2={to.y + NODE_H / 2}
                  stroke="var(--border-strong)"
                  strokeWidth={1.5}
                  markerEnd="url(#haru-artifact-workflow-arrow)"
                />
              );
            })}
            {nodes.map((node) => (
              <g key={node.id} transform={`translate(${node.x}, ${node.y})`}>
                <rect
                  width={NODE_W}
                  height={NODE_H}
                  rx={10}
                  fill="var(--bg-surface)"
                  stroke="var(--border-strong)"
                  strokeWidth={1.25}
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
            ))}
          </svg>
          <div className="haru-artifact-workflow-list">
            {nodes.map((node, index) => (
              <label key={node.id} className="haru-artifact-field">
                <span>Step {index + 1}</span>
                <input
                  type="text"
                  aria-label={`Step ${index + 1} title`}
                  value={node.label}
                  readOnly={readOnly}
                  onChange={(event) => updateTitle(node.id, event.target.value)}
                />
              </label>
            ))}
          </div>
        </div>
      </section>
      <section className="haru-artifact-pane" aria-label="Workflow state">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Flow state</span>
        </header>
        <div className="haru-artifact-pane-body">
          <pre className="haru-artifact-code">
            {JSON.stringify({ nodes: nodes.map((node) => ({ id: node.id, title: node.label, x: node.x, y: node.y })), edges }, null, 2)}
          </pre>
        </div>
      </section>
    </div>
  );
}
