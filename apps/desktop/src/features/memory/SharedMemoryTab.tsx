import { useEffect, useState, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { useStore } from '../../store';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick01Icon,
  XIcon as Cancel01Icon,
  ClockIcon as Clock01Icon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';
import {
  SharedMemoryEntry,
  listSharedMemory,
  approveSharedMemory,
  rejectSharedMemory,
  querySharedMemory,
} from '../../lib/api/shared';

type VisibilityFilter = 'all' | 'draft' | 'approved' | 'rejected';

const FILTERS: { value: VisibilityFilter; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'draft', label: 'Drafts' },
  { value: 'approved', label: 'Approved' },
  { value: 'rejected', label: 'Rejected' },
];

function truncateBody(body: string, max = 160): string {
  if (body.length <= max) return body;
  return body.slice(0, max) + '…';
}

export default function SharedMemoryTab() {
  const cdir = useStore((s) => s.currentDir);
  const [entries, setEntries] = useState<SharedMemoryEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [filter, setFilter] = useState<VisibilityFilter>('all');
  const [query, setQuery] = useState('');
  const list = useBoundedList(entries);

  const load = useCallback(async () => {
    if (!cdir) {
      setEntries([]);
      return;
    }
    setLoading(true);
    try {
      const visibility = filter === 'all' ? undefined : filter;
      const items = query.trim()
        ? await querySharedMemory(cdir, query.trim())
        : await listSharedMemory(cdir, visibility);
      setEntries(Array.isArray(items) ? items : []);
    } catch {
      setEntries([]);
    } finally {
      setLoading(false);
    }
  }, [cdir, filter, query]);

  // How long to wait before asking. A search box debounces; a plain visibility
  // filter does not. Named here rather than read from `query` inside the effect,
  // because `load` already carries the keystroke - a dep on both is one honest
  // dependency, and it is the one the effect can actually act on.
  const debounceMs = query.trim() ? 250 : 0;

  useEffect(() => {
    const t = setTimeout(load, debounceMs);
    return () => clearTimeout(t);
  }, [load, debounceMs]);

  const handleApprove = async (id: string) => {
    if (!cdir) return;
    try {
      await approveSharedMemory(cdir, id);
      await load();
    } catch {
      // non-fatal — keep the list as-is
    }
  };

  const handleReject = async (id: string) => {
    if (!cdir) return;
    try {
      await rejectSharedMemory(cdir, id);
      await load();
    } catch {
      // non-fatal — keep the list as-is
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)', flex: 1, minHeight: 0 }}>
      {/* Toolbar: search + visibility filter. The field is one `--row-h` and the
          filter buttons are `--row-h` too, so the two halves of the toolbar share
          a baseline instead of sitting 4px apart. */}
      <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
        <div className="haru-memory-search" style={{ flex: 1, minWidth: 0 }}>
          <span className="haru-memory-search-icon">
            <PhosphorIcon icon={Search01Icon} size={12} strokeWidth={1.8} />
          </span>
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search shared memory..."
            aria-label="Search cross-project memory"
            className="haru-memory-search-input"
          />
        </div>
        <div className="haru-memory-chips" style={{ flexShrink: 0 }}>
          {FILTERS.map((f) => {
            const isActive = filter === f.value;
            return (
              <button
                key={f.value}
                onClick={() => setFilter(f.value)}
                aria-pressed={isActive}
                className="haru-memory-tool-btn"
                data-active={isActive}
                style={{
                  background: isActive ? 'color-mix(in srgb, var(--info) 18%, transparent)' : 'transparent',
                  fontFamily: 'var(--font-sans)',
                  fontWeight: isActive ? 600 : 400,
                  height: 'var(--row-h)',
                  padding: '0 var(--row-pad-x)',
                }}
              >
                {f.label}
              </button>
            );
          })}
        </div>
      </div>

      {loading && entries.length === 0 && (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      )}

      {!loading && entries.length === 0 && (
        <div className="haru-empty">
          <span className="haru-empty-sentence">No memory yet</span>
          <span className="haru-empty-hint">
            Run an agent to populate project memory.
          </span>
        </div>
      )}

      <AnimatePresence>
        {list.visible.map((e, idx) => {
          const isDraft = e.visibility === 'draft';
          const scopeColor = e.scope === 'project' ? 'color-mix(in srgb, var(--accent) 12%, transparent)' : 'color-mix(in srgb, var(--info) 12%, transparent)';
          return (
            <motion.div
              key={e.id}
              initial={{ opacity: 0, y: 4 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -4 }}
              transition={{ duration: 0.18, delay: Math.min(idx, 8) * 0.02, ease: [0.16, 1, 0.3, 1] }}
              className="haru-memory-card"
            >
              {/* One row: scope chip, visibility chip, title, date. The chips are
                  `--badge-h` like every other count chip in the shell. */}
              <div className="haru-memory-card-head">
                <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', minWidth: 0 }}>
                  <span
                    className="haru-memory-fact"
                    style={{ background: scopeColor, color: 'var(--accent)' }}
                  >
                    {e.scope}
                  </span>
                  <span
                    className="haru-memory-fact"
                    style={{
                      background: isDraft ? 'color-mix(in srgb, var(--warning) 12%, transparent)' : e.visibility === 'rejected' ? 'color-mix(in srgb, var(--error) 12%, transparent)' : 'color-mix(in srgb, var(--success) 12%, transparent)',
                      color: isDraft ? 'var(--warning)' : e.visibility === 'rejected' ? 'var(--error)' : 'var(--success)',
                    }}
                  >
                    {e.visibility}
                  </span>
                  <span className="haru-memory-card-title">{e.title}</span>
                </div>
                <span className="haru-memory-chips" style={{ flexWrap: 'nowrap', flexShrink: 0 }}>
                  <PhosphorIcon icon={Clock01Icon} size={10} strokeWidth={1.8} />
                  <span className="haru-memory-card-meta">
                    {new Date(e.updated_at || e.created_at).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}
                  </span>
                </span>
              </div>

              <div className="haru-memory-card-body">
                {truncateBody(e.body)}
              </div>

              <div className="haru-memory-card-head">
                <span className="haru-memory-card-meta">
                  {e.source_project_path || e.source_project_id || 'unknown source'}
                </span>
                {isDraft && (
                  <div className="haru-memory-chips" style={{ flexShrink: 0 }}>
                    <button
                      onClick={() => handleApprove(e.id)}
                      aria-label={`Approve ${e.title}`}
                      className="haru-memory-tool-btn"
                      style={{ background: 'color-mix(in srgb, var(--success) 10%, transparent)', color: 'var(--success)', fontFamily: 'var(--font-sans)', fontWeight: 500 }}
                    >
                      <PhosphorIcon icon={Tick01Icon} size={10} strokeWidth={2} />
                      Approve
                    </button>
                    <button
                      onClick={() => handleReject(e.id)}
                      aria-label={`Reject ${e.title}`}
                      className="haru-memory-tool-btn"
                      style={{ background: 'color-mix(in srgb, var(--error) 10%, transparent)', color: 'var(--error)', fontFamily: 'var(--font-sans)', fontWeight: 500 }}
                    >
                      <PhosphorIcon icon={Cancel01Icon} size={10} strokeWidth={2} />
                      Reject
                    </button>
                  </div>
                )}
              </div>
            </motion.div>
          );
        })}
      </AnimatePresence>
      <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
    </div>
  );
}
