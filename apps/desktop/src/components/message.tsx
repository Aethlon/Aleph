import * as React from "react";
import { PhosphorIcon } from './PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
  CheckIcon as Tick01Icon,
  XIcon as Cancel01Icon,
  CopyIcon as Copy01Icon,
  FileIcon as File01Icon,
  ArrowSquareOutIcon as ExternalLinkIcon,
  BrainIcon as Brain01Icon,
  BookIcon as Book01Icon,
  PencilSimpleIcon as PencilEdit01Icon,
  TerminalIcon,
  MagnifyingGlassIcon as Search01Icon,
  DatabaseIcon as Database01Icon,
  FolderIcon as Folder01Icon,
  UsersThreeIcon as UserGroupIcon,
  WrenchIcon as Wrench01Icon,
  ThumbsUpIcon,
  ThumbsDownIcon,
  LightbulbIcon as IdeaIcon,
  ListChecksIcon as CheckListIcon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  SparkleIcon as SparklesIcon,
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import { invoke } from '../lib/transport';
import { CollapsibleReasoning } from "./reasoning";
import { motion, AnimatePresence } from "framer-motion";
import { ShimmerLine } from "./agentic/Shimmer";
import ErrorMessageCard from "./agentic/ErrorMessageCard";
import { useArtifactStore, findArtifact } from "../store/artifactStore";
import { useStore } from "../store";
import { useHaruStore } from "../store/haruStore";
import { useStreamStore } from "../store/streamStore";
import { StreamingText } from "./StreamingText";
import { TimelineFeed, useTimelineFeed } from "./timeline";
import { Markdown } from "./chat/render-markdown";
import { InlineDiff } from "./chat/InlineDiff";
import {
  diffBeforeAfter,
  diffPath,
  extractPatchBody,
  looksLikeDiff,
  parseUnifiedDiff,
  type ParsedDiff,
} from "./chat/diff";
import { copyText, COPY_FEEDBACK_MS, type CopyState } from "./chat/copy";
import {
  formatElapsed,
  friendlyToolName,
  isDiffTool,
  summarizeToolArgs,
  toolDisplayStatus,
  toolStatusColor,
  toolStatusLabel,
  type ToolDisplayStatus,
  type ToolLike,
} from "./chat/tool-summary";
import type { TextPart, ReasoningPart, ToolPart, FilePart } from '../lib/agent/stream/types';

interface ChatMessage {
  id: number;
  role: "user" | "assistant";
  content: string;
  command?: string;
  status?: string;
  timestamp: number;
  output?: string;
  exit_code?: number;
  activities?: string;
  parts?: import('../lib/agent/stream/types').MessagePart[];
}

interface MessageBubbleProps {
  msg: ChatMessage;
  isStreaming?: boolean;
  liveOutput?: string;
}

// ─── Feedback ─────────────────────────────────────────────────────────────────

const feedbackSelections = new Map<number, 'up' | 'down'>();

function truncate(s: string, max: number): string {
  return s.length > max ? s.slice(0, max) : s;
}

async function recordFeedback(msg: ChatMessage, up: boolean) {
  const dir = useStore.getState().currentDir || '.';
  const body = truncate(msg.content || '', up ? 800 : 500);
  try {
    await invoke('store_knowledge_fact', {
      dir,
      key: `feedback/${msg.id}/${up ? 'up' : 'down'}`,
      value: truncate(msg.content || '', 500),
      confidence: up ? 1.0 : 0.2,
      source: 'user_feedback',
      related_symbols: null,
    });
  } catch { /* best-effort */ }
  if (up) {
    try {
      await invoke('memory_shared_propose', {
        dir,
        scope: 'preference',
        title: 'User liked this Aleph response',
        body,
        tags: ['feedback'],
      });
    } catch { /* best-effort */ }
  }
}

// -- Markdown ---------------------------------------------------------------

/**
 * Assistant markdown is parsed into an AST by `chat/markdown-ast.ts` and
 * rendered by `chat/render-markdown.tsx`. Both are pure and unit tested.
 *
 * The previous inline regex parser in this file could not represent
 * structure, so it got whole classes of input wrong: nested and
 * unterminated fences, inline code containing backticks, links, tables,
 * blockquotes, and ordered/unordered list nesting. See
 * `components/chat/__tests__/markdown-ast.test.ts`.
 */

/** One tool/activity row, JSON-decoded from `msg.activities`; every field is
 *  optional because the producer only sets what the tool reported. */
interface Activity {
  id?: string;
  type?: string;
  label?: string;
  details?: string;
  status?: string;
  timestamp?: number;
}

function getActivityIcon(act: Activity): { icon: React.ReactNode; color: string } {
  const t = (act.type || '').toLowerCase();
  const l = (act.label || '').toLowerCase();
  if (t === 'files') return { icon: <PhosphorIcon icon={File01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' };
  if (t === 'thinking' || l.includes('think')) return { icon: <PhosphorIcon icon={Brain01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (t === 'command' || l.includes('run') || l.includes('execut') || l.includes('terminal')) return { icon: <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--error)' };
  if (l.includes('read') || l.includes('view') || l.includes('list') || l.includes('fetch') || l.includes('scan') || l.includes('check')) return { icon: <PhosphorIcon icon={Book01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  if (l.includes('writ') || l.includes('edit') || l.includes('modif') || l.includes('patch') || l.includes('apply')) return { icon: <PhosphorIcon icon={PencilEdit01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' };
  if (l.includes('search') || l.includes('grep') || l.includes('find')) return { icon: <PhosphorIcon icon={Search01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--warning)' };
  if (l.includes('memory') || l.includes('knowledge')) return { icon: <PhosphorIcon icon={Database01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (l.includes('folder') || l.includes('dir')) return { icon: <PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--warning)' };
  if (l.includes('delegat') || l.includes('sub-agent')) return { icon: <PhosphorIcon icon={UserGroupIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  return { icon: <PhosphorIcon icon={Wrench01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--text-dim)' };
}

function parseFileStats(act: Activity): { added: number; removed: number } | null {
  const details = act.details || '';
  const label = (act.label || '').toLowerCase();
  const isEdit = label.includes('writ') || label.includes('edit') || label.includes('patch') || label.includes('modif');
  if (!isEdit) return null;
  let added = 0, removed = 0;
  const am = details.match(/(\d+)\s*lines?\s*written/i) || details.match(/\+(\d+)/);
  const rm = details.match(/-(\d+)/);
  if (am) added = parseInt(am[1], 10);
  if (rm) removed = parseInt(rm[1], 10);
  if (added === 0 && removed === 0 && (details.includes('Replaced') || details.includes('Created') || details.includes('wrote'))) added = 1;
  return { added, removed };
}

function truncatePath(s: string, max = 56): string {
  if (s.length <= max) return s;
  const half = Math.floor(max / 2) - 2;
  return s.slice(0, half) + '…' + s.slice(-half);
}

function useElapsed(running: boolean, startedAt?: number): number {
  const mountRef = React.useRef<number | null>(null);
  const [elapsedMs, setElapsedMs] = React.useState(0);
  React.useEffect(() => {
    if (!running) {
      mountRef.current = null;
      setElapsedMs(0);
      return;
    }
    if (mountRef.current === null) mountRef.current = Date.now();
    const base = startedAt ?? mountRef.current;
    const update = () => setElapsedMs(Date.now() - base);
    update();
    const t = window.setInterval(update, 500);
    return () => window.clearInterval(t);
  }, [running, startedAt]);
  return elapsedMs;
}

// ─── Tool Card ────────────────────────────────────────────────────────────────

function ToolCard({ act, liveOutput }: { act: Activity; liveOutput?: string }) {
  const isDone = act.status === 'done';
  const isFailed = act.status === 'failed';
  const isRunning = act.status === 'running';
  const [expanded, setExpanded] = React.useState(isFailed);
  const [copyState, setCopyState] = React.useState<CopyState>('idle');
  const elapsed = useElapsed(isRunning, act.timestamp);

  React.useEffect(() => { if (isFailed) setExpanded(true); }, [isFailed]);

  const details = isRunning && liveOutput ? liveOutput : act.details;
  const label = truncatePath(act.label || '', 68);
  const { icon, color: iconColor } = getActivityIcon(act);
  const fileStats = parseFileStats(act);
  const cardDiff = React.useMemo(() => (details && looksLikeDiff(details) ? parseUnifiedDiff(details) : null), [details]);
  const showDiff = !!cardDiff && cardDiff.hunks.length > 0;

  const copyTimer = React.useRef<number | null>(null);
  React.useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);

  const handleCopy = React.useCallback((e: React.MouseEvent) => {
    e.stopPropagation();
    void copyText(details ?? '').then((ok) => {
      setCopyState(ok ? 'copied' : 'failed');
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState('idle'), COPY_FEEDBACK_MS);
    });
  }, [details]);

  return (
    <div>
      <div
        onClick={() => details && setExpanded(v => !v)}
        style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '2.5px 0', cursor: details ? 'pointer' : 'default', minWidth: 0 }}
      >
        {/* Status dot */}
        {isRunning ? (
          <motion.span
            animate={{ opacity: [0.3, 1, 0.3] }}
            transition={{ duration: 1.4, repeat: Infinity, ease: 'easeInOut' }}
            style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: 'var(--accent-purple)', boxShadow: '0 0 6px var(--accent-glow)' }}
          />
        ) : (
          <span style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: isDone ? 'var(--success)' : isFailed ? 'var(--error)' : 'var(--overlay-active)' }} />
        )}
        {isRunning && (
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--text-faint)', flexShrink: 0 }}>{formatElapsed(elapsed)}</span>
        )}
        {/* Icon */}
        <span style={{ color: iconColor, display: 'inline-flex', flexShrink: 0, opacity: isRunning ? 0.9 : isDone ? 0.5 : 0.35 }}>{icon}</span>
        {/* Label */}
        <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flex: 1, fontSize: 'var(--font-xs)', color: isRunning ? 'var(--text-muted)' : isFailed ? 'var(--error)' : 'var(--text-dim)', fontWeight: 300, letterSpacing: '0.005em' }}>
          {label}
        </span>
        {/* File stats */}
        {isDone && fileStats && (fileStats.added > 0 || fileStats.removed > 0) && (
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 3, flexShrink: 0, fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)' }}>
            {fileStats.added > 0 && <span style={{ color: 'var(--success)', fontWeight: 600 }}>+{fileStats.added}</span>}
            {fileStats.removed > 0 && <span style={{ color: 'var(--error)', fontWeight: 600 }}>-{fileStats.removed}</span>}
          </span>
        )}
        {details && (
          <span style={{ transform: expanded ? 'rotate(90deg)' : 'none', transition: 'transform 0.14s', display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }}>
            <PhosphorIcon icon={ArrowRight01Icon} size={9} strokeWidth={1.5} color="currentColor" />
          </span>
        )}
      </div>

      {/* Legacy activity cards whose payload is a patch render as a diff. */}
      {showDiff && !expanded && (
        <div style={{ paddingLeft: 13, marginTop: 3 }}>
          <InlineDiff diff={cardDiff as ParsedDiff} defaultCollapsed maxHeight={200} onOpenInGit={openDiffInGit} />
        </div>
      )}

      <AnimatePresence>
        {expanded && details && (
          <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }} transition={{ duration: 0.16, ease: [0.16,1,0.3,1] }} style={{ overflow: 'hidden' }}>
            <div style={{ paddingLeft: 13, paddingTop: 4, paddingBottom: 5, display: 'flex', flexDirection: 'column', gap: 6 }}>
              {showDiff && <InlineDiff diff={cardDiff as ParsedDiff} defaultCollapsed maxHeight={280} onOpenInGit={openDiffInGit} />}
              <OutputBlock output={details} failed={isFailed} copyState={copyState} onCopy={handleCopy} />
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

// ─── Tool Card List ──────────────────────────────────────────────────────────

function ToolCardList({ activities, liveOutput }: { activities: Activity[]; liveOutput?: string }) {
  const runningAct = activities.find(a => a.status === 'running');
  const doneCount  = activities.filter(a => a.status === 'done').length;
  const allDone    = activities.length > 0 && doneCount === activities.length;

  const changedFiles = React.useMemo(() => {
    const re = /^(?:Writing to|Patching|Editing)\s+(?:lines\s+\d+\s*[–-]\s*\d+\s+in\s+)?(.+)$/i;
    const map = new Map<string, { path: string; added: number; removed: number }>();
    for (const a of activities) {
      const m = String(a.label || '').match(re);
      if (!m || a.status === 'failed') continue;
      const path = m[1];
      const s = parseFileStats(a) ?? { added: 0, removed: 0 };
      const ex = map.get(path);
      if (ex) { ex.added += s.added; ex.removed += s.removed; }
      else map.set(path, { path, ...s });
    }
    return Array.from(map.values());
  }, [activities]);

  const totalStats = React.useMemo(() => {
    let added = 0, removed = 0;
    for (const a of activities) { const s = parseFileStats(a); if (s) { added += s.added; removed += s.removed; } }
    return { added, removed, files: changedFiles.length };
  }, [activities, changedFiles]);

  const viewChanges = React.useCallback((path: string) => {
    openDiffInGit(path);
  }, []);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 2, marginBottom: 16 }}>
      {/* Summary row */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 7, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', marginBottom: 3 }}>
        {runningAct ? (
          <motion.span
            animate={{ opacity: [0.3, 1, 0.3] }}
            transition={{ duration: 1.2, repeat: Infinity }}
            style={{ width: 5, height: 5, borderRadius: '50%', background: 'var(--accent-purple)', flexShrink: 0, boxShadow: '0 0 6px var(--accent-glow)' }}
          />
        ) : (
          <span style={{ width: 5, height: 5, borderRadius: '50%', background: allDone ? 'var(--success)' : 'var(--text-faint)', flexShrink: 0 }} />
        )}
        <span style={{ fontWeight: 300 }}>
          {runningAct ? 'Working…' : allDone ? `${doneCount} step${doneCount !== 1 ? 's' : ''} done` : `${doneCount}/${activities.length}`}
        </span>
        {allDone && totalStats.files > 0 && (
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, marginLeft: 'auto', fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)' }}>
            <span style={{ color: 'var(--text-faint)' }}>{totalStats.files} file{totalStats.files !== 1 ? 's' : ''}</span>
            {totalStats.added > 0 && <span style={{ color: 'var(--success)', fontWeight: 600 }}>+{totalStats.added}</span>}
            {totalStats.removed > 0 && <span style={{ color: 'var(--error)', fontWeight: 600 }}>-{totalStats.removed}</span>}
          </span>
        )}
      </div>

      {/* Changed file chips */}
      {changedFiles.length > 0 && !runningAct && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 5 }}>
          {changedFiles.map(({ path, added, removed }) => (
            <button
              key={path}
              onClick={() => { void viewChanges(path); }}
              title={path}
              style={{
                display: 'inline-flex', alignItems: 'center', gap: 4,
                padding: '2px 8px', borderRadius: 4,
                background: 'color-mix(in srgb, var(--success) 6%, transparent)', border: 'none',
                color: 'color-mix(in srgb, var(--success) 65%, transparent)', cursor: 'pointer',
                fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono, monospace)',
                transition: 'background 0.1s, color 0.1s',
              }}
              onMouseEnter={e => { e.currentTarget.style.background = 'color-mix(in srgb, var(--success) 11%, transparent)'; e.currentTarget.style.color = 'var(--success)'; }}
              onMouseLeave={e => { e.currentTarget.style.background = 'color-mix(in srgb, var(--success) 6%, transparent)'; e.currentTarget.style.color = 'color-mix(in srgb, var(--success) 65%, transparent)'; }}
            >
              <PhosphorIcon icon={File01Icon} size={9} strokeWidth={1.5} color="currentColor" />
              <span style={{ maxWidth: 160, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {truncatePath(path, 36)}
              </span>
              {(added > 0 || removed > 0) && <>
                {added > 0 && <span style={{ color: 'var(--success)', fontWeight: 700, fontSize: 'var(--font-3xs)' }}>+{added}</span>}
                {removed > 0 && <span style={{ color: 'var(--error)', fontWeight: 700, fontSize: 'var(--font-3xs)' }}>-{removed}</span>}
              </>}
              <PhosphorIcon icon={ExternalLinkIcon} size={8} strokeWidth={1.5} color="currentColor" style={{ opacity: 0.35 }} />
            </button>
          ))}
        </div>
      )}

      {/* Individual tool cards */}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 1.5 }}>
        {activities.map((act, idx) => (
          <motion.div
            key={act.id || idx}
            initial={{ opacity: 0, y: 2 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.12, delay: Math.min(idx * 0.007, 0.07) }}
          >
            <ToolCard act={act} liveOutput={liveOutput} />
          </motion.div>
        ))}
      </div>
    </div>
  );
}

// ─── Plan Card ───────────────────────────────────────────────────────────────

function PlanCard({ content, isStreaming, baseDir }: { content: string; isStreaming: boolean; baseDir?: string | null }) {
  const isPlan = /^##\s|^- \[[ x]\]/m.test(content);
  const { totalTasks, doneTasks, phaseCount } = React.useMemo(() => {
    const cr = /- \[([ x])\]/g;
    let total = 0, done = 0, m;
    while ((m = cr.exec(content)) !== null) { total++; if (m[1] === 'x') done++; }
    const phases = content.match(/^###\s+/gm);
    return { totalTasks: total, doneTasks: done, phaseCount: phases?.length || 0 };
  }, [content]);
  const pct = totalTasks > 0 ? Math.round((doneTasks / totalTasks) * 100) : 0;

  return (
    <div>
      {isPlan && (
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', paddingBottom: 10, marginBottom: 14, borderBottom: '1px solid var(--border)' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', letterSpacing: '0.1em', textTransform: 'uppercase', color: 'var(--accent-purple)', opacity: 0.8 }}>plan</span>
            {phaseCount > 0 && <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-mono)' }}>{phaseCount} phase{phaseCount !== 1 ? 's' : ''}</span>}
            {isStreaming && <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>composing…</span>}
          </div>
          {totalTasks > 0 && (
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              <span style={{ fontSize: 'var(--font-3xs)', color: doneTasks === totalTasks ? 'var(--success)' : 'var(--text-faint)', fontFamily: 'var(--font-mono)' }}>{doneTasks}/{totalTasks}</span>
              <div style={{ width: 48, height: 2, borderRadius: 2, background: 'var(--overlay-hover)', overflow: 'hidden' }}>
                <div style={{ width: `${pct}%`, height: '100%', borderRadius: 2, background: 'var(--accent-purple)', transition: 'width 0.3s ease' }} />
              </div>
            </div>
          )}
        </div>
      )}
      <div>
        <Markdown baseDir={baseDir}>{content}</Markdown>
        {isStreaming && <span style={{ display: 'inline-block', width: 2, height: 14, background: 'var(--accent-purple)', borderRadius: 1, marginLeft: 2, verticalAlign: 'text-bottom' }} />}
      </div>
    </div>
  );
}

// ─── Parts renderer ──────────────────────────────────────────────────────────

const STAGE_LABELS: Record<string, string> = {
  understand: 'understand',
  explore: 'explore',
  plan: 'plan',
  build: 'build',
  verify: 'verify',
  reflect: 'reflect',
};

const STAGE_META: Record<string, { icon: React.ReactNode; color: string }> = {
  understand: { icon: <PhosphorIcon icon={IdeaIcon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' },
  explore: { icon: <PhosphorIcon icon={Search01Icon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' },
  plan: { icon: <PhosphorIcon icon={CheckListIcon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--warning)' },
  build: { icon: <PhosphorIcon icon={Wrench01Icon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' },
  verify: { icon: <PhosphorIcon icon={CheckmarkCircle02Icon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' },
  reflect: { icon: <PhosphorIcon icon={SparklesIcon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' },
};

function toolIconFor(name: string): { icon: React.ReactNode; color: string } {
  const n = (name || '').toLowerCase();
  if (n.includes('read') || n.includes('view') || n.includes('batch')) return { icon: <PhosphorIcon icon={Book01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  if (n.includes('write') || n.includes('edit') || n.includes('patch') || n.includes('replace')) return { icon: <PhosphorIcon icon={PencilEdit01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--success)' };
  if (n.includes('grep') || n.includes('search') || n.includes('find')) return { icon: <PhosphorIcon icon={Search01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--warning)' };
  if (n.includes('list') || n.includes('dir')) return { icon: <PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--warning)' };
  if (n.includes('memory') || n.includes('knowledge') || n.includes('graph')) return { icon: <PhosphorIcon icon={Database01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (n.includes('git')) return { icon: <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--error)' };
  if (n.includes('run') || n.includes('command')) return { icon: <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--error)' };
  if (n.includes('web') || n.includes('url')) return { icon: <PhosphorIcon icon={ExternalLinkIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  if (n.includes('stage') || n.includes('plan')) return { icon: <PhosphorIcon icon={Brain01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  if (n.includes('sub') || n.includes('spawn')) return { icon: <PhosphorIcon icon={UserGroupIcon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--info)' };
  return { icon: <PhosphorIcon icon={Wrench01Icon} size={11} strokeWidth={1.5} color="currentColor" />, color: 'var(--text-dim)' };
}

function formatToolArgs(args: Record<string, unknown>): string {
  try {
    return JSON.stringify(args, null, 2);
  } catch {
    return String(args);
  }
}

/**
 * Wall-clock timing for a tool part.
 *
 * `ToolPart` carries no timestamps, so the first render records the start and
 * the first render after the call leaves `running` records the end. The part
 * object is mutated in place by `SessionProcessor`, so its identity is stable
 * across the whole call. A part replayed from persisted history has no first
 * render to observe, so its duration is honestly reported as unknown rather
 * than fabricated.
 */
interface ToolTiming { started: number; ended: number | null }
const toolTimings = new WeakMap<object, ToolTiming>();

function useToolTiming(part: ToolPart, isRunning: boolean): number | null {
  const [duration, setDuration] = React.useState<number | null>(null);
  React.useEffect(() => {
    let t = toolTimings.get(part);
    if (!t) {
      t = { started: Date.now(), ended: null };
      toolTimings.set(part, t);
    }
    if (isRunning) {
      t.ended = null;
      setDuration(null);
      return;
    }
    if (t.ended === null) t.ended = Date.now();
    setDuration(Math.max(0, t.ended - t.started));
  }, [part, isRunning]);
  return duration;
}

/**
 * The diff a tool call produced, if it produced one.
 *
 * 1. A tool whose output is itself a patch (`git_diff`, `git apply --check`,
 *    any shell call that piped a diff) parses directly.
 * 2. An edit-style call carries `old_string`/`new_string` in its arguments, so
 *    the two revisions can be diffed without touching the working tree.
 *
 * `apply_patch` results that only echo the new file content have no "before"
 * to compare against; those stay a plain code block rather than showing a
 * whole-file rewrite as if it were all new.
 *
 * Takes the fields rather than the part: `SessionProcessor` mutates the part
 * in place, so keying a memo on the object identity would freeze whatever was
 * computed while the call was still running.
 */
function toolDiff(
  name: string,
  args: Record<string, unknown> | undefined,
  output: string | undefined,
): ParsedDiff | null {
  const a = (args ?? {}) as Record<string, unknown>;
  const path = typeof a.path === 'string' ? a.path : typeof a.file_path === 'string' ? a.file_path : undefined;
  const str = (k: string) => (typeof a[k] === 'string' ? (a[k] as string) : undefined);

  const before = str('old_string') ?? str('oldText') ?? str('old_content');
  const after = str('new_string') ?? str('newText') ?? str('new_content');
  if (before !== undefined || after !== undefined) {
    if (before === undefined || before === after) return null;
    const d = diffBeforeAfter(before, after ?? '');
    d.newPath = path;
    d.oldPath = path;
    return d.added + d.removed > 0 ? d : null;
  }

  if (!output || !isDiffTool(name, output) || !looksLikeDiff(output)) return null;
  const d = parseUnifiedDiff(output);
  if (!diffPath(d) && path) d.newPath = path;
  return d.hunks.length > 0 ? d : null;
}

function AgenticRow({ node, pad = 5, children }: { node: React.ReactNode; pad?: number; children: React.ReactNode }) {
  return (
    <div style={{ display: 'flex', gap: 10, minWidth: 0 }}>
      <div style={{ width: 10, flexShrink: 0, display: 'flex', justifyContent: 'center', paddingTop: pad }}>{node}</div>
      <div style={{ flex: 1, minWidth: 0 }}>{children}</div>
    </div>
  );
}

/** Small inline chip: status word, duration, or a tool name. */
function MetaChip({ children, color, title }: { children: React.ReactNode; color: string; title?: string }) {
  return (
    <span
      title={title}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 3,
        flexShrink: 0,
        fontSize: 'var(--font-3xs)',
        fontFamily: 'var(--font-mono, monospace)',
        letterSpacing: '0.03em',
        color,
        background: `color-mix(in srgb, ${color} 10%, transparent)`,
        border: `1px solid color-mix(in srgb, ${color} 22%, transparent)`,
        borderRadius: 4,
        padding: '0 5px',
        lineHeight: 1.6,
      }}
    >
      {children}
    </span>
  );
}

function ToolCallPart({ part, isLast, gutter }: { part: ToolPart; isLast: boolean; gutter: boolean }) {
  const [expanded, setExpanded] = React.useState(false);
  const [copyState, setCopyState] = React.useState<CopyState>('idle');
  const isRunning = part.status === 'running';
  const liveElapsed = useElapsed(isRunning);
  const finishedMs = useToolTiming(part, isRunning);
  const { icon, color } = toolIconFor(part.name);

  const display: ToolDisplayStatus = toolDisplayStatus(part as ToolLike);
  const statusColor = toolStatusColor(display);
  const blocked = display === 'blocked';
  const duration = isRunning ? liveElapsed : finishedMs;

  // See `toolDiff`: keyed on the fields, not the (mutated-in-place) part.
  const toolName = part.name;
  const toolArgs = part.arguments;
  const toolOutput = part.output;
  const diff = React.useMemo(() => toolDiff(toolName, toolArgs, toolOutput), [toolName, toolArgs, toolOutput]);
  const argsSummary = React.useMemo(() => summarizeToolArgs(toolArgs), [toolArgs]);
  const hasArgs = Object.keys(part.arguments || {}).length > 0;
  // A diff is worth seeing even while collapsed, so it never gates on `output`.
  const hasOutput = !!part.output;
  const hasDetails = hasArgs || hasOutput || !!diff;

  const copyTimer = React.useRef<number | null>(null);
  React.useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);

  const handleCopy = React.useCallback((e: React.MouseEvent) => {
    e.stopPropagation();
    void copyText(part.output ?? '').then((ok) => {
      setCopyState(ok ? 'copied' : 'failed');
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState('idle'), COPY_FEEDBACK_MS);
    });
  }, [part.output]);

  const dot = isRunning && !isLast ? (
    <motion.span
      animate={{ opacity: [0.3, 1, 0.3] }}
      transition={{ duration: 1.2, repeat: Infinity, ease: 'easeInOut' }}
      style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: statusColor }}
    />
  ) : (
    <span
      className="tool-status-dot"
      data-status={display}
      style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: statusColor, opacity: isRunning ? 0.7 : 1 }}
    />
  );

  const body = (
    <>
      <div
        onClick={() => hasDetails && setExpanded(v => !v)}
        role={hasDetails ? 'button' : undefined}
        aria-expanded={hasDetails ? expanded : undefined}
        style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '3px 0', cursor: hasDetails ? 'pointer' : 'default', minWidth: 0 }}
      >
        {!gutter && dot}
        <span style={{ color, display: 'inline-flex', flexShrink: 0 }}>{icon}</span>
        <span
          style={{
            flexShrink: 0,
            fontSize: 'var(--font-xs)',
            color: display === 'failed' ? 'var(--error)' : 'var(--text-muted)',
            fontWeight: 400,
            whiteSpace: 'nowrap',
          }}
        >
          {friendlyToolName(part.name)}
        </span>
        {argsSummary && (
          <span
            title={summarizeToolArgs(part.arguments, 400)}
            style={{
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              flex: 1,
              minWidth: 0,
              fontSize: 'var(--font-2xs)',
              color: display === 'failed' ? 'color-mix(in srgb, var(--error) 70%, var(--text-dim))' : 'var(--text-dim)',
              fontFamily: 'var(--font-mono, monospace)',
            }}
          >
            {argsSummary}
          </span>
        )}
        {!argsSummary && <span style={{ flex: 1 }} />}
        {display !== 'running' && display !== 'ok' && (
          <MetaChip color={statusColor} title={blocked ? part.error : undefined}>
            {toolStatusLabel(display)}
          </MetaChip>
        )}
        {duration !== null && (
          <span
            style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-mono, monospace)', flexShrink: 0 }}
            title="How long the call took"
          >
            {formatElapsed(duration)}
          </span>
        )}
        {hasDetails && (
          <span style={{ transform: expanded ? 'rotate(90deg)' : 'none', transition: 'transform 0.14s', display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }}>
            <PhosphorIcon icon={ArrowRight01Icon} size={9} strokeWidth={1.5} color="currentColor" />
          </span>
        )}
      </div>

      {/* A refusal is the one thing the user must not have to expand to see. */}
      {blocked && part.error && (
        <div
          className="tool-blocked-reason"
          style={{
            fontSize: 'var(--font-2xs)',
            lineHeight: 1.5,
            color: 'var(--warning)',
            background: 'color-mix(in srgb, var(--warning) 8%, transparent)',
            borderLeft: '2px solid var(--warning)',
            borderRadius: '0 5px 5px 0',
            padding: '3px 8px',
            margin: '2px 0 3px',
          }}
        >
          {part.error}
        </div>
      )}

      {/* The diff is the point of the call, so it shows without expanding. */}
      {diff && !expanded && (
        <div style={{ paddingLeft: gutter ? 0 : 13, marginTop: 3 }}>
          <InlineDiff diff={diff} defaultCollapsed maxHeight={200} onOpenInGit={openDiffInGit} />
        </div>
      )}

      <AnimatePresence>
        {expanded && hasDetails && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: 'auto', opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
            style={{ overflow: 'hidden' }}
          >
            <div style={{ paddingLeft: gutter ? 0 : 13, paddingTop: 4, paddingBottom: 5, display: 'flex', flexDirection: 'column', gap: 6 }}>
              {hasArgs && (
                <div
                  style={{
                    fontSize: 'var(--font-2xs)',
                    lineHeight: 1.5,
                    color: 'var(--text-dim)',
                    fontFamily: 'var(--font-mono, monospace)',
                    wordBreak: 'break-all',
                    whiteSpace: 'pre-wrap',
                    background: 'var(--bg-surface)',
                    borderRadius: 6,
                    padding: '6px 8px',
                    maxHeight: 120,
                    overflowY: 'auto',
                  }}
                >
                  {formatToolArgs(part.arguments)}
                </div>
              )}
              {diff && (
                <InlineDiff diff={diff} defaultCollapsed maxHeight={280} onOpenInGit={openDiffInGit} />
              )}
              {hasOutput && (
                <OutputBlock
                  output={part.output as string}
                  failed={display === 'failed'}
                  copyState={copyState}
                  onCopy={handleCopy}
                />
              )}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </>
  );

  return (
    <div className="tool-part" style={{ margin: gutter ? 0 : '3px 0', display: 'flex', flexDirection: 'column', alignItems: 'stretch' }}>
      {gutter ? <AgenticRow node={dot} pad={9}>{body}</AgenticRow> : body}
    </div>
  );
}

/** Full tool output with a copy button that reports its own failure. */
function OutputBlock({
  output,
  failed,
  copyState,
  onCopy,
}: {
  output: string;
  failed: boolean;
  copyState: CopyState;
  onCopy: (e: React.MouseEvent) => void;
}) {
  const body = extractPatchBody(output);
  return (
    <div
      style={{
        position: 'relative',
        fontSize: 'var(--font-2xs)',
        lineHeight: 1.5,
        maxHeight: 200,
        overflowY: 'auto',
        color: failed ? 'var(--error)' : 'var(--text-dim)',
        fontFamily: 'var(--font-mono, monospace)',
        wordBreak: 'break-all',
        whiteSpace: 'pre-wrap',
        background: 'var(--bg-surface)',
        borderRadius: 6,
        padding: '6px 8px',
      }}
    >
      <button
        onClick={onCopy}
        title={copyState === 'failed' ? 'The clipboard rejected the copy' : 'Copy output'}
        aria-label="Copy tool output"
        style={{
          position: 'sticky',
          top: 0,
          float: 'right',
          background: 'var(--bg-surface)',
          border: 'none',
          color: copyState === 'copied' ? 'var(--success)' : copyState === 'failed' ? 'var(--error)' : 'var(--text-dim)',
          cursor: 'pointer',
          fontSize: 'var(--font-3xs)',
          padding: '2px 5px',
          borderRadius: 3,
          display: 'flex',
          alignItems: 'center',
          gap: 2,
          opacity: 0,
          transition: 'opacity 0.1s',
          marginLeft: 4,
        }}
        onMouseEnter={e => { e.currentTarget.style.opacity = '1'; }}
        onMouseLeave={e => { e.currentTarget.style.opacity = '0'; }}
      >
        {copyState === 'copied'
          ? <PhosphorIcon icon={Tick01Icon} size={8} strokeWidth={2} color="currentColor" />
          : copyState === 'failed'
            ? <PhosphorIcon icon={AlertCircleIcon} size={8} strokeWidth={1.8} color="currentColor" />
            : <PhosphorIcon icon={Copy01Icon} size={8} strokeWidth={1.5} color="currentColor" />}
        {copyState === 'copied' ? 'copied' : copyState === 'failed' ? 'copy failed' : 'copy'}
      </button>
      {body ?? output}
    </div>
  );
}

/** Hand a diff off to the Git tab rather than mutating state from scrollback. */
function openDiffInGit(path: string) {
  const store = useStore.getState();
  void store.loadGitDiff(path).then(() => {
    store.setRightPanelOpen(true);
    store.setActiveTab('git');
  });
}

/**
 * Consecutive tool calls from one turn collapse into one row. The row carries
 * the aggregate outcome - a turn where one call was refused must not read as
 * "all done" — and the per-call detail lives in the expanded body.
 */
function ToolCallGroup({ parts, gutter }: { parts: ToolPart[]; gutter: boolean }) {
  const [expanded, setExpanded] = React.useState(false);
  const displays = React.useMemo(() => parts.map((p) => toolDisplayStatus(p as ToolLike)), [parts]);
  const running = displays.includes('running');
  const failed = displays.filter((d) => d === 'failed').length;
  const blocked = displays.filter((d) => d === 'blocked').length;
  const ok = displays.filter((d) => d === 'ok').length;
  const elapsed = useElapsed(running);

  const status: ToolDisplayStatus = running
    ? 'running'
    : failed > 0
      ? 'failed'
      : blocked > 0
        ? 'blocked'
        : 'ok';
  const statusColor = toolStatusColor(status);

  const names = [...new Set(parts.map((p) => p.name))];
  const label = running
    ? `Running ${parts.length} tool${parts.length > 1 ? 's' : ''}…`
    : blocked > 0 && failed === 0
      ? `${parts.length} tool${parts.length > 1 ? 's' : ''} · ${names.map(friendlyToolName).join(', ')}`
      : `Ran ${parts.length} tool${parts.length > 1 ? 's' : ''} · ${names.map(friendlyToolName).join(', ')}`;

  const dot = running ? (
    <motion.span
      animate={{ opacity: [0.3, 1, 0.3] }}
      transition={{ duration: 1.2, repeat: Infinity, ease: 'easeInOut' }}
      style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: statusColor }}
    />
  ) : (
    <span
      className="tool-status-dot"
      data-status={status}
      style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: statusColor, opacity: 0.9 }}
    />
  );

  const body = (
    <div style={{ margin: gutter ? 0 : '3px 0' }}>
      <div
        onClick={() => setExpanded((v) => !v)}
        role="button"
        aria-expanded={expanded}
        style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '3px 0', cursor: 'pointer', minWidth: 0 }}
      >
        {!gutter && dot}
        <span style={{ color: 'var(--text-dim)', display: 'inline-flex', flexShrink: 0 }}>
          <PhosphorIcon icon={Wrench01Icon} size={11} strokeWidth={1.5} color="currentColor" />
        </span>
        <span
          style={{
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
            flex: 1,
            minWidth: 0,
            fontSize: 'var(--font-xs)',
            color: failed > 0 ? 'var(--error)' : blocked > 0 ? 'var(--warning)' : 'var(--text-dim)',
            fontWeight: 300,
          }}
        >
          {label}
        </span>
        {running && (
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--text-faint)', flexShrink: 0 }}>
            {formatElapsed(elapsed)}
          </span>
        )}
        {!running && failed > 0 && (
          <MetaChip color="var(--error)">
            {failed} failed
          </MetaChip>
        )}
        {!running && blocked > 0 && (
          <MetaChip color="var(--warning)" title="The harness loop guard refused a repeated call">
            {blocked} blocked
          </MetaChip>
        )}
        {!running && failed === 0 && blocked === 0 && ok > 0 && (
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--text-faint)', flexShrink: 0 }}>
            {ok} ok
          </span>
        )}
        <span style={{ transform: expanded ? 'rotate(90deg)' : 'none', transition: 'transform 0.14s', display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }}>
          <PhosphorIcon icon={ArrowRight01Icon} size={9} strokeWidth={1.5} color="currentColor" />
        </span>
      </div>
      <AnimatePresence>
        {expanded && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: 'auto', opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
            style={{ overflow: 'hidden', paddingLeft: gutter ? 0 : 13 }}
          >
            {parts.map((p, i) => (
              <ToolCallPart key={p.id || i} part={p} isLast={false} gutter={gutter} />
            ))}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );

  return gutter ? (
    <AgenticRow node={dot} pad={9}>{body}</AgenticRow>
  ) : body;
}

function PhasePart({ stage, isLast, isStreaming, gutter }: { stage: string; isLast: boolean; isStreaming: boolean; gutter: boolean }) {
  const label = STAGE_LABELS[stage] || stage;
  const meta = STAGE_META[stage] || { icon: <PhosphorIcon icon={SparklesIcon} size={10} strokeWidth={1.5} color="currentColor" />, color: 'var(--accent)' };
  const glow = isStreaming && isLast;
  const node = glow ? (
    <motion.span
      animate={{ opacity: [0.4, 1, 0.4] }}
      transition={{ duration: 1.3, repeat: Infinity, ease: 'easeInOut' }}
      style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: meta.color, boxShadow: `0 0 8px ${meta.color}` }}
    />
  ) : (
    <span style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: meta.color }} />
  );
  const content = (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '2px 0' }}>
      <motion.span
        initial={{ opacity: 0, x: -4 }}
        animate={{ opacity: 1, x: 0 }}
        transition={{ duration: 0.25, ease: 'easeOut' }}
        style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', letterSpacing: '0.12em', textTransform: 'uppercase', color: meta.color }}
      >
        {meta.icon}
        <span>phase · {label}</span>
      </motion.span>
      <span style={{ flex: 1, height: 1, background: 'var(--accent-purple-dim)' }} />
    </div>
  );
  return gutter ? <AgenticRow node={node} pad={3}>{content}</AgenticRow> : content;
}

function MemoryPart({ part, gutter }: { part: import('../lib/agent/stream/types').MemoryPart; gutter: boolean }) {
  const pill = (
    <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6, padding: '3px 0', flexWrap: 'wrap' }}>
      <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-mono)', background: 'var(--accent-purple-dim)', border: '1px solid var(--border-accent)', borderLeft: '2px solid var(--accent)', borderRadius: 4, padding: '1px 7px' }}>
        <PhosphorIcon icon={Database01Icon} size={9} strokeWidth={1.5} color="currentColor" style={{ marginRight: 4, verticalAlign: '-1px' }} />memory · {part.scope}
      </span>
      {part.summary && <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>{part.summary}</span>}
    </div>
  );
  if (!gutter) return pill;
  return <AgenticRow node={<span style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: 'var(--accent)' }} />} pad={7}>{pill}</AgenticRow>;
}

type ReasoningStage = 'thinking' | 'tools' | 'done';

const REASONING_LABELS: Record<ReasoningStage, string> = {
  thinking: 'Thinking…',
  tools: 'Running tools…',
  done: 'Reasoned',
};

function MergedReasoning({ text, stage, gutter }: { text: string; stage: ReasoningStage; gutter: boolean }) {
  const [expanded, setExpanded] = React.useState(false);
  const live = stage === 'thinking';

  React.useEffect(() => {
    if (live) setExpanded(true);
  }, [live]);

  const header = (
    <button
      onClick={() => setExpanded(v => !v)}
      style={{
        display: 'inline-flex', alignItems: 'center', gap: 7, background: 'none', border: 'none',
        cursor: 'pointer', padding: '3px 0', color: live ? 'var(--accent-purple)' : 'var(--text-muted)',
        fontSize: 'var(--font-2xs)', fontFamily: 'inherit',
      }}
    >
      {live ? (
        <ShimmerLine width={24} height={6} style={{ opacity: 0.7, flexShrink: 0 }} />
      ) : (
        <PhosphorIcon icon={ArrowRight01Icon} size={11} strokeWidth={1.5} color="var(--text-faint)" style={{ transform: expanded ? 'rotate(90deg)' : 'none', transition: 'transform 0.14s', color: 'var(--text-faint)' }} />
      )}
      <span style={{ letterSpacing: '0.01em' }}>{REASONING_LABELS[stage]}</span>
      {!live && text && (
        <span style={{ fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--text-faint)' }}>{text.length} chars</span>
      )}
    </button>
  );

  const body = (
        <div style={{ margin: '1px 0' }}>
      {header}
      {expanded && (
        <div style={{ fontSize: 'var(--font-xs)', lineHeight: 1.55, color: 'var(--text-dim)', fontFamily: 'var(--font-mono, monospace)', whiteSpace: 'pre-wrap', wordBreak: 'break-word', background: 'var(--bg-card)', borderRadius: 6, padding: '6px 9px', maxHeight: 150, overflowY: 'auto' }}>
          {text}
          {live && <span style={{ display: 'inline-block', width: 2, height: 11, background: 'var(--accent)', marginLeft: 2, verticalAlign: '-1px', borderRadius: 1, opacity: 0.8 }} />}
        </div>
      )}
    </div>
  );

  if (!live && !text) return null;
  if (!gutter) return body;
  return (
    <AgenticRow
      node={<span style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: live ? 'var(--accent)' : 'color-mix(in srgb, var(--accent) 35%, transparent)', boxShadow: live ? '0 0 6px color-mix(in srgb, var(--accent) 45%, transparent)' : 'none' }} />}
      pad={5}
    >
      {body}
    </AgenticRow>
  );
}

interface ReasoningGroup {
  first: number;
  last: number;
  text: string;
  isComplete: boolean;
}

function PartsRenderer({
  parts,
  isStreaming,
  baseDir,
}: {
  parts: import('../lib/agent/stream/types').MessagePart[];
  isStreaming: boolean;
  baseDir?: string | null;
}) {
  const lastIdx = parts.length - 1;
  const agenticCount = parts.reduce((n, p) => n + (p.type === 'text' || p.type === 'reasoning' ? 0 : 1), 0);
  const gutter = agenticCount >= 2;

  const reasoningGroups = React.useMemo<ReasoningGroup[]>(() => {
    const groups: ReasoningGroup[] = [];
    parts.forEach((part, idx) => {
      if (part.type !== 'reasoning') return;
      const p = part as ReasoningPart;
      const prev = groups[groups.length - 1];
      if (prev && idx === prev.last + 1) {
        prev.last = idx;
        prev.text += p.text;
        prev.isComplete = prev.isComplete && p.isComplete;
      } else {
        groups.push({ first: idx, last: idx, text: p.text, isComplete: p.isComplete });
      }
    });
    return groups;
  }, [parts]);

  const reasoningGroupAt = React.useMemo(() => {
    const map = new Map<number, ReasoningGroup>();
    for (const g of reasoningGroups) map.set(g.first, g);
    return map;
  }, [reasoningGroups]);

  let lastPhaseIdx = -1;
  parts.forEach((p, i) => { if (p.type === 'phase') lastPhaseIdx = i; });
  let stepNo = 0;
  let lastToolGroupStart = -1;
  return (
    <div className="parts-renderer" style={{ position: 'relative', display: 'flex', flexDirection: 'column', gap: 4 }}>
      {gutter && (
        <div className="haru-timeline-spine" style={{ position: 'absolute', left: 5, top: 4, bottom: 4, width: 1, background: 'var(--accent-purple-dim)', pointerEvents: 'none' }} />
      )}
      {parts.map((part, idx) => {
        switch (part.type) {
          case 'text': {
            const p = part as TextPart;
            // Streamed text renders progressively; complete text gets the full
            // rich markdown treatment (tables, lists, headings, code, math).
            if (isStreaming && idx === lastIdx && !p.isComplete) {
              return <StreamingText key={`txt-${idx}`} content={p.text} isStreaming />;
            }
            return (
              <Markdown key={`txt-${idx}`} className="markdown-body" baseDir={baseDir}>
                {p.text}
              </Markdown>
            );
          }
          case 'reasoning': {
            const group = reasoningGroupAt.get(idx);
            if (!group || group.first !== idx) return null;
            const lastIsTool = parts[lastIdx].type === 'tool_call';
            const isLiveTail = isStreaming && group.last === lastIdx && !group.isComplete;
            let stage: ReasoningStage = 'done';
            if (isStreaming) {
              if (isLiveTail) stage = 'thinking';
              else if (lastIsTool) stage = 'tools';
            }
            return <MergedReasoning key={`rsn-${idx}`} text={group.text} stage={stage} gutter={gutter} />;
          }
          case 'tool_call': {
            // Group consecutive tool calls into one compact row ("Ran 4
            // tools") so multi-tool turns don't spam the chat.
            let groupEnd = idx;
            while (groupEnd + 1 < parts.length && parts[groupEnd + 1].type === 'tool_call') {
              groupEnd += 1;
            }
            if (groupEnd > idx) {
              if (idx > lastToolGroupStart) return null;
              lastToolGroupStart = groupEnd;
              const groupParts = parts.slice(idx, groupEnd + 1) as ToolPart[];
              return <ToolCallGroup key={`tools-${idx}`} parts={groupParts} gutter={gutter} />;
            }
            const p = part as ToolPart;
            return <ToolCallPart key={`tool-${idx}`} part={p} isLast={idx === lastIdx} gutter={gutter} />;
          }
          case 'step': {
            stepNo += 1;
            const content = (
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '4px 0', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: 'var(--font-mono)', letterSpacing: '0.1em', textTransform: 'uppercase' }}>
                <span>step {String(stepNo).padStart(2, '0')}</span>
                <span style={{ flex: 1, height: 1, background: 'var(--accent-purple-dim)' }} />
              </div>
            );
            return gutter
              ? <AgenticRow key={`step-${idx}`} node={<span style={{ width: 5, height: 5, borderRadius: 1.5, flexShrink: 0, background: 'var(--accent-glow)' }} />} pad={4}>{content}</AgenticRow>
              : <div key={`step-${idx}`}>{content}</div>;
          }
          case 'phase': {
            const p = part as import('../lib/agent/stream/types').PhasePart;
            return <PhasePart key={`phase-${idx}`} stage={p.stage} isLast={idx === lastPhaseIdx} isStreaming={isStreaming} gutter={gutter} />;
          }
          case 'memory': {
            return <MemoryPart key={`mem-${idx}`} part={part as import('../lib/agent/stream/types').MemoryPart} gutter={gutter} />;
          }
          case 'file': {
            const p = part as FilePart;
            const content = (
              <div className="file-part" style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '2px 0', fontSize: 'var(--font-2xs)', color: 'var(--success)', fontFamily: 'var(--font-mono, monospace)' }}>
                <PhosphorIcon icon={File01Icon} size={11} strokeWidth={1.5} color="currentColor" style={{ flexShrink: 0 }} />
                <span>{p.path}</span>
                <span style={{ color: 'var(--text-faint)' }}>({p.action})</span>
              </div>
            );
            return gutter
              ? <AgenticRow key={`file-${idx}`} node={<span style={{ width: 5, height: 5, borderRadius: '50%', flexShrink: 0, background: 'var(--success)' }} />} pad={5}>{content}</AgenticRow>
              : <div key={`file-${idx}`}>{content}</div>;
          }
          default:
            return null;
        }
      })}
    </div>
  );
}

// ─── MessageBubble ────────────────────────────────────────────────────────────

function StreamingOverlay({ streaming }: { streaming: boolean }) {
  const events = useTimelineFeed(streaming);
  if (!streaming) return null;
  return (
    <div style={{ marginBottom: 12 }}>
      <TimelineFeed events={events} streaming collapsed={false} />
    </div>
  );
}

export const MessageBubble = React.memo(function MessageBubble({ msg, isStreaming = false, liveOutput }: MessageBubbleProps) {
  const [copyState, setCopyState] = React.useState<CopyState>('idle');
  const [feedback, setFeedback] = React.useState<'up' | 'down' | null>(() => feedbackSelections.get(msg.id) ?? null);
  // The IDE chat renders images from Markdown. Give the shared renderer the
  // checkout it belongs to so a relative `.haru/attachments/...` path can be
  // resolved through the bounded backend preview instead of the asset URL.
  const baseDir = useStore((s) => s.currentDir ?? null);

  // Live streaming parts come from the isolated stream store so per-delta
  // updates never touch the composite store / other messages.
  const liveEntry = useStreamStore((s) => s.entries[msg.id]);
  const parts = msg.parts && msg.parts.length > 0 ? msg.parts : liveEntry?.parts;

  const handleFeedback = React.useCallback((up: boolean) => {
    feedbackSelections.set(msg.id, up ? 'up' : 'down');
    setFeedback(up ? 'up' : 'down');
    void recordFeedback(msg, up);
  }, [msg]);

  const activities = React.useMemo(() => {
    if (!msg.activities) return [];
    try { const p = JSON.parse(msg.activities); return Array.isArray(p) ? p : []; }
    catch { return []; }
  }, [msg.activities]);

  const hasPipelineOnly = activities.length > 0 && activities.every(a => a.type === 'pipeline');

  const { reasoning, cleanedContent, artifactPath } = React.useMemo(() => {
    const thinkRx = /<think>([\s\S]*?)<\/think>/i;
    const widgetRx = /\[ARTIFACT_WIDGET:([^\]]+)\]/;
    let content = msg.content;
    const thinkMatch = content.match(thinkRx);
    if (thinkMatch) content = content.replace(thinkRx, '').trim();
    const widgetMatch = content.match(widgetRx);
    const ap = widgetMatch ? widgetMatch[1].trim() : null;
    if (widgetMatch) content = content.replace(widgetRx, '').trim();
    return { reasoning: thinkMatch ? thinkMatch[1].trim() : '', cleanedContent: content, artifactPath: ap };
  }, [msg.content]);

  const isPlan = React.useMemo(() =>
    cleanedContent.length > 40 && /^##\s|^- \[[ x]\]|- \[ \]|- \[x\]/m.test(cleanedContent),
    [cleanedContent]);

  const handleApprove = React.useCallback(() => {
    window.dispatchEvent(new CustomEvent('haru:run-command', { detail: { msgId: msg.id } }));
  }, [msg.id]);

  const handleReject = React.useCallback(() => {
    window.dispatchEvent(new CustomEvent('haru:cancel-command', { detail: { msgId: msg.id } }));
  }, [msg.id]);

  // The clipboard can reject; report that rather than claiming success.
  const copyTimer = React.useRef<number | null>(null);
  React.useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);

  const handleCopy = React.useCallback(() => {
    void copyText(cleanedContent || msg.content).then((ok) => {
      setCopyState(ok ? 'copied' : 'failed');
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState('idle'), COPY_FEEDBACK_MS);
    });
  }, [cleanedContent, msg.content]);

  // ── User message ───────────────────────────────────────────────────────────
  if (msg.role === 'user') {
    return (
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 11 }}>
        {/* Avatar orb */}
        <div style={{
          width: 22, height: 22, borderRadius: '50%', flexShrink: 0, marginTop: 1,
          background: 'color-mix(in srgb, var(--accent) 12%, transparent)',
          display: 'flex', alignItems: 'center', justifyContent: 'center',
        }}>
          <span style={{ width: 6, height: 6, borderRadius: '50%', background: 'var(--accent)', opacity: 0.6, display: 'block' }} />
        </div>
        <p style={{
          margin: 0, flex: 1, minWidth: 0,
          fontSize: 'var(--font-md)', lineHeight: 1.7,
          color: 'var(--text-main)',
          whiteSpace: 'pre-wrap', wordBreak: 'break-word',
          fontWeight: 300, letterSpacing: '-0.006em',
        }}>
          {msg.content}
        </p>
      </div>
    );
  }

  // ── Assistant message ──────────────────────────────────────────────────────
  const failed = msg.status === 'failed';
  return (
    <div style={{ width: '100%', fontFamily: 'var(--font-sans, sans-serif)' }}>

      {/* Structured error card for failed runs */}
      {failed && (msg.content || '').trim() && (
        <div style={{ margin: '2px 0 8px' }}>
          <ErrorMessageCard message={msg.content} />
        </div>
      )}

      {!failed && (
        <>
      {/* Tool cards */}
      {activities.length > 0 && !(hasPipelineOnly && cleanedContent) && (
        <ToolCardList activities={activities} liveOutput={liveOutput} />
      )}

      {/* Pipeline-only status */}
      {hasPipelineOnly && cleanedContent && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginBottom: 10, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
          {activities.some(a => a.status === 'running')
            ? <motion.span animate={{ opacity: [0.3,1,0.3] }} transition={{ duration: 1.2, repeat: Infinity }} style={{ width: 5, height: 5, borderRadius: '50%', background: 'var(--accent-purple)', flexShrink: 0 }} />
            : <PhosphorIcon icon={Tick01Icon} size={9} strokeWidth={1.5} color="var(--text-faint)" style={{ color: 'var(--text-faint)', flexShrink: 0 }} />}
          <span style={{ fontWeight: 300 }}>{activities[0]?.label ?? 'Processing'}</span>
        </div>
      )}

      {/* Parts-based rendering (streaming model) */}
      {parts && parts.length > 0 ? (
        <div className="assistant-message-content" style={{ marginTop: 4 }}>
          <StreamingOverlay streaming={!!isStreaming} />
          <PartsRenderer parts={parts} isStreaming={!!isStreaming} baseDir={baseDir} />
        </div>
      ) : (
        <>
          {/* Reasoning / thinking */}
          {(reasoning || (isStreaming && !cleanedContent)) && (
            <CollapsibleReasoning
              content={reasoning}
              isThinking={isStreaming && !cleanedContent}
            />
          )}

          {/* Main content */}
          {cleanedContent && (
            <div className="assistant-message-content" style={{ marginTop: reasoning ? 10 : 0 }}>
              {isPlan
                ? <PlanCard content={cleanedContent} isStreaming={isStreaming} baseDir={baseDir} />
                : <>
                    <Markdown className="assistant-markdown" baseDir={baseDir}>{cleanedContent}</Markdown>
                    {isStreaming && <span style={{ display: 'inline-block', width: 2, height: 14, background: 'var(--accent-purple)', borderRadius: 1, marginLeft: 2, verticalAlign: 'text-bottom' }} />}
                  </>
              }
            </div>
          )}
        </>
      )}
        </>
      )}

      {/* Artifact widget */}
      {!isStreaming && artifactPath && <ArtifactWidget path={artifactPath} />}

      {/* Feedback */}
      {msg.role === 'assistant' && !isStreaming && (
        <div
          style={{ display: 'flex', alignItems: 'center', gap: 2, marginTop: 8, opacity: 0.4, transition: 'opacity 0.15s' }}
          onMouseEnter={e => { e.currentTarget.style.opacity = '1'; }}
          onMouseLeave={e => { e.currentTarget.style.opacity = '0.4'; }}
        >
          <button
            onClick={() => handleFeedback(true)}
            title="Helpful"
            style={{
              background: 'none', border: 'none', cursor: 'pointer',
              display: 'inline-flex', alignItems: 'center', padding: '2px 4px',
              borderRadius: 3, color: feedback === 'up' ? 'var(--success)' : 'var(--text-faint)',
              transition: 'color 0.15s',
            }}
          >
            <PhosphorIcon
              icon={ThumbsUpIcon}
              size={10}
              strokeWidth={feedback === 'up' ? 2 : 1.5}
              color="currentColor"
            />
          </button>
          <button
            onClick={() => handleFeedback(false)}
            title="Not helpful"
            style={{
              background: 'none', border: 'none', cursor: 'pointer',
              display: 'inline-flex', alignItems: 'center', padding: '2px 4px',
              borderRadius: 3, color: feedback === 'down' ? 'var(--error)' : 'var(--text-faint)',
              transition: 'color 0.15s',
            }}
          >
            <PhosphorIcon
              icon={ThumbsDownIcon}
              size={10}
              strokeWidth={feedback === 'down' ? 2 : 1.5}
              color="currentColor"
            />
          </button>
          {feedback && <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>Thanks</span>}
        </div>
      )}

      {/* Command approval — embedded in-message, no box */}
      {msg.status === 'pending' && msg.command && (
        <div style={{ marginTop: 14, display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: 'var(--font-mono)', letterSpacing: '0.06em', textTransform: 'uppercase' }}>
            run command?
          </div>
          <div style={{
            fontFamily: 'var(--font-mono)', fontSize: 'var(--font-xs)',
            background: 'var(--bg-surface)', padding: '8px 12px',
            borderRadius: 'var(--radius-sm)', color: 'var(--text-muted)', whiteSpace: 'pre-wrap',
            userSelect: 'text' as const, lineHeight: 1.5,
          }}>
            {msg.command}
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button
              onClick={handleReject}
              style={{
                flex: 1, background: 'var(--overlay-hover)', border: 'none',
                color: 'var(--text-dim)', borderRadius: 'var(--radius-sm)', padding: '7px 0',
                fontSize: 'var(--font-xs)', cursor: 'pointer', fontFamily: 'var(--font-sans)',
                fontWeight: 300, transition: 'background 0.12s, color 0.12s',
              }}
              onMouseEnter={e => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 10%, transparent)'; e.currentTarget.style.color = 'var(--error)'; }}
              onMouseLeave={e => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-dim)'; }}
            >
              <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} color="currentColor" style={{ verticalAlign: 'middle', marginRight: 5 }} />
              Reject
            </button>
            <button
              onClick={handleApprove}
              style={{
                flex: 2, background: 'var(--accent-purple)', border: 'none',
                color: 'var(--accent-fg)', borderRadius: 'var(--radius-sm)', padding: '7px 0',
                fontSize: 'var(--font-xs)', fontWeight: 500, cursor: 'pointer',
                fontFamily: 'var(--font-sans)',
                boxShadow: 'var(--accent-glow)',
                transition: 'opacity 0.12s',
              }}
              onMouseEnter={e => { e.currentTarget.style.opacity = '0.85'; }}
              onMouseLeave={e => { e.currentTarget.style.opacity = '1'; }}
            >
              <PhosphorIcon icon={Tick01Icon} size={11} strokeWidth={1.5} color="currentColor" style={{ verticalAlign: 'middle', marginRight: 5 }} />
              Approve & Run
            </button>
          </div>
        </div>
      )}

      {/* Copy */}
      {!isStreaming && cleanedContent && (
        <div style={{ marginTop: 8 }}>
          <button
            onClick={handleCopy}
            title={copyState === 'failed' ? 'The clipboard rejected the copy' : 'Copy this message'}
            style={{
              background: 'none', border: 'none', cursor: 'pointer',
              color: copyState === 'copied' ? 'var(--text-muted)' : copyState === 'failed' ? 'var(--error)' : 'var(--text-faint)',
              padding: '2px 0', display: 'inline-flex', alignItems: 'center',
              gap: 4, fontSize: 'var(--font-3xs)', transition: 'color 0.15s',
            }}
            onMouseEnter={e => { if (copyState === 'idle') e.currentTarget.style.color = 'var(--text-muted)'; }}
            onMouseLeave={e => { if (copyState === 'idle') e.currentTarget.style.color = 'var(--text-faint)'; }}
          >
            {copyState === 'copied'
              ? <PhosphorIcon icon={Tick01Icon} size={9} strokeWidth={1.8} color="currentColor" />
              : copyState === 'failed'
                ? <PhosphorIcon icon={AlertCircleIcon} size={9} strokeWidth={1.6} color="currentColor" />
                : <PhosphorIcon icon={Copy01Icon} size={9} strokeWidth={1.5} color="currentColor" />}
            <span>{copyState === 'copied' ? 'Copied' : copyState === 'failed' ? 'Copy failed' : 'Copy'}</span>
          </button>
        </div>
      )}
    </div>
  );
});

// ─── Artifact Widget ──────────────────────────────────────────────────────────

/**
 * The chip the assistant emits as `[ARTIFACT_WIDGET:<path>]` when it writes a
 * plan/design/analysis under the project's `.haru/artifacts/`.
 *
 * The path is absolute, so the project root is the segment before `/.haru/`;
 * when the tag carried a relative path the active project dir is used. The
 * store lists the real directory through the sandbox-scoped fs helpers, so a
 * chat reload restores the artifact instead of showing a dead chip - which is
 * what the previous always-empty `loadArtifacts` guaranteed.
 */
function ArtifactWidget({ path }: { path: string }) {
  const artifacts = useArtifactStore((s) => s.artifacts);
  const status = useArtifactStore((s) => s.status);
  const error = useArtifactStore((s) => s.error);
  const loadArtifacts = useArtifactStore((s) => s.loadArtifacts);
  const openArtifact = useArtifactStore((s) => s.openArtifact);

  const currentDir = React.useMemo(() => {
    const norm = path.replace(/\\/g, '/');
    const idx = norm.indexOf('/.haru/');
    if (idx !== -1) return norm.slice(0, idx);
    const active = useHaruStore.getState().currentProject?.path || useStore.getState().currentDir;
    return active ?? null;
  }, [path]);

  const artifact = React.useMemo(() => findArtifact(artifacts, path), [artifacts, path]);

  React.useEffect(() => {
    if (!currentDir || artifact) return;
    void loadArtifacts(currentDir);
  }, [artifact, currentDir, loadArtifacts]);

  const fileName = React.useMemo(() => {
    const parts = path.replace(/\\/g, '/').split('/');
    return parts[parts.length - 1] || 'plan.md';
  }, [path]);
  const title = artifact?.title ?? fileName.replace(/\.md$/i, '').replace(/-\d+$/, '').replace(/[-_]+/g, ' ');

  const loading = !artifact && status === 'loading';
  const missing = !artifact && status === 'ready';

  const open = React.useCallback(() => {
    if (artifact) { openArtifact(artifact); return; }
    if (!currentDir) return;
    void loadArtifacts(currentDir).then(() => {
      const found = findArtifact(useArtifactStore.getState().artifacts, path);
      if (found) openArtifact(found);
    });
  }, [artifact, openArtifact, currentDir, loadArtifacts, path]);

  const subtitle = artifact
    ? `${artifact.type} · open`
    : missing
      ? 'not found on disk'
      : loading
        ? 'loading…'
        : error
          ? 'could not load'
          : 'open';

  return (
    <div style={{ marginTop: 14 }}>
      <button
        onClick={open}
        disabled={!artifact}
        title={artifact ? artifact.path : `${path} — ${subtitle}`}
        style={{
          display: 'inline-flex', alignItems: 'center', gap: 10,
          padding: '8px 12px 8px 10px',
          background: 'var(--accent-purple-dim)', border: 'none', borderRadius: 10,
          cursor: artifact ? 'pointer' : 'default', textAlign: 'left',
          transition: 'background 0.12s, opacity 0.12s',
          maxWidth: 360,
          opacity: artifact ? 1 : 0.7,
        }}
        onMouseEnter={e => { if (artifact) e.currentTarget.style.background = 'var(--accent-soft)'; }}
        onMouseLeave={e => { e.currentTarget.style.background = 'var(--accent-purple-dim)'; }}
      >
        <div style={{ flexShrink: 0, width: 28, height: 28, borderRadius: 7, display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'var(--accent-soft)' }}>
          <PhosphorIcon icon={File01Icon} size={14} strokeWidth={1.5} color="var(--accent-purple)" style={{ color: 'var(--accent-purple)' }} />
        </div>
        <div style={{ flex: 1, minWidth: 0 }}>
          <div style={{ fontSize: 'var(--font-xs)', fontWeight: 400, color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', marginBottom: 2 }}>{title}</div>
          <div style={{ fontSize: 'var(--font-3xs)', color: missing ? 'var(--warning)' : 'var(--text-dim)', fontFamily: 'var(--font-mono)', letterSpacing: '0.04em' }}>{subtitle}</div>
        </div>
        {artifact ? (
          <PhosphorIcon icon={ExternalLinkIcon} size={11} strokeWidth={1.5} color="var(--accent-soft)" style={{ flexShrink: 0 }} />
        ) : (
          <PhosphorIcon icon={AlertCircleIcon} size={11} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
        )}
      </button>
    </div>
  );
}

export type { ChatMessage };
