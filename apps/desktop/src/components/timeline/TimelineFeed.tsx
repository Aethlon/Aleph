import * as React from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  BrainIcon as Brain01Icon,
  FileIcon as File01Icon,
  WrenchIcon as Wrench01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  WarningCircleIcon as AlertCircleIcon,
  LightbulbIcon as IdeaIcon,
  DatabaseIcon as Database01Icon,
  UsersThreeIcon as UserGroupIcon,
  ListChecksIcon as CheckListIcon,
  DotsThreeIcon as MoreHorizontalIcon,
  MagnifyingGlassIcon as Search01Icon,
  PencilSimpleIcon as PencilEdit01Icon,
  TerminalIcon,
  ArrowSquareOutIcon as ExternalLinkIcon,
} from '@phosphor-icons/react';
import type { LiveEvent } from './useTimelineFeed';

export interface TimelineFeedProps {
  events: LiveEvent[];
  streaming: boolean;
  compact?: boolean;
  collapsed?: boolean;
}

type RowStatus = 'running' | 'done' | 'error' | 'pending';

interface FeedRow {
  id: string;
  ts: number;
  kind: 'tool' | 'file' | 'phase' | 'reasoning' | 'text' | 'status' | 'step' | 'memory' | 'subagent';
  label?: string;
  status?: RowStatus;
  path?: string;
  action?: string;
  stage?: string;
  text?: string;
  message?: string;
}

function friendlyName(name: string): string {
  const stripped = String(name || '').replace(/^(?:agent|haru)_/i, '');
  const words = stripped.split(/[_\s.]+/).filter(Boolean).map((w) => w.charAt(0).toUpperCase() + w.slice(1));
  return (words.length ? words.join(' ') : stripped) || 'tool';
}

function buildRows(events: LiveEvent[]): FeedRow[] {
  const rows: FeedRow[] = [];
  const toolIndex = new Map<string, number>();

  for (const ev of events) {
    const raw = ev.payload;
    const p: Record<string, unknown> =
      raw !== null && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
    switch (ev.topic) {
      case 'agent-stream:tool_call_start': {
        const id = String(p.id ?? '');
        toolIndex.set(id, rows.length);
        rows.push({
          id: `tool-${id}`,
          ts: ev.ts,
          kind: 'tool',
          label: friendlyName(String(p.name || '')),
          status: 'running',
        });
        break;
      }
      case 'agent-stream:tool_call_end': {
        const id = String(p.id ?? '');
        const idx = toolIndex.get(id);
        const failed = String(p.output ?? '').startsWith('Error');
        if (idx !== undefined && rows[idx]) {
          rows[idx].status = failed ? 'error' : 'done';
        } else {
          rows.push({
            id: `tool-end-${id}`,
            ts: ev.ts,
            kind: 'tool',
            label: friendlyName(String(p.name || '')),
            status: failed ? 'error' : 'done',
          });
        }
        break;
      }
      case 'agent-stream:file_changed': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'file',
          path: String(p.path ?? ''),
          action: String(p.action ?? 'modified'),
        });
        break;
      }
      case 'agent-stream:phase_entered': {
        rows.push({ id: ev.id, ts: ev.ts, kind: 'phase', stage: String(p.stage ?? '') });
        break;
      }
      case 'agent-stream:reasoning_delta': {
        const text = String(p.content ?? '');
        const last = rows[rows.length - 1];
        if (last && last.kind === 'reasoning') {
          last.text = (last.text ?? '') + text;
        } else {
          rows.push({ id: ev.id, ts: ev.ts, kind: 'reasoning', text });
        }
        break;
      }
      case 'agent-stream:text_delta': {
        const last = rows[rows.length - 1];
        if (last && last.kind === 'text') {
          last.ts = ev.ts;
        } else {
          rows.push({ id: ev.id, ts: ev.ts, kind: 'text' });
        }
        break;
      }
      case 'agent-stream:finish': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'status',
          status: 'done',
          message: String(p.summary ?? p.explanation ?? 'Done'),
        });
        break;
      }
      case 'agent-stream:error': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'status',
          status: 'error',
          message: String(p.message ?? 'Error'),
        });
        break;
      }
      case 'agent-stream:intent': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'status',
          status: 'pending',
          message: String(p.label ?? p.intent ?? p.description ?? 'Intent'),
        });
        break;
      }
      case 'agent-stream:plan_pending': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'status',
          status: 'pending',
          message: 'Plan ready for approval',
        });
        break;
      }
      case 'agent-stream:step_finish': {
        const st = String(p.status ?? 'done');
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'step',
          status: st === 'failed' ? 'error' : st === 'done' ? 'done' : 'running',
          label: String(p.label ?? 'Step'),
        });
        break;
      }
      case 'agent-stream:memory_updated': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'memory',
          message: String(p.summary ?? `[${p.scope ?? '?'}] ${p.kind ?? 'memory'}`),
        });
        break;
      }
      case 'agent-stream:subagent_progress':
      case 'agent-stream:sub_agent_progress': {
        const st = String(p.status ?? 'running');
        const step = String(p.step ?? '');
        const tool = String(p.tool ?? '');
        const turns = String(p.turns ?? '');
        const task = String(p.task ?? '').slice(0, 48);
        const label =
          step === 'tool'
            ? `sub-agent → ${tool}`
            : step === 'done'
            ? `sub-agent done${turns ? ` (${turns} turns)` : ''}`
            : step === 'started'
            ? `sub-agent started${task ? `: ${task}` : ''}`
            : `sub-agent ${step || 'working…'}`;
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'subagent',
          status: st === 'failed' ? 'error' : st === 'completed' || step === 'done' ? 'done' : 'running',
          message: label,
        });
        break;
      }
      case 'agent-stream:task_done': {
        rows.push({
          id: ev.id,
          ts: ev.ts,
          kind: 'status',
          status: 'done',
          message: 'Task complete',
        });
        break;
      }
      default: {
        rows.push({ id: ev.id, ts: ev.ts, kind: 'text' });
        break;
      }
    }
  }
  return rows;
}

// Phase chips are a categorical data palette, not chrome: six distinct hues
// read as six ordered stages, so they stay literal rather than collapsing onto
// --accent. Only the alpha tints are derived from the phase colour.
const PHASE_META: Record<string, { color: string; tint: string; glow: string }> = {
  understand: { color: 'var(--accent)', tint: 'color-mix(in srgb, var(--accent) 10%, transparent)', glow: 'color-mix(in srgb, var(--accent) 25%, transparent)' },
  explore: { color: 'var(--info)', tint: 'color-mix(in srgb, var(--info) 10%, transparent)', glow: 'color-mix(in srgb, var(--info) 25%, transparent)' },
  plan: { color: 'var(--warning)', tint: 'color-mix(in srgb, var(--warning) 10%, transparent)', glow: 'color-mix(in srgb, var(--warning) 25%, transparent)' },
  build: { color: 'var(--success)', tint: 'color-mix(in srgb, var(--success) 10%, transparent)', glow: 'color-mix(in srgb, var(--success) 25%, transparent)' },
  verify: { color: 'var(--success)', tint: 'color-mix(in srgb, var(--success) 10%, transparent)', glow: 'color-mix(in srgb, var(--success) 25%, transparent)' },
  reflect: { color: 'var(--accent)', tint: 'color-mix(in srgb, var(--accent) 10%, transparent)', glow: 'color-mix(in srgb, var(--accent) 25%, transparent)' },
};

function phaseMeta(stage: string): { color: string; tint: string; glow: string } {
  return PHASE_META[String(stage || '').toLowerCase()] ?? PHASE_META.understand;
}

function toolMeta(name: string): { icon: React.ReactNode; color: string } {
  const n = String(name || '').toLowerCase();
  if (n.includes('read') || n.includes('view') || n.includes('search') || n.includes('grep') || n.includes('list') || n.includes('find')) return { icon: <PhosphorIcon icon={Search01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  if (n.includes('write') || n.includes('edit') || n.includes('patch') || n.includes('replace')) return { icon: <PhosphorIcon icon={PencilEdit01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' };
  if (n.includes('memory') || n.includes('knowledge') || n.includes('graph')) return { icon: <PhosphorIcon icon={Database01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (n.includes('git') || n.includes('run') || n.includes('command') || n.includes('terminal')) return { icon: <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--error)' };
  if (n.includes('plan') || n.includes('stage') || n.includes('spawn') || n.includes('sub')) return { icon: <PhosphorIcon icon={CheckListIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (n.includes('web') || n.includes('url') || n.includes('fetch')) return { icon: <PhosphorIcon icon={ExternalLinkIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  return { icon: <PhosphorIcon icon={Wrench01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--text-dim)' };
}

function LiveDot({ color }: { color: string }) {
  return (
    <motion.span
      animate={{ opacity: [0.35, 1, 0.35] }}
      transition={{ duration: 1.2, repeat: Infinity, ease: 'easeInOut' }}
      style={{ width: 6, height: 6, borderRadius: '50%', background: color, boxShadow: `0 0 8px ${color}`, flexShrink: 0, display: 'inline-block' }}
    />
  );
}

function FeedRowItem({ row, index, compact, reasoningText, reasoningLive }: {
  row: FeedRow;
  index: number;
  compact: boolean;
  reasoningText: string;
  reasoningLive: boolean;
}) {
  const font = compact ? 'var(--font-3xs)' : 'var(--font-2xs)';
  let icon: React.ReactNode = null;
  let iconColor = 'var(--text-faint)';
  let body: React.ReactNode = null;

  switch (row.kind) {
    case 'tool': {
      const meta = toolMeta(row.label || '');
      const running = row.status === 'running';
      const failed = row.status === 'error';
      icon = meta.icon;
      iconColor = meta.color;
      body = (
        <>
          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flex: 1, minWidth: 0, fontSize: font, color: failed ? 'var(--error)' : 'var(--text-dim)', fontWeight: 300 }}>
            {row.label}
          </span>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
            {running ? <LiveDot color="var(--accent)" /> : <span style={{ width: 5, height: 5, borderRadius: '50%', background: failed ? 'var(--error)' : 'var(--success)', flexShrink: 0 }} />}
            <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: running ? 'var(--accent)' : failed ? 'var(--error)' : 'var(--success)' }}>
              {running ? 'running…' : failed ? 'failed' : 'done'}
            </span>
          </span>
        </>
      );
      break;
    }
    case 'file': {
      icon = <PhosphorIcon icon={File01Icon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--success)';
      body = (
        <>
          <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontSize: font, color: 'var(--text-dim)', fontFamily: 'var(--font-mono, monospace)', fontWeight: 300 }}>
            {row.path}
          </span>
          <span style={{ flexShrink: 0, fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--success)', background: 'color-mix(in srgb, var(--success) 8%, transparent)', border: '1px solid color-mix(in srgb, var(--success) 18%, transparent)', borderRadius: 3, padding: '0 5px', lineHeight: 1.6 }}>
            {row.action}
          </span>
        </>
      );
      break;
    }
    case 'phase': {
      const meta = phaseMeta(row.stage || '');
      icon = <PhosphorIcon icon={IdeaIcon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = meta.color;
      body = (
        <motion.span
          initial={{ opacity: 0, scale: 0.95 }}
          animate={{ opacity: 1, scale: 1 }}
          transition={{ duration: 0.25, ease: 'easeOut' }}
          style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: font, color: meta.color, background: meta.tint, border: `1px solid ${meta.glow}`, borderRadius: 999, padding: '1px 9px', fontFamily: 'var(--font-mono, monospace)', letterSpacing: '0.08em', textTransform: 'uppercase', boxShadow: `0 0 10px ${meta.glow}` }}
        >
          phase · {row.stage}
        </motion.span>
      );
      break;
    }
    case 'reasoning': {
      icon = <PhosphorIcon icon={Brain01Icon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--accent)';
      body = (
        <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', display: '-webkit-box', WebkitLineClamp: 2, WebkitBoxOrient: 'vertical', fontSize: font, color: 'var(--text-dim)', fontStyle: reasoningLive ? 'italic' : 'normal', fontWeight: 300, lineHeight: 1.45, wordBreak: 'break-word' }}>
          {reasoningText || (reasoningLive ? 'thinking…' : '')}
        </span>
      );
      break;
    }
    case 'text': {
      icon = <PhosphorIcon icon={MoreHorizontalIcon} size={13} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--text-faint)';
      body = <span style={{ flex: 1, fontSize: font, color: 'var(--text-faint)', fontStyle: 'italic', fontWeight: 300 }}>composing…</span>;
      break;
    }
    case 'status': {
      const pending = row.status === 'pending';
      const failed = row.status === 'error';
      const tint = failed
        ? 'color-mix(in srgb, var(--error) 10%, transparent)'
        : pending
          ? 'color-mix(in srgb, var(--warning) 10%, transparent)'
          : 'color-mix(in srgb, var(--success) 8%, transparent)';
      const border = failed
        ? 'color-mix(in srgb, var(--error) 25%, transparent)'
        : pending
          ? 'color-mix(in srgb, var(--warning) 28%, transparent)'
          : 'color-mix(in srgb, var(--success) 20%, transparent)';
      const color = failed ? 'var(--error)' : pending ? 'var(--warning)' : 'var(--success)';
      icon = failed
        ? <PhosphorIcon icon={AlertCircleIcon} size={11} strokeWidth={1.5} color="currentColor" />
        : pending
          ? <PhosphorIcon icon={IdeaIcon} size={11} strokeWidth={1.5} color="currentColor" />
          : <PhosphorIcon icon={CheckmarkCircle02Icon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = color;
      body = (
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flex: 1, minWidth: 0, fontSize: font, color: 'var(--text-muted)', fontWeight: 400, borderRadius: 6, background: tint, border: `1px solid ${border}`, padding: '3px 8px' }}>
          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{row.message}</span>
        </span>
      );
      break;
    }
    case 'step': {
      icon = <PhosphorIcon icon={CheckListIcon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--accent)';
      body = (
        <>
          <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontSize: font, color: 'var(--text-dim)', fontWeight: 300 }}>{row.label}</span>
          <span style={{ flexShrink: 0, fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: row.status === 'error' ? 'var(--error)' : row.status === 'done' ? 'var(--success)' : 'var(--accent)' }}>
            {row.status === 'error' ? 'failed' : row.status === 'done' ? 'done' : 'running…'}
          </span>
        </>
      );
      break;
    }
    case 'memory': {
      icon = <PhosphorIcon icon={Database01Icon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--accent)';
      body = <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontSize: font, color: 'var(--text-dim)', fontWeight: 300 }}>{row.message}</span>;
      break;
    }
    case 'subagent': {
      icon = <PhosphorIcon icon={UserGroupIcon} size={11} strokeWidth={1.5} color="currentColor" />;
      iconColor = 'var(--info)';
      body = <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontSize: font, color: 'var(--text-dim)', fontWeight: 300 }}>{row.message}</span>;
      break;
    }
  }

  return (
    <motion.div
      layout
      initial={{ opacity: 0, y: 8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      transition={{ duration: 0.18, delay: Math.min(index * 0.02, 0.15), ease: 'easeOut' }}
      className="timeline-feed-row"
      style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0 }}
    >
      <span style={{ display: 'inline-flex', flexShrink: 0, color: iconColor }}>{icon}</span>
      <span style={{ display: 'flex', alignItems: 'center', gap: 6, flex: 1, minWidth: 0 }}>{body}</span>
    </motion.div>
  );
}

const MAX_FEED_ROWS = 200;

export function TimelineFeed({ events, streaming, compact = false, collapsed = true }: TimelineFeedProps) {
  const [open, setOpen] = React.useState(!collapsed);
  const listRef = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => {
    setOpen(!collapsed);
  }, [collapsed]);

  const rows = React.useMemo(() => {
    const built = buildRows(events);
    return built.length > MAX_FEED_ROWS ? built.slice(built.length - MAX_FEED_ROWS) : built;
  }, [events]);

  const lastReasoningIdx = React.useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      if (rows[i].kind === 'reasoning') return i;
    }
    return -1;
  }, [rows]);

  const latestReasoning = React.useMemo(
    () => (lastReasoningIdx >= 0 ? rows[lastReasoningIdx].text ?? '' : ''),
    [rows, lastReasoningIdx],
  );

  const accRef = React.useRef('');
  const [liveReasoning, setLiveReasoning] = React.useState('');

  React.useEffect(() => {
    accRef.current = latestReasoning;
  }, [latestReasoning]);

  React.useEffect(() => {
    if (!streaming) {
      setLiveReasoning(accRef.current);
      return;
    }
    setLiveReasoning(accRef.current);
    const t = window.setInterval(() => {
      setLiveReasoning(accRef.current);
    }, 250);
    return () => window.clearInterval(t);
  }, [streaming]);

  const reasoningIsTail = lastReasoningIdx === rows.length - 1;
  React.useEffect(() => {
    if (streaming && !reasoningIsTail) setLiveReasoning(accRef.current);
  }, [streaming, reasoningIsTail]);

  React.useEffect(() => {
    const el = listRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [rows.length, open]);

  const burst = React.useMemo(() => {
    const now = Date.now();
    let n = 0;
    for (const ev of events) {
      if (now - ev.ts <= 500) n++;
    }
    return n > 4 ? n : 0;
  }, [events]);

  return (
    <div className="timeline-feed" style={{ border: '1px solid var(--border)', borderRadius: 10, background: 'var(--bg-panel)', overflow: 'hidden' }}>
      <button
        onClick={() => setOpen(v => !v)}
        style={{
          display: 'flex', alignItems: 'center', gap: 8, width: '100%',
          padding: compact ? '5px 10px' : '7px 12px', background: 'transparent',
          border: 'none', cursor: 'pointer', textAlign: 'left', fontFamily: 'inherit',
        }}
      >
        {streaming ? <LiveDot color="var(--accent)" /> : <span style={{ width: 6, height: 6, borderRadius: '50%', background: 'var(--text-faint)', flexShrink: 0 }} />}
        <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', letterSpacing: '0.08em', textTransform: 'uppercase', color: 'var(--text-muted)' }}>
          {streaming ? 'live activity' : 'activity'}
        </span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-mono, monospace)' }}>{rows.length}</span>
        <span style={{ flex: 1 }} />
        {burst > 0 && (
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--warning)', background: 'color-mix(in srgb, var(--warning) 12%, transparent)', border: '1px solid color-mix(in srgb, var(--warning) 25%, transparent)', borderRadius: 4, padding: '0 5px', lineHeight: 1.6, flexShrink: 0 }}>
            +{burst}
          </span>
        )}
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)', transform: open ? 'rotate(180deg)' : 'none', transition: 'transform 0.16s', flexShrink: 0 }}>
          <PhosphorIcon icon={ArrowDown01Icon} size={11} strokeWidth={1.75} color="currentColor" />
        </span>
      </button>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            key="timeline-feed-list"
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: 'auto', opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ overflow: 'hidden' }}
          >
            <div
              ref={listRef}
              className="timeline-feed-list"
              style={{
                borderTop: '1px solid var(--border)', maxHeight: 260, overflowY: 'auto',
                padding: compact ? '4px 8px 8px' : '6px 10px 10px',
                display: 'flex', flexDirection: 'column', gap: 3,
              }}
            >
              {rows.length === 0 && (
                <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', padding: '4px 2px' }}>
                  {streaming ? 'waiting for events…' : 'no events'}
                </div>
              )}
              {rows.map((row, idx) => (
                <FeedRowItem
                  key={row.id}
                  row={row}
                  index={idx}
                  compact={compact}
                  reasoningText={row.kind === 'reasoning' && idx === lastReasoningIdx && streaming ? liveReasoning : row.text ?? ''}
                  reasoningLive={row.kind === 'reasoning' && idx === lastReasoningIdx && streaming}
                />
              ))}
              {streaming && (
                <div style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '3px 2px 1px' }}>
                  <LiveDot color="var(--accent)" />
                  <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', letterSpacing: '0.08em', textTransform: 'uppercase', color: 'var(--text-faint)' }}>live</span>
                </div>
              )}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
