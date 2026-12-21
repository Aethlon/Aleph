import { useCallback, useEffect, useMemo, useRef } from 'react';
import cytoscape from 'cytoscape';
import {
  createGraph,
  createGraphHost,
  registerGraphLayouts,
  runLayout,
} from '../features/memory/graph/cytoscapeSetup';
import { toElements, degreesOf, hubLabelIds, CLS_FOCUS, CLS_DIM } from '../features/memory/graph/graphModel';
import type { GraphElement } from '../features/memory/graph/graphModel';
import type { ViewerGraphJson } from '../lib/api/vantaViewer';

/**
 * The dependency graph itself: one node per symbol, force-directed, with the
 * channel as the edge kind.
 *
 * This is the view that answers "what depends on what". `graph_overview` cannot
 * answer it, because it collapses symbols into communities — a collapsed graph
 * shows where the mass is, never a single dependency.
 *
 * Reuses the IDE's cytoscape wiring (`cytoscapeSetup`) rather than a second
 * renderer: the canvas budget, the layout registry, the palette that follows the
 * theme, and the label/density classes are all the same problems, already solved
 * once, with the measured answers.
 */

export interface DependencyGraphProps {
  graph: ViewerGraphJson | null;
  selected: string | null;
  onSelect: (nodeId: string) => void;
}

export default function DependencyGraph({ graph, selected, onSelect }: DependencyGraphProps) {
  const container = useRef<HTMLDivElement | null>(null);
  const cyRef = useRef<cytoscape.Core | null>(null);
  const hostRef = useRef<ReturnType<typeof createGraphHost> | null>(null);
  const onSelectRef = useRef(onSelect);
  onSelectRef.current = onSelect;

  // Created once. The graph data arrives after the first paint, and rebuilding
  // the core on every data change would throw away the viewport the user set up.
  useEffect(() => {
    const element = container.current;
    if (!element) return;
    registerGraphLayouts();
    const handle = createGraph(element);
    const host = createGraphHost(handle.cy);
    cyRef.current = handle.cy;
    hostRef.current = host;

    handle.cy.on('tap', 'node', (event) => {
      onSelectRef.current(event.target.id());
    });

    return () => {
      handle.destroy();
      cyRef.current = null;
      hostRef.current = null;
    };
  }, []);

  const elements = useMemo<GraphElement[]>(() => {
    if (!graph) return [];
    // The viewer's payload and the IDE's are the same shape by construction —
    // both come from `vanta::graph` — so the shared element builder applies.
    const payload = graph as unknown as Parameters<typeof toElements>[0];
    return toElements(payload, { degree: degreesOf(payload.edges) });
  }, [graph]);

  useEffect(() => {
    const cy = cyRef.current;
    const host = hostRef.current;
    if (!cy || !host) return;
    host.replaceElements(elements);
    if (elements.length === 0) return;
    runLayout(cy, 'auto', { fit: false });
    host.fit();
    host.applyViewClasses({
      labeled: hubLabelIds(
        (graph as unknown as Parameters<typeof toElements>[0]).nodes,
        degreesOf((graph as unknown as Parameters<typeof toElements>[0]).edges),
      ),
      dense: false,
      isolate: null,
      cyclesOnly: false,
    });
  }, [elements, graph]);

  // Selection is a highlight, not a re-layout: the reader chose where to look and
  // moving the drawing out from under them is the fastest way to make a graph
  // feel broken.
  const focus = useCallback((nodeId: string | null) => {
    const cy = cyRef.current;
    if (!cy) return;
    cy.batch(() => {
      cy.elements().removeClass(CLS_FOCUS);
      cy.elements().removeClass(CLS_DIM);
      if (!nodeId) return;
      const node = cy.getElementById(nodeId);
      if (node.empty()) return;
      node.addClass(CLS_FOCUS);
      // Everything that is neither the selection nor one of its neighbours goes
      // quiet, so "what this touches" is legible without reading the edges.
      const keep = new Set<string>([nodeId]);
      node.connectedEdges().forEach((edge) => {
        keep.add(edge.source().id());
        keep.add(edge.target().id());
      });
      cy.elements().forEach((ele) => {
        if (!keep.has(ele.id())) ele.addClass(CLS_DIM);
      });
    });
  }, []);

  useEffect(() => {
    focus(selected);
  }, [selected, focus]);

  return <div ref={container} data-testid="dependency-graph-canvas" className="h-full w-full" />;
}