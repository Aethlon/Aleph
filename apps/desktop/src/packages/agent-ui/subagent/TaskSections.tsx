import { useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  CaretUpIcon as ArrowUp01Icon,
  CaretDownIcon as ArrowDown01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { harnessProjectThread, type HarnessTaskSection } from '../../../lib/api/harness';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import { FONTS } from '../../../components/agentic/constants';
import { Loader } from '../../../packages/motion';

function formatRelative(ms: number): string {
  const mins = Math.floor((Date.now() - ms) / 60000);
  if (mins < 1) return 'just now';
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  const d = new Date(ms);
  const opts: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' };
  if (d.getFullYear() !== new Date().getFullYear()) opts.year = 'numeric';
  return new Intl.DateTimeFormat(undefined, opts).format(d);
}

function statusColor(status: string): string {
  if (status === 'done' || status === 'completed') return 'var(--success)';
  if (status === 'running' || status === 'pending') return 'var(--accent)';
  if (status === 'error' || status === 'failed') return 'var(--error)';
  // A stopped task is not a failed one; it stays neutral.
  return 'var(--text-dim)';
}

function StatusIcon({ status }: { status: string }) {
  if (status === 'done' || status === 'completed') {
    return <PhosphorIcon icon={CheckmarkCircle02Icon} size={13} strokeWidth={2} color="var(--success)" />;
  }
  if (status === 'running') {
    return <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />;
  }
  if (status === 'error' || status === 'failed') {
    return <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.75} color="var(--error)" />;
  }
  return <span style={{ width: 7, height: 7, borderRadius: 'var(--radius-circle)', background: statusColor(status) }} />;
}

function TaskCard({ section, defaultOpen = false }: { section: HarnessTaskSection; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  const goal = section.goal || section.messages.find((m) => m.role === 'user')?.content || 'Untitled task';
  const truncated = goal.length > 60 ? `${goal.slice(0, 60)}…` : goal;
  const summary = section.summary && section.summary.trim().length > 0 ? section.summary.trim() : null;

  return (
    <div style={{ border: '1px solid var(--border)', borderRadius: 'var(--radius-card)', background: 'var(--bg-panel)', overflow: 'hidden', transition: 'border-color 0.15s' }}>
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        style={{
          width: '100%',
          display: 'flex',
          alignItems: 'center',
          gap: 10,
          padding: '9px 12px',
          background: 'transparent',
          border: 'none',
          cursor: 'pointer',
          textAlign: 'left',
        }}
      >
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', flexShrink: 0 }}>
          Task {section.task_seq}
        </span>
        <span style={{ display: 'flex', flexShrink: 0 }}>
          <StatusIcon status={section.status} />
        </span>
        <span style={{ flex: 1, minWidth: 0, fontSize: 'var(--font-xs)', color: 'var(--text-muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {truncated}
        </span>
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', flexShrink: 0, whiteSpace: 'nowrap' }}>
          {section.turns_used} turns · {section.files_changed.length} files · {formatRelative(section.started_at_ms)}
        </span>
        <span style={{ display: 'flex', flexShrink: 0, color: 'var(--text-faint)' }}>
          <PhosphorIcon icon={open ? ArrowUp01Icon : ArrowDown01Icon} size={12} strokeWidth={1.75} color="currentColor" />
        </span>
      </button>

      {summary && (
        <div style={{ padding: '0 12px 6px', display: 'flex', gap: 6, alignItems: 'flex-start' }}>
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45, display: '-webkit-box', WebkitLineClamp: 2, WebkitBoxOrient: 'vertical', overflow: 'hidden' }}>
            {summary}
          </span>
        </div>
      )}

      {section.continuity_summary && (
        <div style={{ padding: '0 12px 8px', display: 'flex', alignItems: 'center', gap: 6 }}>
          <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--accent)', flexShrink: 0 }}>?</span>
          <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
            {section.continuity_summary}
          </span>
        </div>
      )}

      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: 'auto', opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.18 }}
            style={{ overflow: 'hidden' }}
          >
            <div
              style={{
                borderTop: '1px solid var(--border)',
                maxHeight: 300,
                overflowY: 'auto',
                padding: '10px 12px',
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              {section.files_changed.length > 0 && (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
                  {section.files_changed.map((f) => (
                    <span
                      key={`${f.path}-${f.action}`}
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: 4,
                        padding: '1px 7px',
                        borderRadius: 'var(--radius-sm)',
                        fontFamily: FONTS.mono,
                        fontSize: 'var(--font-3xs)',
                        color: 'var(--success)',
                        background: 'color-mix(in srgb, var(--success) 8%, transparent)',
                        border: '1px solid color-mix(in srgb, var(--success) 22%, transparent)',
                        maxWidth: 220,
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      {f.path}
                      <span style={{ opacity: 0.7, fontWeight: 600 }}>{f.action === 'modified' ? '·' : f.action}</span>
                    </span>
                  ))}
                </div>
              )}
              {section.messages.length === 0 && (
                <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>No transcript recorded.</span>
              )}
              {section.messages.map((m) => (
                <div key={m.seq} style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                  <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', letterSpacing: '0.1em', textTransform: 'uppercase', color: 'var(--text-faint)' }}>
                    {m.role}
                  </span>
                  <span
                    style={{
                      fontSize: 'var(--font-xs)',
                      lineHeight: 1.5,
                      whiteSpace: 'pre-wrap',
                      wordBreak: 'break-word',
                      color: m.role === 'user' ? 'var(--text-main)' : 'var(--text-muted)',
                      fontWeight: m.role === 'user' ? 500 : 400,
                    }}
                  >
                    {m.content}
                  </span>
                </div>
              ))}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export default function TaskSections({ hideEmpty = false }: { hideEmpty?: boolean } = {}) {
  const currentDir = useStore((s) => s.currentDir);
  const harnessSessionId = useStore((s) => s.harnessSessionId);
  const [sections, setSections] = useState<HarnessTaskSection[]>([]);
  const [loading, setLoading] = useState(false);
  const [autoOpenSeq, setAutoOpenSeq] = useState<number | null>(null);

  const refresh = useCallback(async () => {
    const dir = useStore.getState().currentDir;
    if (!dir) return;
    setLoading(true);
    try {
      const res = await harnessProjectThread(dir);
      setSections(res || []);
      window.dispatchEvent(new CustomEvent('haru:task-refresh', { detail: { count: res?.length || 0 } }));
    } catch {
      setSections([]);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [currentDir, refresh]);

  useEffect(() => {
    const onStarted = () => { void refresh(); };
    const onVisibility = () => { if (document.visibilityState === 'visible') void refresh(); };
    const onFocus = () => { void refresh(); };
    const unsubDone = globalEventBus.on('agent-stream:task_done', () => {
      const latest = sections[sections.length - 1];
      if (latest) setAutoOpenSeq(latest.task_seq);
      void refresh();
    });
    window.addEventListener('haru:task-started', onStarted);
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('haru:task-started', onStarted);
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('focus', onFocus);
      unsubDone();
    };
  }, [refresh, sections]);

  const past = useMemo(
    () => sections.filter((s) => s.session_id !== harnessSessionId).sort((a, b) => a.task_seq - b.task_seq),
    [sections, harnessSessionId],
  );

  if (loading && past.length === 0) {
    return (
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <div style={{ height: 34, borderRadius: 'var(--radius-card)', border: '1px solid var(--border)', background: 'var(--bg-panel)', opacity: 0.5 }} />
      </div>
    );
  }

  if (sections.length === 0) {
    if (hideEmpty) return null;
    return (
      <div style={{ marginBottom: 8, display: 'flex', alignItems: 'center', gap: 6 }}>
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
          No tasks yet — every message starts a fresh task with clean context.
        </span>
      </div>
    );
  }

  if (past.length === 0) return null;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 6 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '2px 2px 0' }}>
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', letterSpacing: '0.12em', textTransform: 'uppercase', color: 'var(--text-dim)' }}>
          Past tasks
        </span>
        <span style={{ flex: 1, height: 1, background: 'var(--border)' }} />
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
          {past.length}
        </span>
      </div>
      {past.map((s) => (
        <TaskCard key={s.session_id} section={s} defaultOpen={s.task_seq === autoOpenSeq} />
      ))}
    </div>
  );
}
