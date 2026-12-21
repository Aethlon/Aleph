import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  viewerBlast,
  viewerHotspots,
  CHANGE_CLASSES,
  type BlastView,
  type ChangeClassId,
  type HotspotView,
} from '../lib/api/vantaViewer';
import { Notice } from './OverviewTab';

/**
 * The Impact tab: *if I change this, what else has to change with it?*
 *
 * This is the question the whole index exists to answer, and it is not the same
 * as the graph or the matrix. The graph shows what is connected; the matrix shows
 * which pairs are coupled. Neither tells a reader which files to open for a
 * specific edit, in what order, and why.
 *
 * So this view answers it directly and in the form the reader acts on:
 *
 * - **Files first**, nearest first, because a change lands in files.
 * - **Direct before transitive**, because a file that calls the thing you are
 *   editing must be opened, and a file two hops away is evidence, not a task.
 * - **The channel and confidence on every row**, because "this file is affected"
 *   is only actionable next to "because it calls `verify_token`, resolved, 0.94".
 * - **Caveats below the floor listed separately**, so an uncertain edge is visible
 *   as uncertain rather than either dropped or presented as fact.
 *
 * The change class is a first-class control rather than a detail, because it
 * decides the whole answer: a body edit is local, and a signature edit reaches
 * every caller. Reporting one list for both would make the tool useless in the
 * common case.
 */

export default function ImpactTab({ dir }: { dir: string }) {
  const [hotspots, setHotspots] = useState<HotspotView[]>([]);
  const [symbol, setSymbol] = useState('');
  const [klass, setKlass] = useState<ChangeClassId>('interface');
  const [depth, setDepth] = useState(2);
  const [result, setResult] = useState<BlastView | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void viewerHotspots(dir, 40)
      .then(setHotspots)
      .catch(() => undefined);
  }, [dir]);

  const run = useCallback(
    async (target: string) => {
      if (!target.trim()) return;
      setLoading(true);
      setError(null);
      try {
        setResult(await viewerBlast(dir, target.trim(), { class: klass, depth }));
      } catch (e) {
        setError(String(e));
        setResult(null);
      } finally {
        setLoading(false);
      }
    },
    [dir, klass, depth],
  );

  // Re-run on a class or depth change when there is already an answer, so the two
  // controls read as one question rather than two that have to be re-triggered.
  useEffect(() => {
    if (symbol.trim()) void run(symbol);
    // `run` is stable per (dir, klass, depth); depending on it too would re-run on
    // every identity change of the callback.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [klass, depth]);

  const direct = useMemo(
    () => result?.files.filter((f) => f.reach === 'direct') ?? [],
    [result],
  );
  const transitive = useMemo(
    () => result?.files.filter((f) => f.reach === 'transitive') ?? [],
    [result],
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border-subtle)] px-3 py-2">
        <input
          value={symbol}
          onChange={(event) => setSymbol(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') void run(symbol);
          }}
          placeholder="The symbol you are about to change"
          className="min-w-[220px] flex-1 rounded-[var(--radius-input)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2.5 py-1.5 font-mono text-[11px] outline-none focus:border-[var(--accent)]"
        />

        <select
          value={klass}
          onChange={(event) => setKlass(event.target.value as ChangeClassId)}
          title={CHANGE_CLASSES.find((c) => c.id === klass)?.hint}
          className="rounded-[var(--radius-input)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2 py-1.5 text-[11px] text-[var(--text-main)] outline-none focus:border-[var(--accent)]"
        >
          {CHANGE_CLASSES.map((entry) => (
            <option key={entry.id} value={entry.id}>
              {entry.label}
            </option>
          ))}
        </select>

        <label className="flex items-center gap-1.5 text-[10px] text-[var(--text-faint)]">
          depth
          <input
            type="range"
            min={1}
            max={5}
            value={depth}
            onChange={(event) => setDepth(Number(event.target.value))}
            className="w-20 accent-[var(--accent)]"
          />
          <span className="w-3 font-mono text-[var(--text-tertiary)]">{depth}</span>
        </label>

        <button
          type="button"
          onClick={() => void run(symbol)}
          disabled={loading}
          className="rounded-[var(--radius-button)] border border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
        >
          {loading ? '…' : 'Impact'}
        </button>
      </div>

      {symbol.trim() === '' && hotspots.length > 0 && (
        <div className="flex flex-wrap gap-1.5 border-b border-[var(--border-subtle)] px-3 py-2">
          {hotspots.slice(0, 14).map((row) => (
            <button
              key={row.id}
              type="button"
              onClick={() => {
                setSymbol(row.label);
                void run(row.label);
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
        ) : loading && !result ? (
          <Notice text="Walking the frontier…" />
        ) : !result ? (
          <Notice
            text="What would you change?"
            detail="Pick a symbol above, or type any qualified name. The answer is every file that has to be touched with it, nearest first."
          />
        ) : result.files.length === 0 ? (
          <Notice
            text="Nothing else is affected"
            detail={
              klass === 'body'
                ? 'A body change is observable only inside the symbol — that is the whole point of fingerprinting.'
                : 'No recorded relationship reaches this symbol from outside.'
            }
          />
        ) : (
          <div className="flex flex-col gap-4 p-4">
            <header className="text-[10px] text-[var(--text-tertiary)]">
              <span className="font-medium text-[var(--text-main)]">
                {result.file_total} {result.file_total === 1 ? 'file' : 'files'}
              </span>
              <span className="ml-2">{result.symbol_total} symbols</span>
              <span className="ml-2">
                class {result.class} · channels {result.channels.join(', ') || 'none'} · reached{' '}
                {result.depth_reached} {result.depth_reached === 1 ? 'hop' : 'hops'}
              </span>
              {result.truncated && <span className="ml-2 text-[var(--warning)]">truncated</span>}
            </header>

            {direct.length > 0 && (
              <FileGroup
                title="Touch these first"
                hint="These reference the changed symbol directly."
                files={direct}
              />
            )}
            {transitive.length > 0 && (
              <FileGroup
                title="Reached transitively"
                hint="Affected through other affected code — check these before you finish."
                files={transitive}
              />
            )}

            {result.caveats.length > 0 && (
              <section>
                <h3 className="text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
                  Below the confidence floor — recorded, not propagating
                </h3>
                <p className="mt-1 text-[9px] leading-[1.5] text-[var(--text-tertiary)]">
                  These relationships are recorded but too uncertain to treat as impact. They are
                  listed rather than hidden so you can judge them yourself.
                </p>
                <ul className="mt-2 flex flex-col gap-1">
                  {result.caveats.slice(0, 50).map((edge, i) => (
                    <li
                      key={`${edge.other}:${edge.channel}:${i}`}
                      className="flex items-baseline gap-2 rounded-[var(--radius-sm)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2.5 py-1.5"
                    >
                      <span className="min-w-0 flex-1 truncate font-mono text-[10px]">{edge.other}</span>
                      <span className="shrink-0 text-[9px] text-[var(--text-tertiary)]">{edge.channel}</span>
                      <span className="shrink-0 font-mono text-[10px] text-[var(--warning)]">
                        {edge.confidence.toFixed(2)}
                      </span>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function FileGroup({
  title,
  hint,
  files,
}: {
  title: string;
  hint: string;
  files: BlastView['files'];
}) {
  return (
    <section>
      <h3 className="text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
        {title} <span className="text-[var(--text-tertiary)]">({files.length})</span>
      </h3>
      <p className="mt-1 text-[9px] leading-[1.5] text-[var(--text-tertiary)]">{hint}</p>
      <ul className="mt-2 flex flex-col gap-1.5">
        {files.map((file) => (
          <li
            key={file.path}
            className="rounded-[var(--radius-card)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-3 py-2"
          >
            <div className="flex items-baseline gap-2">
              <span className="min-w-0 flex-1 truncate font-mono text-[11px]">{file.path}</span>
              <span className="shrink-0 text-[9px] text-[var(--text-tertiary)]">
                {file.symbols.length} {file.symbols.length === 1 ? 'symbol' : 'symbols'} ·{' '}
                {file.hops} {file.hops === 1 ? 'hop' : 'hops'}
              </span>
            </div>
            <ul className="mt-1.5 flex flex-col gap-0.5">
              {file.symbols.map((symbol) => (
                <li key={symbol.id} className="flex items-baseline gap-2 text-[10px]">
                  <span className="min-w-0 flex-1 truncate text-[var(--text-tertiary)]">
                    <span className="font-mono text-[var(--text-faint)]">:{symbol.start_line}</span>{' '}
                    {symbol.qualified_name}
                  </span>
                  <span className="shrink-0 text-[9px] uppercase tracking-[0.06em] text-[var(--text-faint)]">
                    {symbol.channel}
                  </span>
                  <span className="w-8 shrink-0 text-right font-mono text-[var(--text-tertiary)]">
                    {symbol.confidence.toFixed(2)}
                  </span>
                </li>
              ))}
            </ul>
          </li>
        ))}
      </ul>
    </section>
  );
}