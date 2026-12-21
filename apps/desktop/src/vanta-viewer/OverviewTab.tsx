import { useCallback, useEffect, useState } from 'react';
import { viewerFingerprints, viewerFile, hexOf, type FileFingerprintView, type FileDetailView } from '../lib/api/vantaViewer';
import FingerprintLevels from './FingerprintLevels';

const PAGE = 400;

/**
 * The Index tab: every file the store knows, and what it declares.
 *
 * A file is listed by its content hash rather than parsed for display, because
 * the hash is what decides staleness — the same number the Merkle tree folds and
 * the delta engine compares.
 */
export default function OverviewTab({ dir }: { dir: string }) {
  const [rows, setRows] = useState<FileFingerprintView[]>([]);
  const [shown, setShown] = useState(PAGE);
  const [selected, setSelected] = useState<string | null>(null);
  const [detail, setDetail] = useState<FileDetailView | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const paths = await viewerFingerprints(dir);
      // Path-sorted, so the list does not reshuffle between polls.
      paths.sort((a, b) => a.path.localeCompare(b.path));
      setRows(paths);
      setShown(PAGE);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    void load();
  }, [load]);

  const open = useCallback(
    async (path: string) => {
      setSelected(path);
      setDetail(null);
      try {
        setDetail(await viewerFile(dir, path));
      } catch (e) {
        setError(String(e));
      }
    },
    [dir],
  );

  if (loading) return <Notice text="Reading content fingerprints…" />;
  if (error) return <Notice text={error} tone="error" />;
  if (rows.length === 0) {
    return (
      <Notice
        text="Nothing indexed yet"
        detail="Run a reindex from Aleph, or wait for the first save — VANTA indexes on change, not on open."
      />
    );
  }

  const visible = rows.slice(0, shown);

  return (
    <div className="flex h-full min-h-0">
      <div className="flex min-h-0 flex-1 flex-col border-r border-[var(--border-subtle)]">
        <div className="flex items-center gap-2 border-b border-[var(--border-subtle)] px-3 py-2 text-[11px] text-[var(--text-tertiary)]">
          <span className="font-medium text-[var(--text-main)]">{rows.length}</span> files
          <span className="text-[var(--text-faint)]">·</span>
          <span>hash decides staleness</span>
          <button
            type="button"
            onClick={() => void load()}
            className="ml-auto rounded-[var(--radius-button)] px-2 py-0.5 transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]"
          >
            Refresh
          </button>
        </div>
        <ul className="min-h-0 flex-1 overflow-y-auto">
          {visible.map((row) => (
            <li key={row.path}>
              <button
                type="button"
                onClick={() => void open(row.path)}
                className={
                  selected === row.path
                    ? 'flex w-full items-center gap-3 border-b border-[var(--border-subtle)] bg-[var(--accent-soft)] px-3 py-1.5 text-left'
                    : 'flex w-full items-center gap-3 border-b border-[var(--border-subtle)] px-3 py-1.5 text-left transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]'
                }
              >
                <span className="min-w-0 flex-1 truncate text-[11px]">{row.path}</span>
                <span className="shrink-0 font-mono text-[10px] text-[var(--text-faint)]">
                  {hexOf(row.content_hash).slice(0, 10)}
                </span>
              </button>
            </li>
          ))}
          {shown < rows.length && (
            <li className="px-3 py-2">
              <button
                type="button"
                onClick={() => setShown((n) => n + PAGE)}
                className="text-[11px] text-[var(--accent)]"
              >
                Show {Math.min(PAGE, rows.length - shown)} more ({rows.length - shown} left)
              </button>
            </li>
          )}
        </ul>
      </div>

      <aside className="min-h-0 w-[430px] shrink-0 overflow-y-auto">
        {!selected ? (
          <Notice text="Select a file" detail="Every row carries the hash VANTA folds into the Merkle tree." />
        ) : detail === null ? (
          <Notice text="Loading declarations…" />
        ) : !detail.known ? (
          <Notice
            text="Not indexed"
            detail="The store has never seen this path. It will appear after the next save, or a reindex."
          />
        ) : (
          <div className="p-4">
            <h2 className="font-mono text-[11px] break-all">{detail.path}</h2>
            <p className="mt-1 text-[10px] text-[var(--text-faint)]">file id {detail.file_id}</p>
            <p className="mt-4 text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
              {detail.symbols.length} declarations
            </p>
            <ul className="mt-2 flex flex-col gap-2">
              {detail.symbols.map((symbol) => (
                <li
                  key={symbol.id}
                  className="rounded-[var(--radius-card)] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-3"
                >
                  <div className="flex items-baseline gap-2">
                    <span className="text-[12px] font-medium">{symbol.name}</span>
                    <span className="rounded-[var(--radius-sm)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[9px] uppercase tracking-[0.06em] text-[var(--text-tertiary)]">
                      {symbol.kind}
                    </span>
                    <span className="ml-auto font-mono text-[10px] text-[var(--text-faint)]">
                      {symbol.id}
                    </span>
                  </div>
                  <p className="mt-1 text-[10px] text-[var(--text-tertiary)]">
                    lines {symbol.start_line}–{symbol.end_line}
                    {symbol.container ? ` · in ${symbol.container}` : ''}
                  </p>
                  <FingerprintLevels fingerprint={symbol.fingerprint} />
                </li>
              ))}
            </ul>
          </div>
        )}
      </aside>
    </div>
  );
}

export function Notice({ text, detail, tone }: { text: string; detail?: string; tone?: 'error' }) {
  return (
    <div className="flex h-full items-center justify-center px-8">
      <div className="max-w-[300px] text-center">
        <p className={tone === 'error' ? 'text-[12px] font-medium text-[var(--error)]' : 'text-[12px] font-medium'}>
          {text}
        </p>
        {detail && (
          <p className="mt-1.5 text-[11px] leading-[1.6] text-[var(--text-tertiary)]">{detail}</p>
        )}
      </div>
    </div>
  );
}
