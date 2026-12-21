// TODO / FIXME explorer - a centre view tab that scans the project with the
// same `agent_grep` path the agent uses. The backend owns the search; this
// panel owns presentation and navigation only.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
  FlagIcon as Flag01Icon,
  ArrowRightIcon as ArrowRight01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { agentGrep } from '../../lib/api/search';
import type { GrepResult } from '../../store/haruStore';
import { Loader } from '../../packages/motion';
import {
  TODO_MARKERS,
  countMarkers,
  groupTodoMatches,
  relativeTodoPath,
  type TodoMarker,
} from './todoModel';
import './todos.css';

const MARKER_TONE: Record<TodoMarker, string> = {
  TODO: 'var(--info)',
  FIXME: 'var(--warning)',
  HACK: 'var(--error)',
  XXX: 'var(--text-muted)',
};

export default function TodoPanel() {
  const project = useHaruStore((s) => s.currentProject);
  const currentDir = useStore((s) => s.currentDir);
  const root = project?.path ?? currentDir ?? '';
  const [result, setResult] = useState<GrepResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  const requestRef = useRef(0);
  const scan = useCallback(async () => {
    if (!root) return;
    const request = ++requestRef.current;
    setLoading(true);
    setError(null);
    try {
      // `agent_grep` is a literal-string search (`rg -F`). Run each marker as
      // its own literal and merge; a regex would search for the pipe characters.
      const results = await Promise.all(
        TODO_MARKERS.map((marker) => agentGrep(root, marker, '', false, 2000)),
      );
      if (request !== requestRef.current) return;
      const seen = new Set<string>();
      const matches = results
        .flatMap((r) => r.matches)
        .filter((m) => {
          const key = `${m.path}:${m.line_number}`;
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
      setResult({
        matches,
        total_matches: matches.length,
        truncated: results.some((r) => r.truncated),
        files_searched: results.reduce((n, r) => Math.max(n, r.files_searched), 0),
      });
    } catch (e) {
      if (request !== requestRef.current) return;
      setError(e instanceof Error ? e.message : String(e));
      setResult(null);
    } finally {
      if (request === requestRef.current) setLoading(false);
    }
  }, [root]);

  useEffect(() => {
    void scan();
  }, [scan]);

  const groups = useMemo(() => groupTodoMatches(result?.matches ?? []), [result]);
  const counts = useMemo(() => countMarkers(groups), [groups]);
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return groups;
    return groups
      .map((g) => ({
        ...g,
        items: g.items.filter((i) => i.text.toLowerCase().includes(q) || g.path.toLowerCase().includes(q)),
      }))
      .filter((g) => g.items.length > 0);
  }, [groups, query]);

  const jump = (path: string, line: number) => {
    void (async () => {
      try { await useStore.getState().openFile(path); } catch { /* already open */ }
      window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path, line, column: 1 } }));
    })();
  };

  return (
    <div className="haru-todo-panel">
      <header className="haru-todo-header">
        <span className="haru-todo-title">
          <PhosphorIcon icon={Flag01Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
          TODO / FIXME
        </span>
        <span className="haru-todo-meta">
          {result ? `${result.total_matches} marker${result.total_matches === 1 ? '' : 's'}` : 'not scanned'}
          {result?.truncated ? ' · truncated' : ''}
        </span>
        <span className="haru-todo-spacer" />
        <label className="haru-todo-filter">
          <PhosphorIcon icon={Search01Icon} size={12} strokeWidth={1.5} color="var(--text-dim)" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter markers"
            aria-label="Filter TODO markers"
            spellCheck={false}
          />
        </label>
        <button className="haru-todo-refresh" onClick={() => void scan()} disabled={loading} title="Rescan project">
          {loading ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />}
        </button>
      </header>

      <div className="haru-todo-summary">
        {TODO_MARKERS.map((marker) => (
          <span key={marker} className="haru-todo-chip" style={{ color: MARKER_TONE[marker] }}>
            {marker}
            <b>{counts[marker]}</b>
          </span>
        ))}
      </div>

      {error && <div className="haru-todo-error" role="alert">Scan failed: {error}</div>}

      <div className="haru-todo-list">
        {!loading && !error && filtered.length === 0 && (
          <div className="haru-todo-empty">
            <PhosphorIcon icon={Flag01Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" />
            <span>
              {result
                ? query.trim()
                  ? `No markers match “${query.trim()}”.`
                  : 'No TODO/FIXME markers in this project.'
                : 'No project open.'}
            </span>
          </div>
        )}
        {filtered.map((group) => (
          <section key={group.path} className="haru-todo-file">
            <div className="haru-todo-file-head" title={group.path}>
              <span className="haru-todo-file-name">{relativeTodoPath(group.path, root)}</span>
              <span className="haru-todo-file-count">{group.items.length}</span>
            </div>
            {group.items.map((item) => (
              <button
                key={`${item.path}:${item.line}`}
                className="haru-todo-row"
                onClick={() => jump(item.path, item.line)}
                title={`${item.path}:${item.line}`}
              >
                <span className="haru-todo-marker" style={{ color: MARKER_TONE[item.marker] }}>{item.marker}</span>
                <span className="haru-todo-line">{item.line}</span>
                <span className="haru-todo-text">{item.text}</span>
                <PhosphorIcon icon={ArrowRight01Icon} size={12} strokeWidth={1.5} color="var(--text-dim)" />
              </button>
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}
