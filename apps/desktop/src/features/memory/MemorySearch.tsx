import { useEffect, useRef, useState, useCallback, useMemo } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { useStore } from '../../store';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import {
  MagnifyingGlassIcon as Search01Icon,
  XIcon as Cancel01Icon,
  FileIcon as File01Icon,
  FileCodeIcon,
  LightbulbIcon as Idea01Icon,
  CheckSquareIcon as Task01Icon,
  SealCheckIcon as CheckmarkBadge01Icon,
  LinkIcon as Link01Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { memoryApi } from '../../lib/api/memory';
import type { UnifiedSearchResult } from '../../lib/api/memory';
import { Loader } from '../../packages/motion';
import './memory.css';

interface TypeMeta {
  icon: IconSvgElement;
  color: string;
  label: string;
}

const TYPE_CONFIG: Record<string, TypeMeta> = {
  symbol: { icon: FileCodeIcon, color: 'var(--success)', label: 'Symbol' },
  knowledge: { icon: Idea01Icon, color: 'var(--warning)', label: 'Knowledge' },
  plan: { icon: Task01Icon, color: 'var(--accent)', label: 'Plan' },
  decision: { icon: CheckmarkBadge01Icon, color: 'var(--error)', label: 'Decision' },
};

/** Result cards rendered at once before the list asks to show the rest. */
const RESULT_LIMIT = 100;

function highlightText(text: string, query: string): React.ReactNode {
  if (!query.trim() || !text) return text || '';
  const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const parts = text.split(new RegExp(`(${escaped})`, 'gi'));
  if (parts.length === 1) return text;
  return parts.map((part, i) =>
    part.toLowerCase() === query.toLowerCase() ? (
      /* The matched run. A search term is highlighted the way a browser
         highlights one, and its 2px of horizontal breathing room is a property
         of the mark rather than of the panel's rhythm — which is why it is a
         class here and not a token: it is not spacing between things. */
      <span key={i} className="haru-memory-hit">
        {part}
      </span>
    ) : (
      part
    )
  );
}

function extractFileAndDependencies(r: UnifiedSearchResult) {
  const raw = r.payload;
  const payload: Record<string, unknown> =
    raw !== null && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  const fileish = payload.file || payload.path || payload.source_file || null;
  let relatedFile: string | null = typeof fileish === 'string' ? fileish : null;
  let depCount = 0;
  const depDetails: string[] = [];

  if (!relatedFile && r.subtitle && (r.subtitle.includes('/') || r.subtitle.includes('\\') || r.subtitle.endsWith('.ts') || r.subtitle.endsWith('.tsx') || r.subtitle.endsWith('.rs'))) {
    relatedFile = r.subtitle;
  }

  if (payload.related_symbols) {
    if (Array.isArray(payload.related_symbols)) {
      depCount += payload.related_symbols.length;
      depDetails.push(...payload.related_symbols);
    } else if (typeof payload.related_symbols === 'string') {
      const parts = payload.related_symbols.split(',').filter(Boolean);
      depCount += parts.length;
      depDetails.push(...parts);
    }
  }

  if (payload.related_facts) {
    if (Array.isArray(payload.related_facts)) depCount += payload.related_facts.length;
    else if (typeof payload.related_facts === 'string') depCount += payload.related_facts.split(',').filter(Boolean).length;
  }

  if (payload.references_count && typeof payload.references_count === 'number') {
    depCount += payload.references_count;
  }

  if (payload.steps) {
    try {
      const stepsArr = typeof payload.steps === 'string' ? JSON.parse(payload.steps) : payload.steps;
      if (Array.isArray(stepsArr)) depCount += stepsArr.length;
    } catch {
      // malformed steps payload - ignore
    }
  }

  return { relatedFile, depCount, depDetails };
}

export default function MemorySearch() {
  const cdir = useStore((s) => s.currentDir);
  const [searchQuery, setSearchQuery] = useState('');
  const [searchResults, setSearchResults] = useState<UnifiedSearchResult[]>([]);
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);
  const searchAll = useCallback(async (dir: string, query: string) => {
    if (!dir || !query.trim()) {
      setSearchResults([]);
      return;
    }
    setSearchLoading(true);
    try {
      const res = await memoryApi.searchAll(dir, query);
      setSearchResults(Array.isArray(res) ? res : []);
      setSearchError(null);
      notifiedError.current = null;
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      setSearchError(`Search failed — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        useStore.getState().addNotification(`Memory search failed — ${detail}`, 'error');
      }
      setSearchResults([]);
    } finally {
      setSearchLoading(false);
    }
  }, []);
  const [input, setInput] = useState(searchQuery);
  const [typeFilter, setTypeFilter] = useState<Set<string>>(new Set(Object.keys(TYPE_CONFIG)));
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (cdir && searchQuery) searchAll(cdir, searchQuery);
  }, [cdir, searchQuery, searchAll]);

  const handleChange = useCallback(
    (val: string) => {
      setInput(val);
      setShowAllResults(false);
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        if (cdir) {
          setSearchQuery(val);
          searchAll(cdir, val);
        }
      }, 250);
    },
    [cdir, setSearchQuery, searchAll]
  );

  const toggleType = (t: string) => {
    setTypeFilter((prev) => {
      const n = new Set(prev);
      if (n.has(t)) n.delete(t);
      else n.add(t);
      return n;
    });
  };

  const clearSearch = () => {
    setInput('');
    setSearchQuery('');
    setSearchResults([]);
    setSearchError(null);
    setShowAllResults(false);
  };

  // Memoized so the per-result payload JSON.parse only runs when the result
  // set actually changes, not on every keystroke-driven re-render.
  const filtered = useMemo(
    () => searchResults.filter((r) => typeFilter.has(r.result_type)),
    [searchResults, typeFilter],
  );
  // A deep search can match thousands of rows and every card is a motion.div:
  // the list pages itself instead of mounting all of them. The bound is applied
  // *before* mapping, because the map parses each payload - doing that for rows
  // that are not rendered was the blocking part.
  const [showAllResults, setShowAllResults] = useState(false);
  const rows = useMemo(() => {
    const source = showAllResults ? filtered : filtered.slice(0, RESULT_LIMIT);
    return source.map((r) => ({ r, cfg: TYPE_CONFIG[r.result_type] || { icon: File01Icon, color: 'var(--info)', label: r.result_type || 'result' }, ...extractFileAndDependencies(r) }));
  }, [filtered, showAllResults]);
  const hasActiveFilters = typeFilter.size !== Object.keys(TYPE_CONFIG).length;

  return (
    /* The gutter and the block gap come from `.haru-memory-body`
       (`--panel-pad` / `--memory-card-gap`) — the search box is exactly one
       `--row-h` tall and the results are `--memory-card-gap` apart, which is the
       same rhythm the graph's node list and the file tree now use. */
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)', flex: 1, minHeight: 0 }}>
      {/* Search Input Bar */}
      <div className="haru-memory-search">
        <span className="haru-memory-search-icon">
          <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.8} />
        </span>
        <input
          value={input}
          onChange={(e) => handleChange(e.target.value)}
          placeholder="Search symbols, facts, plans, decisions..."
          aria-label="Search project memory"
          autoFocus
          className="haru-memory-search-input"
        />
        {input && (
          <button onClick={clearSearch} className="haru-memory-icon-btn" aria-label="Clear search">
            <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.8} />
          </button>
        )}
      </div>

      {/* Filter Chips */}
      <div className="haru-memory-chips">
        {Object.entries(TYPE_CONFIG).map(([type, cfg]) => {
          const active = typeFilter.has(type);
          return (
            <button
              key={type}
              onClick={() => toggleType(type)}
              aria-pressed={active}
              className="haru-memory-tool-btn"
              data-active={active}
              style={{
                background: active ? `color-mix(in srgb, ${cfg.color} 15%, transparent)` : 'var(--overlay-hover)',
                color: active ? cfg.color : 'var(--text-dim)',
                fontFamily: 'var(--font-sans)',
                fontSize: 'var(--font-2xs)',
                opacity: active ? 1 : 0.55,
              }}
            >
              <span style={{ color: cfg.color, display: 'flex' }}>
                <PhosphorIcon icon={cfg.icon} size={11} strokeWidth={1.8} />
              </span>
              <span>{cfg.label}</span>
            </button>
          );
        })}
        {hasActiveFilters && (
          <button
            onClick={() => setTypeFilter(new Set(Object.keys(TYPE_CONFIG)))}
            className="haru-memory-icon-btn"
            style={{ fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)', width: 'auto', paddingInline: 'var(--row-pad-x)' }}
          >
            Reset
          </button>
        )}
      </div>

      {/* List-wise Results with In-Depth Details */}
      <div className="haru-memory-scroll-list">
        {searchLoading && (
          <div className="haru-memory-loading">
            <Loader variant="dots" />
          </div>
        )}

        {!searchLoading && !input && (
          /* `.haru-empty`: icon + one sentence (§5). The pre-search state is a
             prompt, not a failure, so it says what the search covers. */
          <div className="haru-empty">
            <span className="haru-empty-icon">
              <PhosphorIcon icon={Search01Icon} size={24} strokeWidth={1.5} />
            </span>
            <span className="haru-empty-sentence">
              Deep search across symbols, knowledge facts, plans, and session context
            </span>
          </div>
        )}

        {!searchLoading && input && searchError && (
          <div className="haru-empty">
            <span className="haru-empty-sentence" style={{ color: 'var(--error)' }}>{searchError}</span>
            <button
              onClick={() => { if (cdir) { setSearchError(null); searchAll(cdir, searchQuery); } }}
              className="haru-memory-tool-btn"
            >
              <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} />
              Retry
            </button>
          </div>
        )}

        {!searchLoading && input && !searchError && filtered.length === 0 && (
          <div className="haru-empty">
            <span className="haru-empty-sentence">No memory yet</span>
            <span className="haru-empty-hint">
              Run an agent to populate project memory.
            </span>
          </div>
        )}

        <AnimatePresence>
          {rows.map(({ r, cfg, relatedFile, depCount, depDetails }, i) => {
            return (
              <motion.div
                key={`${r.result_type ?? 'result'}:${r.id}`}
                initial={{ opacity: 0, y: 4 }}
                animate={{ opacity: 1, y: 0 }}
                // §5: 240ms ceiling, staggered by 30ms per row so a long result set still
                // reads as arriving rather than appearing. The stagger is capped: an
                // uncapped `i * 30ms` made the 300th row wait nine seconds.
                transition={{ duration: 0.18, delay: Math.min(i, 8) * 0.03, ease: [0.16, 1, 0.3, 1] }}
                className="haru-memory-card"
                data-interactive="true"
              >
                {/* Header Row: Type Badge + Title + Dependency Counter */}
                <div className="haru-memory-card-head">
                  <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', minWidth: 0 }}>
                    <span
                      className="haru-memory-fact"
                      style={{ background: `color-mix(in srgb, ${cfg.color} 14%, transparent)`, color: cfg.color }}
                    >
                      <PhosphorIcon icon={cfg.icon} size={10} strokeWidth={2} />
                      {cfg.label}
                    </span>

                    <span className="haru-memory-card-title">
                      {highlightText(r.title || r.id || '', input)}
                    </span>
                  </div>

                  {depCount > 0 && (
                    <span
                      className="haru-memory-chip"
                      title={`Connected with ${depCount} symbols/facts/steps`}
                    >
                      <PhosphorIcon icon={Link01Icon} size={9} strokeWidth={2} />
                      {depCount} {depCount === 1 ? 'connection' : 'connections'}
                    </span>
                  )}
                </div>

                {/* Related File path badge if available */}
                {relatedFile && (
                  <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', gap: 'var(--row-gap)' }}>
                    <span className="haru-memory-search-icon" style={{ color: 'var(--accent-2, var(--info))' }}>
                      <PhosphorIcon icon={File01Icon} size={11} strokeWidth={1.8} />
                    </span>
                    <span className="haru-memory-card-meta" style={{ color: 'var(--accent-2, var(--info))' }}>
                      {highlightText(relatedFile, input)}
                    </span>
                  </div>
                )}

                {/* Subtitle / Payload content */}
                {r.subtitle && r.subtitle !== relatedFile && (
                  <div className="haru-memory-card-body">
                    {highlightText(r.subtitle, input)}
                  </div>
                )}

                {/* Dependency tags if details exist */}
                {depDetails.length > 0 && (
                  <div className="haru-memory-chips">
                    {depDetails.slice(0, 3).map((dep, idx) => (
                      <span key={idx} className="haru-badge">
                        {dep}
                      </span>
                    ))}
                    {depDetails.length > 3 && (
                      <span className="haru-memory-card-meta">
                        +{depDetails.length - 3} more
                      </span>
                    )}
                  </div>
                )}
              </motion.div>
            );
          })}
        </AnimatePresence>
        {!showAllResults && filtered.length > rows.length ? (
          <button
            type="button"
            className="haru-memory-tool-btn"
            onClick={() => setShowAllResults(true)}
          >
            Show all {filtered.length} results
          </button>
        ) : null}
      </div>
    </div>
  );
}
