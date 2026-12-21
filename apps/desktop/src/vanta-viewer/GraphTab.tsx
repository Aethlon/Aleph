import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  viewerSymbolGraph,
  viewerAdjacency,
  viewerFileAdjacency,
  viewerHotspots,
  type ViewerGraphJson,
  type AdjacencyView,
  type HotspotView,
} from '../lib/api/vantaViewer';
import { Notice } from './OverviewTab';
import DependencyGraph from './DependencyGraph';
import AdjacencyMatrix, { type MatrixLevel } from './AdjacencyMatrix';

type Pane = 'graph' | 'matrix' | 'hotspots';

const PANES: { id: Pane; label: string }[] = [
  { id: 'graph', label: 'Dependency graph' },
  { id: 'matrix', label: 'Adjacency matrix' },
  { id: 'hotspots', label: 'Hot files' },
];

/**
 * The Graph tab: the dependency graph, the adjacency matrix and the hot-file list.
 *
 * The matrix has a file/symbol switch because they answer different questions and
 * the reader cannot know which one they need in advance. The **file** matrix is the
 * one that answers "if I change this, which files break" — a change lands in files,
 * and a 2,000-symbol repository is typically a few hundred of them, which is still
 * a legible square. The **symbol** matrix is the precise one, for when the question
 * is about a specific pair of functions.
 *
 * The graph and the hot list read the same ranking, so they agree about which
 * symbols matter, and the tab opens on the one the hot list leads with.
 */
export default function GraphTab({ dir }: { dir: string }) {
  const [pane, setPane] = useState<Pane>('graph');
  const [level, setLevel] = useState<MatrixLevel>('files');
  const [graph, setGraph] = useState<ViewerGraphJson | null>(null);
  const [symbolMatrix, setSymbolMatrix] = useState<AdjacencyView | null>(null);
  const [fileMatrix, setFileMatrix] = useState<AdjacencyView | null>(null);
  const [hotspots, setHotspots] = useState<HotspotView[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [matrixAxis, setMatrixAxis] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  /**
   * All of it at once, rather than on pane switch.
   *
   * The file matrix is the expensive read and the reason this is worth doing
   * eagerly: it walks every symbol edge in the snapshot. It is cached per project
   * and keyed on the index's shape, so a second read is nearly free — and switching
   * to the matrix then costs nothing, which is what makes it a first-class view
   * rather than a slow one.
   */
  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [g, ms, mf, h] = await Promise.all([
        viewerSymbolGraph(dir),
        viewerAdjacency(dir),
        viewerFileAdjacency(dir),
        viewerHotspots(dir),
      ]);
      setGraph(g);
      setSymbolMatrix(ms);
      setFileMatrix(mf);
      setHotspots(h);
      // The highest in-degree symbol is the one a reader wants first, and it is
      // the same one the hot list puts first — so the two views agree on entry.
      setSelected((current) => current ?? h[0]?.id ?? g.nodes[0]?.id ?? null);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    void load();
  }, [load]);

  const selectedNode = useMemo(
    () => graph?.nodes.find((n) => n.id === selected) ?? null,
    [graph, selected],
  );

  const cycleCount = useMemo(
    () => graph?.edges.filter((e) => e.in_cycle).length ?? 0,
    [graph],
  );

  if (loading) return <Notice text="Resolving the dependency graph…" />;
  if (error) return <Notice text={error} tone="error" />;
  if (!graph || graph.nodes.length === 0) {
    return (
      <Notice
        text="No dependency graph yet"
        detail="VANTA records an edge only where a reference resolved to a declaration. Save a file, or run a reindex, and the relationships appear here."
      />
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-center gap-1 border-b border-[var(--border-subtle)] px-3 py-2">
        {PANES.map((entry) => (
          <button
            key={entry.id}
            type="button"
            onClick={() => setPane(entry.id)}
            className={
              pane === entry.id
                ? 'rounded-[var(--radius-button)] bg-[var(--accent-soft)] px-2.5 py-1 text-[11px] font-medium text-[var(--accent-fg)]'
                : 'rounded-[var(--radius-button)] px-2.5 py-1 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]'
            }
          >
            {entry.label}
          </button>
        ))}

        <span className="ml-auto flex items-baseline gap-3 text-[10px] text-[var(--text-faint)]">
          <span data-testid="stat-symbols">
            <span className="font-medium text-[var(--text-main)]">{graph.nodes.length}</span> symbols
          </span>
          <span data-testid="stat-edges">
            <span className="font-medium text-[var(--text-main)]">{graph.edges.length}</span> edges
          </span>
          {cycleCount > 0 && (
            <span className="text-[var(--warning)]">{cycleCount} in cycles</span>
          )}
          {graph.truncated && <span title="The repository holds more than this window">truncated</span>}
          <button
            type="button"
            onClick={() => void load()}
            className="rounded-[var(--radius-button)] px-2 py-0.5 transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]"
          >
            Refresh
          </button>
        </span>
      </div>

      <div className="min-h-0 flex-1">
        {pane === 'graph' && (
          <DependencyGraph graph={graph} selected={selected} onSelect={setSelected} />
        )}
        {pane === 'matrix' && (
          <div className="flex h-full min-h-0 flex-col">
            <div className="flex items-center gap-1 border-b border-[var(--border-subtle)] px-3 py-1.5">
              {(['files', 'symbols'] as MatrixLevel[]).map((option) => (
                <button
                  key={option}
                  type="button"
                  onClick={() => setLevel(option)}
                  title={
                    option === 'files'
                      ? 'Which files reach which — the view for "if I change this, which files break".'
                      : 'Which symbols reach which — precise, but capped because a few hundred is already the legible limit.'
                  }
                  className={
                    level === option
                      ? 'rounded-[var(--radius-button)] bg-[var(--accent-soft)] px-2.5 py-1 text-[11px] font-medium text-[var(--accent-fg)]'
                      : 'rounded-[var(--radius-button)] px-2.5 py-1 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]'
                  }
                >
                  By {option}
                </button>
              ))}
            </div>
            <div className="min-h-0 flex-1">
              <AdjacencyMatrix
                matrix={level === 'files' ? fileMatrix : symbolMatrix}
                level={level}
                selected={matrixAxis}
                onSelect={setMatrixAxis}
              />
            </div>
          </div>
        )}
        {pane === 'hotspots' && (
          <Hotspots rows={hotspots} onSelect={setSelected} selected={selected} />
        )}
      </div>

      {pane === 'graph' && selectedNode && (
        <footer className="border-t border-[var(--border-subtle)] px-4 py-2 text-[10px] text-[var(--text-tertiary)]">
          <span className="font-medium text-[var(--text-main)]">{selectedNode.label}</span>
          <span className="ml-2 font-mono text-[var(--text-faint)]">
            {selectedNode.file ? `${selectedNode.file.split(/[\\/]/).pop()}:${selectedNode.line ?? 0}` : 'unfiled'}
          </span>
          <span className="ml-3">
            reached by {selectedNode.metadata.in_degree ?? 0} · depends on {selectedNode.metadata.out_degree ?? 0}
          </span>
        </footer>
      )}
    </div>
  );
}

function Hotspots({
  rows,
  selected,
  onSelect,
}: {
  rows: HotspotView[];
  selected: string | null;
  onSelect: (id: string) => void;
}) {
  if (rows.length === 0) {
    return <Notice text="Nothing reaches anything yet" detail="Hot files are ranked by in-degree: how many symbols point at them." />;
  }
  const max = Math.max(...rows.map((r) => r.in_degree), 1);

  return (
    <ul className="h-full overflow-y-auto">
      {rows.map((row) => (
        <li key={row.id}>
          <button
            type="button"
            onClick={() => onSelect(row.id)}
            className={
              selected === row.id
                ? 'flex w-full items-center gap-3 border-b border-[var(--border-subtle)] bg-[var(--accent-soft)] px-4 py-1.5 text-left'
                : 'flex w-full items-center gap-3 border-b border-[var(--border-subtle)] px-4 py-1.5 text-left transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]'
            }
          >
            <span className="min-w-0 flex-1 truncate text-[11px]">{row.label}</span>
            <span className="shrink-0 text-[9px] uppercase tracking-[0.06em] text-[var(--text-faint)]">
              {row.kind}
            </span>
            <span className="w-[140px] shrink-0">
              <span
                className="block h-1.5 rounded-full"
                style={{
                  width: `${Math.max(6, (row.in_degree / max) * 100)}%`,
                  background: 'var(--accent)',
                  opacity: 0.35 + 0.65 * (row.in_degree / max),
                }}
              />
            </span>
            <span className="w-6 shrink-0 text-right font-mono text-[10px] text-[var(--text-tertiary)]">
              {row.in_degree}
            </span>
            {row.in_cycle && (
              <span className="shrink-0 text-[9px] text-[var(--warning)]" title="Takes part in a cycle: an impact frontier from here does not terminate on its own">
                cycle
              </span>
            )}
          </button>
        </li>
      ))}
    </ul>
  );
}