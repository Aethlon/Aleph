import { useEffect, useState, useCallback, useRef } from 'react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import './memory.css';
import {
  FileIcon as File01Icon,
  MagnifyingGlassIcon as Search01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  DatabaseIcon as Database01Icon,
} from '@phosphor-icons/react';
import {
  getIndexerStats,
  getIndexerDump,
  type IndexerStats,
  type IndexedFileRow,
  type IndexedSymbolRow,
} from '../../lib/api/indexer';
import { Loader } from '../../packages/motion';
import { isIndexingStatus } from './memoryStatus';

const STAT_ROWS: ReadonlyArray<{ key: keyof IndexerStats; label: string }> = [
  { key: 'files', label: 'files' },
  { key: 'symbols', label: 'symbols' },
  { key: 'imports', label: 'imports' },
  { key: 'references', label: 'references' },
  { key: 'dependencies', label: 'dependency edges' },
  { key: 'chunks', label: 'code chunks' },
  { key: 'summaries', label: 'summaries' },
];

export default function IndexView() {
  const cdir = useStore((s) => s.currentDir);
  const indexVersion = useHaruStore((s) => s.indexVersion);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const [stats, setStats] = useState<IndexerStats | null>(null);
  const [files, setFiles] = useState<IndexedFileRow[]>([]);
  const [symbols, setSymbols] = useState<IndexedSymbolRow[]>([]);
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);

  const refresh = useCallback(async (dir: string, q: string) => {
    if (!dir) return;
    setLoading(true);
    try {
      const [s, dump] = await Promise.all([
        getIndexerStats(dir),
        getIndexerDump(dir, q, 200),
      ]);
      setStats(s);
      setFiles(dump.files);
      setSymbols(dump.symbols);
      setLoadError(null);
      notifiedError.current = null;
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      setLoadError(`Could not read the code index — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        useStore.getState().addNotification(`Code index failed to load — ${detail}`, 'error');
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (cdir) void refresh(cdir, '');
  }, [cdir, refresh, indexVersion]);

  const isIndexing = isIndexingStatus(indexingStatus);

  const runSearch = () => {
    if (cdir) void refresh(cdir, query.trim());
  };

  return (
    /* The gutter and the block gap come from `.haru-memory-body`. The two section
       labels below are `.haru-section` (on `--section-h`) and the rows under them
       are `.haru-row` (on `--row-h`), so this list is the same list the file tree
       renders rather than a 5px-padded list of its own. The `max-width` keeps the
       wide-mode measure sane across the whole workbench stage. */
    <div style={{ maxWidth: 960, margin: '0 auto', width: '100%', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-card-head">
        <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
          <span className="haru-memory-heading-icon">
            <PhosphorIcon icon={Database01Icon} size={16} strokeWidth={1.6} />
          </span>
          <span className="haru-memory-heading-title" style={{ fontSize: 'var(--font-xs)' }}>
            Code Index
          </span>
          {isIndexing && (
            <span className="haru-memory-chip">
              <Loader variant="dots" size={3} gap={2} />
              {indexPhase.toLowerCase()}
            </span>
          )}
        </div>
        <button
          onClick={() => { if (cdir) void refresh(cdir, query.trim()); }}
          className="haru-memory-tool-btn"
        >
          <PhosphorIcon icon={RefreshIcon} size={12} />
          refresh
        </button>
      </div>

      {stats && (
        <div className="haru-memory-chips">
          {STAT_ROWS.map(({ key, label }) => (
            <span key={key} className="haru-badge">
              {Number(stats[key]).toLocaleString()} {label}
            </span>
          ))}
        </div>
      )}

      <div className="haru-memory-search">
        <span className="haru-memory-search-icon">
          <PhosphorIcon icon={Search01Icon} size={13} />
        </span>
        <input
          type="text"
          placeholder="filter files & symbols…"
          aria-label="Filter the indexed files and symbols"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Enter') runSearch(); }}
          className="haru-memory-search-input"
        />
      </div>

      {loading ? (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
          loading index…
        </div>
      ) : loadError ? (
        <div className="haru-empty">
          <span className="haru-empty-sentence" style={{ color: 'var(--error)' }}>{loadError}</span>
          <button onClick={runSearch} className="haru-memory-tool-btn">
            <PhosphorIcon icon={RefreshIcon} size={12} />
            Retry
          </button>
        </div>
      ) : (
        <>
          <div className="haru-memory-section" style={{ gap: 'var(--row-gap)' }}>
            <div className="haru-section">
              <span className="haru-section-title">Indexed files</span>
              <span className="haru-section-meta">
                <span className="haru-badge">{files.length}</span>
              </span>
            </div>
            {files.length === 0 ? (
              <div className="haru-empty">
                <span className="haru-empty-sentence">
                  {isIndexing ? 'files appear here once indexing finishes.' : 'no indexed files - start the indexer from the status bar.'}
                </span>
              </div>
            ) : (
              <div className="haru-memory-list" style={{ maxHeight: 340, overflowY: 'auto' }}>
                {files.map((f) => (
                  <div key={f.path} className="haru-row">
                    <span className="haru-row-icon" style={{ color: 'var(--info, var(--accent))' }}>
                      <PhosphorIcon icon={File01Icon} size={12} />
                    </span>
                    <span className="haru-row-label haru-row-label-mono" style={{ color: 'var(--text-main)' }}>
                      {f.path}
                    </span>
                    <span className="haru-row-meta" style={{ flexShrink: 0 }}>
                      {f.language} · {f.symbols} sym
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="haru-memory-section" style={{ gap: 'var(--row-gap)' }}>
            <div className="haru-section">
              <span className="haru-section-title">Symbols</span>
              <span className="haru-section-meta">
                <span className="haru-badge">{symbols.length}</span>
              </span>
            </div>
            {symbols.length === 0 ? (
              <div className="haru-empty">
                <span className="haru-empty-sentence">no symbols match.</span>
              </div>
            ) : (
              <div className="haru-memory-list" style={{ maxHeight: 340, overflowY: 'auto' }}>
                {symbols.map((s, i) => (
                  <div
                    key={`${s.path}:${s.name}:${i}`}
                    className="haru-row"
                    title={`${s.name} — ${s.path}:${s.line}`}
                  >
                    <span className="haru-row-label haru-row-label-mono" style={{ color: 'var(--accent)' }}>
                      {s.name}
                    </span>
                    <span className="haru-badge">{s.kind}</span>
                    <span className="haru-row-meta">
                      {s.path}:{s.line}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}
