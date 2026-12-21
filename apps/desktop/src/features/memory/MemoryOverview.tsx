import { useEffect, useState, useCallback, useRef } from 'react';
import { motion } from 'framer-motion';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { FONTS } from '../../components/agentic/constants';
import { Loader } from '../../packages/motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  FileIcon as File01Icon,
  BrainIcon as Brain02Icon,
  LightbulbIcon as Idea01Icon,
  CheckSquareIcon as Task01Icon,
  SealCheckIcon as CheckmarkBadge01Icon,
  ChatCircleIcon as Message02Icon,
  ArrowRightIcon as ArrowRight01Icon,
  TreeStructureIcon as HierarchySquare01Icon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';

import { memoryApi, MemoryOverview as IMemoryOverview } from '../../lib/api/memory';
import { isIndexingStatus } from './memoryStatus';
import './memory.css';

type NavigateTab = 'overview' | 'graph' | 'knowledge' | 'plans' | 'patterns' | 'constraints' | 'episodes' | 'decisions' | 'trace' | 'sessions' | 'search' | 'shared';

/* Theme-aware stat palette (follows all 16 themes). */
const STAT_ITEMS = [
  { key: 'file_count', icon: File01Icon, label: 'Files', desc: 'Indexed workspace files', color: 'var(--info)' },
  { key: 'symbol_count', icon: Brain02Icon, label: 'Symbols', desc: 'Functions, classes & types', color: 'var(--success)' },
  { key: 'knowledge_count', icon: Idea01Icon, label: 'Knowledge Facts', desc: 'Extracted facts & architecture', color: 'var(--warning)' },
  { key: 'plan_count', icon: Task01Icon, label: 'Task Plans', desc: 'Recorded plan execution strategies', color: 'var(--accent)' },
  { key: 'decision_count', icon: CheckmarkBadge01Icon, label: 'Decisions', desc: 'Technical design decisions', color: 'var(--error)' },
  { key: 'session_count', icon: Message02Icon, label: 'Sessions', desc: 'Compacted chat history checkpoints', color: 'var(--text-muted)' },
] as const;

function ErrorState({ message, busy, onRetry }: { message: string; busy?: boolean; onRetry: () => void }) {
  return (
    <div style={{
      display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 10,
      padding: '1.5rem 1rem', textAlign: 'center',
    }}>
      <span style={{ fontSize: 'var(--font-xs)', color: 'var(--error)', fontFamily: FONTS.sans, wordBreak: 'break-word' }}>
        {message}
      </span>
      <button
        onClick={onRetry}
        disabled={busy}
        style={{
          display: 'flex', alignItems: 'center', gap: 6,
          padding: '5px 12px', borderRadius: 7,
          background: 'var(--bg-card)', border: '1px solid var(--border)',
          color: 'var(--text-muted)', fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono,
          cursor: busy ? 'default' : 'pointer', opacity: busy ? 0.6 : 1,
        }}
      >
        {busy && <Loader variant="dots" />}
        {busy ? 'retrying…' : 'Retry'}
      </button>
    </div>
  );
}

export default function MemoryOverview({ onNavigate }: { onNavigate?: (tab: NavigateTab) => void }) {
  const cdir = useStore((s) => s.currentDir);
  const indexVersion = useHaruStore((s) => s.indexVersion);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexerDetail = useHaruStore((s) => s.indexerDetail);
  const [overview, setOverview] = useState<IMemoryOverview | null>(null);
  const [overviewLoading, setOverviewLoading] = useState(false);
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);

  const fetchOverview = useCallback(async (dir: string) => {
    if (!dir) return;
    setOverviewLoading(true);
    try {
      const res = await memoryApi.getOverview(dir);
      setOverview(res);
      setOverviewError(null);
      notifiedError.current = null;
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      setOverviewError(`Could not read workspace memory — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        useStore.getState().addNotification(`Memory overview failed — ${detail}`, 'error');
      }
    } finally {
      setOverviewLoading(false);
    }
  }, []);

  useEffect(() => {
    if (cdir) fetchOverview(cdir);
  }, [cdir, fetchOverview, indexVersion]);

  if (overviewError && !overview) {
    return (
      <div style={{ maxWidth: 900, margin: '0 auto', display: 'flex', justifyContent: 'center' }}>
        <ErrorState message={overviewError} busy={overviewLoading} onRetry={() => cdir && fetchOverview(cdir)} />
      </div>
    );
  }

  if (overviewLoading || !overview) {
    return (
      <div style={{ maxWidth: 900, margin: '0 auto', display: 'flex', flexDirection: 'column', gap: 'var(--section-gap)' }}>
        {[100, 80, 60].map((w, i) => (
          <motion.div
            key={i}
            animate={{ opacity: [0.15, 0.4, 0.15] }}
            transition={{ duration: 1.5, repeat: Infinity, delay: i * 0.12 }}
            style={{ height: 64, borderRadius: 12, background: 'var(--bg-card)', border: '1px solid var(--border)', width: `${w}%` }}
          />
        ))}
      </div>
    );
  }

  const total = overview.file_count + overview.symbol_count;
  const isIndexing = isIndexingStatus(indexingStatus);
  const liveFileCount = isIndexing && indexerDetail
    ? Math.max(overview.file_count, indexerDetail.cached_files + indexerDetail.queued_files)
    : overview.file_count;
  const health = total > 0 ? Math.min(100, Math.round((overview.symbol_count / Math.max(overview.file_count, 1)) * 100)) : 0;
  const healthColor = health > 60 ? 'var(--accent)' : health > 30 ? 'var(--warning)' : 'var(--error)';

  const radius = 24;
  const circumference = 2 * Math.PI * radius;
  const strokeDashoffset = circumference - (circumference * health) / 100;
  const contribution = STAT_ITEMS.map(item => ({ ...item, value: overview[item.key as keyof typeof overview] as number }));
  const contributionTotal = contribution.reduce((sum, item) => sum + item.value, 0) || 1;
  let pieOffset = 0;

  return (
    /* The gutter comes from `.haru-memory-body`; this view keeps its own wider
       measure (`max-width`) because it is a dashboard rather than a list, but
       every gap and inset below is a token so it still sits on the panel's
       rhythm. */
    <div style={{ maxWidth: 960, margin: '0 auto', display: 'flex', flexDirection: 'column', gap: 'var(--section-gap)', width: '100%', boxSizing: 'border-box' }}>
      {/* ── Editorial Hero Health Banner ── */}
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.25, ease: [0.22, 1, 0.36, 1] }}
        style={{
          padding: '1.75rem 2rem',
          borderRadius: 14,
          background: 'var(--bg-surface)',
          border: '1px solid var(--border)',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 24,
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono, textTransform: 'uppercase', letterSpacing: '0.08em' }}>
              Repository Intelligence
            </span>
            <span
              className="haru-memory-fact"
              style={{ background: 'var(--bg-card)', color: healthColor }}
            >
              {health > 60 ? 'Optimal' : health > 30 ? 'Moderate' : 'Needs Indexing'}
            </span>
          </div>

          <h2 style={{ fontSize: 'var(--font-3xl)', fontFamily: FONTS.sans, fontWeight: 400, color: 'var(--text-main)', margin: 0, letterSpacing: '-0.02em' }}>
            Workspace Memory & Coverage
          </h2>

          <p style={{ fontSize: 'var(--font-sm)', color: 'var(--text-muted)', fontFamily: FONTS.sans, margin: 0 }}>
            {liveFileCount.toLocaleString()} indexed files containing {overview.symbol_count.toLocaleString()} parsed code symbols and architectural entities.
            {isIndexing && (
              <span style={{ color: 'var(--accent)', fontFamily: FONTS.mono, fontSize: 'var(--font-xs)' }}> indexing…</span>
            )}
          </p>
        </div>

        {/* Progress Ring */}
        <div style={{ position: 'relative', width: 68, height: 68, flexShrink: 0, display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
          <svg width="68" height="68" viewBox="0 0 68 68" style={{ transform: 'rotate(-90deg)' }}>
            <circle cx="34" cy="34" r={radius} fill="transparent" stroke="var(--border)" strokeWidth="5" />
            <motion.circle
              cx="34"
              cy="34"
              r={radius}
              fill="transparent"
              stroke={healthColor}
              strokeWidth="5"
              strokeDasharray={circumference}
              initial={{ strokeDashoffset: circumference }}
              animate={{ strokeDashoffset }}
              transition={{ duration: 0.8, ease: 'easeOut' }}
              strokeLinecap="round"
            />
          </svg>
          <div style={{ position: 'absolute', inset: 0, display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
            <span style={{ fontSize: 'var(--font-sm)', fontFamily: FONTS.mono, fontWeight: 600, color: 'var(--text-main)' }}>
              {health}%
            </span>
          </div>
        </div>
      </motion.div>

      {/* ── Quick navigation ── */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        {[
          { tab: 'graph' as NavigateTab, icon: HierarchySquare01Icon, label: 'Knowledge Graph' },
          { tab: 'search' as NavigateTab, icon: Search01Icon, label: 'Search Memory' },
          { tab: 'knowledge' as NavigateTab, icon: Idea01Icon, label: 'Knowledge Facts' },
          { tab: 'plans' as NavigateTab, icon: Task01Icon, label: 'Plans' },
        ].map((a) => (
          <button
            key={a.tab}
            onClick={() => onNavigate?.(a.tab)}
            className="haru-memory-tool-btn"
            style={{
              height: 'var(--row-h)',
              padding: '0 var(--row-pad-x)',
              background: 'var(--bg-card)',
              color: 'var(--text-muted)',
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-xs)',
            }}
          >
            <span style={{ color: 'var(--accent)', display: 'flex' }}>
              <PhosphorIcon icon={a.icon} size={13} strokeWidth={1.6} />
            </span>
            {a.label}
            <PhosphorIcon icon={ArrowRight01Icon} size={10} strokeWidth={1.8} style={{ opacity: 0.45 }} />
          </button>
        ))}
      </div>

      {/* ── 3-Column Minimal Grid for Breakdown Metrics ── */}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
        <span style={{ fontSize: 'var(--font-2xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>
          Entity Metrics
        </span>

        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 12 }}>
          {STAT_ITEMS.map(({ key, icon: Icon, label, desc, color: _color }, idx) => {
            const value = key === 'file_count' ? liveFileCount : overview[key as keyof typeof overview] as number;
            return (
              <motion.div
                key={key}
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ delay: idx * 0.04 }}
                style={{
                  padding: '1.25rem',
                  borderRadius: 12,
                  background: 'var(--bg-card)',
                  border: '1px solid var(--border)',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 12,
                  transition: 'border-color 0.15s, background 0.15s',
                }}
                onMouseEnter={(e) => {
                  e.currentTarget.style.borderColor = 'var(--border-strong, var(--border))';
                  e.currentTarget.style.background = 'var(--bg-surface)';
                }}
                onMouseLeave={(e) => {
                  e.currentTarget.style.borderColor = 'var(--border)';
                  e.currentTarget.style.background = 'var(--bg-card)';
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                  <div
                    style={{
                      width: 32,
                      height: 32,
                      borderRadius: 8,
                      background: 'var(--bg-surface)',
                      border: '1px solid var(--border)',
                      color: 'var(--accent)',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'center',
                    }}
                  >
                    <PhosphorIcon icon={Icon} size={16} strokeWidth={1.5} />
                  </div>
                  {isIndexing && value === 0 && (key === 'file_count' || key === 'symbol_count') ? (
                    <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--text-muted)' }}>
                      indexing…
                    </span>
                  ) : (
                    <span style={{ fontSize: 'var(--font-2xl)', fontFamily: FONTS.mono, fontWeight: 500, color: 'var(--text-main)' }}>
                      {value.toLocaleString()}
                    </span>
                  )}
                </div>

                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  <span style={{ fontSize: 'var(--font-sm)', fontFamily: FONTS.sans, fontWeight: 500, color: 'var(--text-main)' }}>
                    {label}
                  </span>
                  <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, color: 'var(--text-muted)' }}>
                    {desc}
                  </span>
                </div>
              </motion.div>
            );
          })}
        </div>
      </div>

      {/* ── 2-Column Split: Memory Distribution & Recent Decisions ── */}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 16 }}>
        {/* Left: Memory Contribution Chart */}
        <motion.div
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ delay: 0.15 }}
          style={{
            padding: '1.25rem 1.5rem',
            borderRadius: 12,
            background: 'var(--bg-surface)',
            border: '1px solid var(--border)',
            display: 'flex',
            flexDirection: 'column',
            gap: 16,
          }}
        >
          <span style={{ fontSize: 'var(--font-2xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>
            Memory Composition
          </span>

          <div style={{ display: 'flex', alignItems: 'center', gap: 24 }}>
            <div style={{ position: 'relative', width: 110, height: 110, flexShrink: 0 }}>
              <svg width="110" height="110" viewBox="0 0 120 120" style={{ transform: 'rotate(-90deg)' }}>
                <circle cx="60" cy="60" r="43" fill="none" stroke="var(--border)" strokeWidth="14" />
                {contribution.filter(item => item.value > 0).map(item => {
                  const pct = item.value / contributionTotal;
                  const dash = `${pct * 270} ${270 - pct * 270}`;
                  const offset = -pieOffset * 270;
                  pieOffset += pct;
                  return <circle key={item.key} cx="60" cy="60" r="43" fill="none" stroke={item.color} strokeWidth="14" strokeDasharray={dash} strokeDashoffset={offset} strokeLinecap="butt" />;
                })}
              </svg>
              <div style={{ position: 'absolute', inset: 0, display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center' }}>
                <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-md)', color: 'var(--text-main)', fontWeight: 600 }}>
                  {contributionTotal.toLocaleString()}
                </span>
                <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', textTransform: 'uppercase' }}>
                  entities
                </span>
              </div>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, flex: 1 }}>
              {contribution.filter(item => item.value > 0).sort((a, b) => b.value - a.value).slice(0, 4).map(item => {
                const percent = Math.round(item.value / contributionTotal * 100);
                return (
                  <div key={item.key} style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                      <span style={{ width: 6, height: 6, borderRadius: 99, background: item.color }} />
                      <span style={{ fontSize: 'var(--font-xs)', fontFamily: FONTS.sans, color: 'var(--text-main)' }}>{item.label}</span>
                    </div>
                    <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--text-muted)' }}>{percent}%</span>
                  </div>
                );
              })}
            </div>
          </div>
        </motion.div>

        {/* Right: Recent Decisions */}
        <motion.div
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ delay: 0.2 }}
          style={{
            padding: '1.25rem 1.5rem',
            borderRadius: 12,
            background: 'var(--bg-surface)',
            border: '1px solid var(--border)',
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
          }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span style={{ fontSize: 'var(--font-2xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>
              Architecture Decisions
            </span>
            <button
              onClick={() => onNavigate?.('knowledge')}
              style={{
                background: 'none', border: 'none', color: 'var(--accent)',
                fontSize: 'var(--font-2xs)', cursor: 'pointer', fontFamily: FONTS.sans,
                display: 'flex', alignItems: 'center', gap: 4,
              }}
            >
              <span>View all</span>
              <PhosphorIcon icon={ArrowRight01Icon} size={11} strokeWidth={2} />
            </button>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            {overview.recent_decisions.length > 0 ? (
              overview.recent_decisions.slice(0, 3).map((d) => (
                <div
                  key={d.id}
                  style={{
                    padding: '10px 12px',
                    borderRadius: 8,
                    background: 'var(--bg-card)',
                    border: '1px solid var(--border)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 3,
                  }}
                >
                  <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', fontFamily: FONTS.sans, fontWeight: 500 }}>
                    {d.decision}
                  </span>
                  <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>
                    {d.reason}
                  </span>
                </div>
              ))
            ) : (
              <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: FONTS.sans, padding: '1rem 0' }}>
                No technical decisions recorded yet.
              </div>
            )}
          </div>
        </motion.div>
      </div>
    </div>
  );
}
