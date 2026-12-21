import { useEffect, useId, useMemo, useRef, useState } from 'react';
import cytoscape from 'cytoscape';
import { registerGraphLayouts, runLayout } from '../../features/memory/graph/cytoscapeSetup';
import { resolvePalette } from '../../features/memory/graph/graphModel';
import { openInChat } from '../../lib/windowAgent';
import { OPEN_LOGIC_CANVAS_EVENT } from './logicCanvasEvents';
import './logic-canvas.css';

interface LogicStep {
  id: string;
  title: string;
  detail: string;
  code?: string;
}

interface LogicEdge {
  from: string;
  to: string;
  label?: string;
}

interface LogicFlow {
  title: string;
  steps: LogicStep[];
  edges: LogicEdge[];
}

export function parseLogicFlow(source: string): LogicFlow | null {
  if (source.length > 32_000) return null;
  try {
    const value: unknown = JSON.parse(source);
    if (!value || typeof value !== 'object') return null;
    const { title, steps, edges } = value as Record<string, unknown>;
    if (typeof title !== 'string' || !title.trim() || !Array.isArray(steps) ||
      !steps.length || steps.length > 32 || !Array.isArray(edges) || edges.length > 80) return null;

    const ids = new Set<string>();
    const parsedSteps: LogicStep[] = [];
    for (const step of steps) {
      if (!step || typeof step.id !== 'string' || !step.id.trim() || ids.has(step.id) ||
        typeof step.title !== 'string' || !step.title.trim() || typeof step.detail !== 'string' ||
        (step.code !== undefined && typeof step.code !== 'string')) return null;
      ids.add(step.id);
      parsedSteps.push({ id: step.id, title: step.title, detail: step.detail, code: step.code });
    }
    const parsedEdges: LogicEdge[] = [];
    for (const edge of edges) {
      if (!edge || !ids.has(edge.from) || !ids.has(edge.to) ||
        (edge.label !== undefined && typeof edge.label !== 'string')) return null;
      parsedEdges.push({ from: edge.from, to: edge.to, label: edge.label });
    }
    return { title, steps: parsedSteps, edges: parsedEdges };
  } catch {
    return null;
  }
}

export function LogicCanvasCard({ source }: { source: string }) {
  const flow = useMemo(() => parseLogicFlow(source), [source]);
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const [open, setOpen] = useState(false);
  if (!flow) return <pre><code>{source}</code></pre>;

  return (
    <div className="haru-logic-card">
      <span>{flow.title}</span>
      <button type="button" onClick={() => {
        if (!window.dispatchEvent(new CustomEvent(OPEN_LOGIC_CANVAS_EVENT, { detail: source, cancelable: true }))) return;
        dialog.current?.showModal();
        setOpen(true);
      }}>Open logic canvas</button>
      <dialog ref={dialog} className="haru-logic-dialog" aria-labelledby={titleId} onClose={() => setOpen(false)}>
        <header>
          <h2 id={titleId}>{flow.title}</h2>
          <div className="haru-logic-actions">
            <button type="button" onClick={() => {
              dialog.current?.close();
              void openInChat({
                title: flow.title,
                source: 'logic canvas',
                text: `Implement this reviewed flow. Use the step details and branch conditions as the plan.\n\n${JSON.stringify(flow, null, 2)}`,
              });
            }}>Use as implementation plan</button>
            <form method="dialog"><button type="submit">Close</button></form>
          </div>
        </header>
        {open && <LogicCanvas flow={flow} />}
      </dialog>
    </div>
  );
}

export function DockedLogicCanvas({ source, threadId }: { source: string; threadId: string }) {
  const flow = useMemo(() => parseLogicFlow(source), [source]);
  if (!flow) return <p>Could not open this plan.</p>;
  return <section aria-label={flow.title} className="haru-logic-docked">
    <header className="haw-artifact-toolbar">
      <h2>{flow.title}</h2>
      <button type="button" className="haw-mini-btn" onClick={() => void openInChat({
        title: flow.title, source: 'logic canvas',
        text: `Implement this reviewed flow. Follow its steps and branch conditions.\n\n${JSON.stringify(flow, null, 2)}`,
      })}>Use as implementation plan</button>
    </header>
    <LogicCanvas key={source} flow={flow} noteScope={`${threadId}:${source}`} />
  </section>;
}

function LogicCanvas({ flow, noteScope }: { flow: LogicFlow; noteScope?: string }) {
  const container = useRef<HTMLDivElement>(null);
  const graph = useRef<cytoscape.Core | null>(null);
  const [selection, setSelection] = useState(flow.steps[0].id);
  const step = flow.steps.find((item) => item.id === selection) ?? flow.steps[0];

  useEffect(() => {
    if (!container.current) return;
    registerGraphLayouts();
    const palette = resolvePalette();
    const cy = cytoscape({
      container: container.current,
      maxZoom: 2,
      elements: [
        ...flow.steps.map((item) => ({ data: { id: `step:${item.id}`, stepId: item.id, title: item.title } })),
        ...flow.edges.map((edge, index) => ({ data: {
          id: `edge:${index}`, source: `step:${edge.from}`, target: `step:${edge.to}`, label: edge.label ?? '',
        } })),
      ],
      style: [
        { selector: 'node', style: {
          label: 'data(title)', shape: 'round-rectangle', width: 134, height: 46,
          'background-color': palette.surface, 'border-color': palette.nodeBorder, 'border-width': 1,
          color: palette.labelStrong, 'text-valign': 'center', 'text-wrap': 'ellipsis', 'text-max-width': '118px',
          'font-size': 13, 'font-family': palette.fontSans,
        } },
        { selector: 'node:selected', style: { 'border-width': 2, 'border-color': palette.selection } },
        { selector: 'edge', style: {
          label: 'data(label)', width: 1, 'curve-style': 'bezier', 'target-arrow-shape': 'triangle',
          'line-color': palette.edge, 'target-arrow-color': palette.edgeArrow, color: palette.labelStrong,
          'font-size': 11, 'text-background-color': palette.background, 'text-background-opacity': 1,
        } },
      ],
    });
    cy.on('tap', 'node', (event) => setSelection(String(event.target.data('stepId'))));
    graph.current = cy;
    runLayout(cy, 'dagre', { fit: true });
    const observer = new ResizeObserver(() => cy.resize());
    observer.observe(container.current);
    return () => {
      observer.disconnect();
      graph.current = null;
      cy.destroy();
    };
  }, [flow]);

  useEffect(() => {
    graph.current?.nodes().unselect();
    graph.current?.getElementById(`step:${step.id}`).select();
  }, [flow, step.id]);

  return (
    <div className="haru-logic-workspace">
      <div ref={container} className="haru-logic-graph" aria-hidden="true" />
      <section className="haru-logic-inspector" aria-label="Step details">
        <button type="button" onClick={() => graph.current?.fit(undefined, 24)}>Fit flow</button>
        <label>
          Step
          <select value={step.id} onChange={(event) => setSelection(event.target.value)}>
            {flow.steps.map((item) => <option key={item.id} value={item.id}>{item.title}</option>)}
          </select>
        </label>
        <p>{step.detail}</p>
        {step.code && <pre><code>{step.code}</code></pre>}
        {noteScope && <StepComment key={step.id} storageKey={`haru:flow-note:${noteScope}:${step.id}`}
          title={step.title} detail={step.detail} />}
        {flow.edges.filter((edge) => edge.from === step.id).map((edge, index) => (
          <button key={index} type="button" onClick={() => setSelection(edge.to)}>
            {edge.label ? `${edge.label} → ` : 'Next → '}
            {flow.steps.find((item) => item.id === edge.to)?.title}
          </button>
        ))}
      </section>
    </div>
  );
}

function StepComment({ storageKey, title, detail }: { storageKey: string; title: string; detail: string }) {
  const [note, setNote] = useState(() => {
    try { return localStorage.getItem(storageKey) ?? ''; } catch { return ''; }
  });
  const [storageError, setStorageError] = useState(false);
  return <>
    <label>Comment on step
      <textarea value={note} onChange={(event) => {
        const value = event.target.value;
        setNote(value);
        try {
          if (value) localStorage.setItem(storageKey, value);
          else localStorage.removeItem(storageKey);
          setStorageError(false);
        } catch { setStorageError(true); }
      }} />
    </label>
    {storageError && <p role="status">This comment could not be saved locally.</p>}
    <button disabled={!note.trim()} type="button" onClick={() => void openInChat({
      title, source: 'logic canvas', text: `Review the plan step “${title}”.\n\n${detail}\n\nMy comment: ${note}`,
    })}>Send comment to composer</button>
  </>;
}
