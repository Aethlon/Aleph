import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  viewerSymbolEdges,
  viewerFile,
  viewerHotspots,
  memoryApiGraphExpand,
  type SymbolEdgeView,
  type EdgeDetailView,
  type ViewerGraphJson,
  type HotspotView,
} from '../lib/api/vantaViewer';
import { Notice } from './OverviewTab';
import FingerprintLevels from './FingerprintLevels';
import DependencyGraph from './DependencyGraph';

const FLOOR = 0.5;

/**
 * The Dependencies tab: one symbol's neighbourhood, drawn, plus every edge
 * touching it with the confidence that decides whether it drives impact.
 *
 * Two distinctions are shown rather than collapsed. `drives_impact` and
 * `is_caveat` are separated because an edge below the floor is still recorded — it
 * just does not propagate, and the agent is told it exists as uncertainty rather
 * than having it silently dropped or silently believed. And `evidence` names what
 * the extractor actually saw, which is the difference between a fact and a guess.
 *
 * The picker exists because "type a qualified name you have to already know" is a
 * search box that assumes the answer. The hot list is the set a reader would pick
 * from anyway, so tracing starts there and the field stays for anything else.
 */
export default function DependenciesTab({ dir }: { dir: string }) {
  const [input, setInput] = useState('');
  const [searched, setSearched] = useState<string | null>(null);
  const [view, setView] = useState<SymbolEdgeView | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [fingerprint, setFingerprint] = useState<Awaited<ReturnType<typeof viewerFile>> | null>(null);
  const [hotspots, setHotspots] = useState<HotspotView[]>([]);
  const [hood, setHood] = useState<ViewerGraphJson | null>(null);
  const [neighbour, setNeighbour] = useState<string | null>(null);

  useEffect(() => {
    // Best-effort: the picker is a convenience and its absence must not stop the
    // tab from working, so a failure here is swallowed rather than surfaced.
    void viewerHotspots(dir)
      .then(setHotspots)
      .catch(() => undefined);
  }, [dir]);

  const search = useCallback(
    async (symbol: string) => {
      if (!symbol.trim()) return;
      setLoading(true);
      setError(null);
      setFingerprint(null);
      setHood(null);
      setNeighbour(null);
      try {
        const next = await viewerSymbolEdges(dir, symbol.trim());
        setView(next);
        setSearched(symbol.trim());
        // A name that resolved also carries fingerprints; read the file to show
        // the levels beside the edges so the two halves of the decision are
        // visible together.
        if (next.found && next.file) {
          void viewerFile(dir, next.file).then(setFingerprint).catch(() => undefined);
        }
        if (next.found) {
          void memoryApiGraphExpand(dir, next.symbol)
            .then((g) => setHood(g as unknown as ViewerGraphJson))
            .catch(() => undefined);
        }
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [dir],
  );

  const ranked = useMemo(
    () =>
      [...hotspots]
        .sort((a, b) => a.label.length - b.label.length)
        .slice(0, 12),
    [hotspots],
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-center gap-2 border-b border-[var(--border-subtle)] px-3 py-2">
        <input
          value={input}
          onChange={(event) => setInput(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') void search(input);
          }}
          placeholder="A qualified name or an entity id"
          className="min-w-0 flex-1 rounded-[var(--radius-input)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2.5 py-1.5 font-mono text-[11px] outline-none focus:border-[var(--accent)]"
        />
        <button
          type="button"
          onClick={() => void search(input)}
          disabled={loading}
          className="rounded-[var(--radius-button)] border border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
        >
          {loading ? '…' : 'Trace'}
        </button>
      </div>

      {ranked.length > 0 && searched === null && (
        <div className="flex flex-wrap gap-1.5 border-b border-[var(--border-subtle)] px-3 py-2">
          {ranked.map((row) => (
            <button
              key={row.id}
              type="button"
              onClick={() => {
                setInput(row.label);
                void search(row.label);
              }}
              className="max-w-[220px] truncate rounded-[var(--radius-button)] border border-[var(--border-subtle)] px-2 py-0.5 font-mono text-[10px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]"
            >
              {row.label}
            </button>
          ))}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto">
        {error ? (
          <Notice text={error} tone="error" />
        ) : searched === null ? (
          <Notice
            text="Trace a symbol"
            detail="Pick one of the load-bearing symbols above, or enter any qualified name or entity id. All seven channels are walked, not just the ones a change would expand."
          />
        ) : view !== null && !view.found ? (
          <Notice
            text={`No such symbol: ${searched}`}
            detail="A name that is not indexed resolves to nothing rather than to a guess."
          />
        ) : view === null ? (
          <Notice text="Tracing…" />
        ) : (
          <div className="flex flex-col gap-5 p-4">
            <header>
              <h2 className="font-mono text-[12px] break-all">{view.qualified_name || searched}</h2>
              <p className="mt-1 text-[10px] text-[var(--text-faint)]">
                id {view.symbol} · {view.kind || 'unknown kind'} ·{' '}
                {view.file ? view.file.split(/[\\/]/).pop() : 'no file'}
              </p>
            </header>

            {hood && (
              <section>
                <h3 className="text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
                  Neighbourhood
                </h3>
                <p className="mt-1 mb-2 text-[9px] leading-[1.5] text-[var(--text-tertiary)]">
                  One hop out. Click a neighbour to trace it from here instead.
                </p>
                <div className="h-[300px] overflow-hidden rounded-[var(--radius-card)] border border-[var(--border-subtle)]">
                  <DependencyGraph
                    graph={hood}
                    selected={neighbour}
                    onSelect={(id) => {
                      setNeighbour(id);
                      const node = hood.nodes.find((n) => n.id === id);
                      if (node) {
                        setInput(node.label);
                        void search(node.label);
                      }
                    }}
                  />
                </div>
              </section>
            )}

            {fingerprint && (
              <section>
                <h3 className="text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
                  Fingerprint levels
                </h3>
                <p className="mt-1 text-[9px] leading-[1.5] text-[var(--text-tertiary)]">
                  The first level that moved decides how far a change propagates — see the Matrix tab.
                </p>
                {fingerprint.symbols
                  .filter((s) => s.id === view.symbol)
                  .map((s) => (
                    <FingerprintLevels key={s.id} fingerprint={s.fingerprint} />
                  ))}
                {!fingerprint.symbols.some((s) => s.id === view.symbol) && (
                  <p className="mt-2 text-[10px] text-[var(--text-tertiary)]">
                    No row for this id in {fingerprint.path}.
                  </p>
                )}
              </section>
            )}

            <EdgeList title="Calls / depends on" edges={view.out} empty="This symbol reaches nothing." />
            <EdgeList title="Called by / depended on" edges={view.inbound} empty="Nothing reaches this symbol." />

            <footer className="rounded-[var(--radius-card)] border border-[var(--border-subtle)] px-3 py-2 text-[9px] leading-[1.6] text-[var(--text-faint)]">
              An edge below {FLOOR} is recorded but does not drive impact, and is listed as a caveat rather than dropped —
              so an agent can see the uncertainty instead of either believing it or being denied it.
            </footer>
          </div>
        )}
      </div>
    </div>
  );
}

function EdgeList({ title, edges, empty }: { title: string; edges: EdgeDetailView[]; empty: string }) {
  const drivers = edges.filter((e) => e.drives_impact);
  const caveats = edges.filter((e) => e.is_caveat);

  return (
    <section>
      <h3 className="text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
        {title} <span className="text-[var(--text-tertiary)]">({edges.length})</span>
      </h3>
      {edges.length === 0 ? (
        <p className="mt-1.5 text-[10px] text-[var(--text-tertiary)]">{empty}</p>
      ) : (
        <>
          <ul className="mt-1.5 flex flex-col gap-1">
            {drivers.map((edge) => (
              <EdgeRow key={`${edge.channel}:${edge.other_name}`} edge={edge} />
            ))}
          </ul>
          {caveats.length > 0 && (
            <>
              <p className="mt-3 text-[9px] uppercase tracking-[0.06em] text-[var(--text-faint)]">
                Caveats — below the floor, recorded but not propagating
              </p>
              <ul className="mt-1.5 flex flex-col gap-1">
                {caveats.map((edge) => (
                  <EdgeRow key={`${edge.channel}:${edge.other_name}`} edge={edge} />
                ))}
              </ul>
            </>
          )}
        </>
      )}
    </section>
  );
}

function EdgeRow({ edge }: { edge: EdgeDetailView }) {
  return (
    <li className="flex items-baseline gap-2 rounded-[var(--radius-sm)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2.5 py-1.5">
      <span className="min-w-0 flex-1 truncate text-[11px]">{edge.other_name}</span>
      <span className="shrink-0 rounded-[var(--radius-sm)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[9px] text-[var(--text-tertiary)]">
        {edge.channel}
      </span>
      <span className="shrink-0 font-mono text-[10px] text-[var(--text-tertiary)]">
        {edge.confidence.toFixed(2)}
      </span>
      <span className="max-w-[190px] shrink-0 truncate text-right text-[9px] text-[var(--text-faint)]" title={edge.evidence}>
        {edge.evidence}
      </span>
    </li>
  );
}
