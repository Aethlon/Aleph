// Orbit - the multi-agent console, rendered as the `view:agents` centre tab.
//
// The harness (Rust) owns every agent lifecycle; this panel is a pure observer
// over two live stores: `agentRunStore` (sub-agent runs + pipeline DAGs, fed by
// `agent-stream:sub_agent_progress` and `swarm-dag-*`) and `worldStore` (the
// backend's own `world.session.*` / `world.dag.*` mirror). Nothing here polls:
// both stores push, so opening the tab is enough to see live state. The only
// timer is a single shared 1s tick that drives relative elapsed labels while
// something is running.
//
// Sections: Runs · Pipelines · World · Bots. Row + detail visuals come from
// `shared/AgentRunViews` (also used by the standalone agent window) so the two
// Orbit surfaces can never drift.
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  TrashIcon as Delete02Icon,
  GlobeIcon as Globe02Icon,
  StackIcon as Layers01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  StopCircleIcon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  RobotIcon,
  PlayIcon,
  PowerIcon,
  PlusIcon,
  CaretDownIcon,
  PencilSimpleLineIcon,
  FileTextIcon,
  CloudArrowUpIcon,
  DownloadSimpleIcon,
  UploadSimpleIcon,
  ArrowCounterClockwiseIcon,
  PaperPlaneTiltIcon,
  BookOpenIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import {
  useAgentRunStore,
  isConfirmedLiveRun,
  isStaleAgentRun,
  runMatchesProject,
  type AgentRun,
} from '../../store/agentRunStore';
import { useWorldStore, type WorldEntry } from '../../store/worldStore';
import { harnessAbort } from '../../lib/api/harness';
import {
  botCancelTask,
  botCreate,
  botDelete,
  botList,
  botRetryTask,
  botRun,
  botTasks,
  botUpdate,
  crewAuditList,
  crewDiagnostics,
  crewMemoryForget,
  crewMemoryJournal,
  crewMemoryList,
  crewMemoryRemember,
  crewMemoryUndo,
  type BotPermissionLevel,
  type BotProfile,
  type BotTask,
  type CrewAuditEntry,
  type CrewDiagnostics,
  type CrewMemoryFact,
  type CrewMemoryJournalEntry,
} from '../../lib/api/bots';
import {
  crewArtifactCreate,
  crewArtifactList,
  crewMessageSend,
  crewRoomCreate,
  crewRoomList,
  crewRoomMessages,
  type CrewArtifact,
  type CrewRoom,
  type CrewRoomMessage,
} from '../../lib/api/crewCollab';
import {
  crewBackupExport,
  crewBackupImport,
  crewProfileExport,
  crewProfileImport,
  crewSyncLocalBot,
} from '../../lib/api/crewAdmin';
import {
  formatScheduleLabel,
  scheduledTasksDelete,
  scheduledTasksList,
  scheduledTasksRunNow,
  scheduledTasksToggle,
  type ScheduledTask,
} from '../../lib/api/scheduledTasks';
import { invoke } from '../../lib/transport';
import {
  providerIsUsable,
  filterModelsForProvider,
  unsupportedModelReason,
  providerList,
  providerListModels,
  type ProviderInfo,
  type ProviderModelListResponse,
} from '../../lib/api/providers';
import { requestSettingsTab } from '../settings/settingsNav';
import { BotAvatar, avatarImageSrc, crewPurpleAvatars, normalizeCrewAvatar } from '../BotAvatar';
import './bot-form.css';
import { useAgentWindowStore } from '../../agent-window/agentStore';
import { openAgentWindow, openBotThreadInAgent } from '../../lib/windowAgent';
import { FONTS } from '../agentic/constants';
import ProgressDots from '../agentic/ProgressDots';
import { StateBlock } from '../../packages/ui/patterns/StateBlock';
import {
  RunRow,
  DagRow,
  RunDetail,
  DagDetail,
  StatusDot,
  fmtElapsed,
  isActiveDag,
} from './shared/AgentRunViews';
import './AgentPanel.css';

const EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];

type Section = 'runs' | 'pipelines' | 'world' | 'bots';

const SECTIONS: ReadonlyArray<{ id: Section; label: string; icon: typeof CommentAdd01Icon }> = [
  { id: 'runs', label: 'Runs', icon: CommentAdd01Icon },
  { id: 'pipelines', label: 'Pipelines', icon: Layers01Icon },
  { id: 'world', label: 'World', icon: Globe02Icon },
  { id: 'bots', label: 'Crew', icon: RobotIcon },
];

/** Statuses the backend considers in-flight for a world session. */
const LIVE_WORLD_STATUSES = new Set(['running', 'plan_pending', 'queued']);

function isLiveWorldStatus(status: string): boolean {
  return LIVE_WORLD_STATUSES.has(status);
}

/** `WorldEntry` is an untyped mirror of the Rust payload - read it defensively. */
function str(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

function num(value: unknown, fallback = 0): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function samePath(a: string, b: string): boolean {
  return a.replace(/\\/g, '/').toLowerCase() === b.replace(/\\/g, '/').toLowerCase();
}

function basename(path: string): string {
  return path.split(/[/\\]/).pop() || path;
}

/** "5d ago" for a durable row whose in-flight state was never confirmed. */
function fmtAge(startedAt: number, now: number): string {
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  if (seconds < 60) return 'just now';
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

// -- Chrome pieces -----------------------------------------------------------

function GhostButton({
  title,
  onClick,
  children,
  tone,
  disabled,
  type = 'button',
}: {
  title: string;
  onClick?: () => void;
  children: ReactNode;
  tone?: 'accent' | 'error';
  disabled?: boolean;
  type?: 'button' | 'submit';
}) {
  return (
    <motion.button
      type={type}
      onClick={onClick}
      disabled={disabled}
      title={title}
      aria-label={title}
      whileTap={disabled ? undefined : { scale: 0.94 }}
      transition={{ duration: 0.14, ease: EASE }}
      style={{
        display: 'inline-flex', alignItems: 'center', gap: 5,
        padding: '3px 8px', borderRadius: 6,
        background: 'transparent',
        border: '1px solid var(--border)',
        color: tone === 'accent' ? 'var(--accent)' : tone === 'error' ? 'var(--error)' : 'var(--text-dim)',
        fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', lineHeight: 1.5,
        cursor: disabled ? 'default' : 'pointer',
        opacity: disabled ? 0.4 : 1,
      }}
      onMouseEnter={(e) => { if (!disabled) e.currentTarget.style.background = 'var(--overlay-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      {children}
    </motion.button>
  );
}

// -- World rows (untyped backend entries, so they live here not in shared/) --

function WorldSessionRow({
  entry,
  elapsed,
  onFocus,
  onAbort,
}: {
  entry: WorldEntry;
  elapsed?: number;
  onFocus: () => void;
  onAbort: () => void;
}) {
  const id = str(entry.session_id);
  const status = str(entry.status, 'unknown');
  const live = isLiveWorldStatus(status);
  const turns = num(entry.turns_used);
  const stage = str(entry.current_stage);
  const error = str(entry.error);
  const prompt = str(entry.prompt, id);

  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '7px 10px', borderRadius: 8, background: 'transparent', transition: 'background 0.12s' }}
      onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--bg-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      {live
        ? <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
        : <StatusDot status={status} />}
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{prompt}</div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 2, minWidth: 0 }}>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>session</span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{id}</span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, flexShrink: 0 }}>
            {turns}t{stage ? ` · ${stage}` : ''}
          </span>
          {live && elapsed !== undefined && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 'auto', flexShrink: 0 }}>{fmtElapsed(elapsed)}</span>
          )}
        </div>
        {error && (
          <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)', fontFamily: FONTS.mono, marginTop: 2, wordBreak: 'break-word' }}>{error}</div>
        )}
      </div>
      <GhostButton title="Focus this project's session" onClick={onFocus}>
        <PhosphorIcon icon={ArrowUpRight01Icon} size={11} strokeWidth={1.6} color="currentColor" />
      </GhostButton>
      {live && (
        <GhostButton title="Abort this session" tone="error" onClick={onAbort}>
          <PhosphorIcon icon={StopCircleIcon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      )}
    </div>
  );
}

function WorldDagRow({
  entry,
  elapsed,
  onCancel,
}: {
  entry: WorldEntry;
  elapsed?: number;
  onCancel: () => void;
}) {
  const id = str(entry.dag_id);
  const status = str(entry.status, 'unknown');
  const live = isLiveWorldStatus(status);
  const total = num(entry.task_count);
  const done = num(entry.completed);
  const failed = num(entry.failed);
  const error = str(entry.error);

  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '7px 10px', borderRadius: 8, background: 'transparent', transition: 'background 0.12s' }}
      onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--bg-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      {live
        ? <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
        : <StatusDot status={status} />}
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', display: 'flex', alignItems: 'center', gap: 5 }}>
          <PhosphorIcon icon={Layers01Icon} size={11} strokeWidth={1.5} color="var(--accent)" style={{ flexShrink: 0 }} />
          {id}
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 2, minWidth: 0 }}>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>pipeline</span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>{done}/{total} tasks{failed > 0 ? ` · ${failed} failed` : ''}</span>
          {error && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{error}</span>
          )}
          {live && elapsed !== undefined && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 'auto', flexShrink: 0 }}>{fmtElapsed(elapsed)}</span>
          )}
        </div>
      </div>
      {live && (
        <GhostButton title="Cancel this pipeline" tone="error" onClick={onCancel}>
          <PhosphorIcon icon={StopCircleIcon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      )}
    </div>
  );
}

// -- Bots (persistent profiles) ----------------------------------------------

const BOT_KINDS = ['general', 'research', 'edit', 'verify', 'pr', 'bug'] as const;

const BOT_FIELD_STYLE: CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 3,
  minWidth: 0,
};
const BOT_LABEL_STYLE: CSSProperties = {
  fontSize: 'var(--font-2xs)',
  color: 'var(--text-muted)',
  fontWeight: 500,
};
const BOT_INPUT_STYLE: CSSProperties = {
  width: '100%',
  boxSizing: 'border-box',
  padding: '8px 10px',
  borderRadius: 6,
  border: '1px solid var(--border)',
  background: 'var(--bg-surface)',
  color: 'var(--text-main)',
  fontFamily: 'var(--font-sans)',
  fontSize: 'var(--font-2xs)',
};

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Compact relative label for a bot's last run; the list has no ticking clock. */
function fmtBotAge(lastRunAt: number, now: number): string {
  const seconds = Math.max(0, Math.floor((now - lastRunAt) / 1000));
  if (seconds < 60) return 'just now';
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

const BOT_PERMISSION_OPTIONS: ReadonlyArray<{ value: BotPermissionLevel; label: string }> = [
  { value: 'ask', label: 'Ask' },
  { value: 'edits', label: 'Edits' },
  { value: 'auto', label: 'Auto' },
  { value: 'full', label: 'Full' },
  { value: 'custom', label: 'Custom' },
];

function normalizePermissionLevel(raw: string | null | undefined): BotPermissionLevel {
  return BOT_PERMISSION_OPTIONS.some((option) => option.value === raw)
    ? (raw as BotPermissionLevel)
    : 'ask';
}

/** Split the comma/newline textarea value into the string[] the backend expects. */
function parseToolList(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((part) => part.trim())
    .filter(Boolean);
}

type BotPanelTab = 'activity' | 'routines' | 'memory' | 'rooms' | 'artifacts' | 'diagnostics' | 'admin';

const BOT_PANEL_TABS: ReadonlyArray<{ id: BotPanelTab; label: string }> = [
  { id: 'activity', label: 'Activity' },
  { id: 'routines', label: 'Routines' },
  { id: 'memory', label: 'Memory' },
  { id: 'rooms', label: 'Rooms' },
  { id: 'artifacts', label: 'Artifacts' },
  { id: 'diagnostics', label: 'Diagnostics' },
  { id: 'admin', label: 'Admin' },
];

const ACTIVE_BOT_TASK_STATUSES = new Set(['queued', 'running', 'pending']);
const BOT_TASK_POLL_MS = 2500;

function isActiveBotTask(task: BotTask): boolean {
  return ACTIVE_BOT_TASK_STATUSES.has((task.status || '').toLowerCase());
}

function botTaskTokens(task: BotTask): number {
  return (Number(task.prompt_tokens) || 0) + (Number(task.completion_tokens) || 0);
}

function botTaskCost(task: BotTask): number {
  return Number(task.cost_usd) || 0;
}

function fmtBotTokens(count: number): string {
  return `${count.toLocaleString()} token${count === 1 ? '' : 's'}`;
}

function fmtBotCost(cost: number): string {
  return `$${cost.toFixed(4)}`;
}

function taskStatusTone(status: string): 'active' | 'success' | 'error' | 'muted' {
  const value = status.toLowerCase();
  if (ACTIVE_BOT_TASK_STATUSES.has(value)) return 'active';
  if (['completed', 'succeeded', 'success', 'done'].includes(value)) return 'success';
  if (['failed', 'error', 'cancelled', 'canceled', 'timeout', 'timed_out'].includes(value)) return 'error';
  return 'muted';
}

/** Task history, live status and usage for one crew member. */
function BotActivityPanel({
  bot,
  open,
  refreshKey,
  onNotice,
  onChanged,
}: {
  bot: BotProfile;
  open: boolean;
  refreshKey: number;
  onNotice: (message: string | null) => void;
  onChanged?: () => void;
}) {
  const [tasks, setTasks] = useState<BotTask[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [audit, setAudit] = useState<CrewAuditEntry[]>([]);
  const [auditLoaded, setAuditLoaded] = useState(false);
  const [auditError, setAuditError] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadTasks = useCallback(async () => {
    try {
      const list = await botTasks(bot.id);
      if (!alive.current) return;
      setTasks(Array.isArray(list) ? list : []);
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) setLoaded(true);
    }
  }, [bot.id]);

  const loadAudit = useCallback(async () => {
    if (!open) return;
    try {
      const list = await crewAuditList(bot.id, 25);
      if (!alive.current) return;
      setAudit(Array.isArray(list) ? list : []);
      setAuditError(null);
    } catch (e) {
      if (!alive.current) return;
      setAuditError(errorText(e));
    } finally {
      if (alive.current) setAuditLoaded(true);
    }
  }, [bot.id, open]);

  useEffect(() => {
    void loadTasks();
  }, [loadTasks, refreshKey]);

  useEffect(() => {
    if (!open) return;
    void loadAudit();
  }, [open, loadAudit, refreshKey]);

  const hasActive = tasks.some(isActiveBotTask);
  useEffect(() => {
    if (!hasActive) return;
    const timer = window.setInterval(() => { void loadTasks(); }, BOT_TASK_POLL_MS);
    return () => window.clearInterval(timer);
  }, [hasActive, loadTasks]);

  const cancelTask = async (task: BotTask) => {
    if (busyTaskId) return;
    setBusyTaskId(task.id);
    onNotice(null);
    try {
      await botCancelTask(task.id);
      await loadTasks();
      onChanged?.();
    } catch (e) {
      onNotice(`Could not cancel task: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyTaskId(null);
    }
  };

  const retryTask = async (task: BotTask) => {
    if (busyTaskId) return;
    setBusyTaskId(task.id);
    onNotice(null);
    try {
      const result = await botRetryTask(task.id);
      if (result?.thread_id) onNotice(`Retrying task in thread ${result.thread_id}`);
      await loadTasks();
      onChanged?.();
    } catch (e) {
      onNotice(`Could not retry task: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyTaskId(null);
    }
  };

  if (!open) return null;

  const totalTokens = tasks.reduce((sum, task) => sum + botTaskTokens(task), 0);
  const totalCost = tasks.reduce((sum, task) => sum + botTaskCost(task), 0);

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Task history for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Tasks</span>
        <GhostButton
          title={`Refresh activity for ${bot.name}`}
          onClick={() => { void loadTasks(); void loadAudit(); }}
        >
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      </div>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {!loaded ? (
        <div className="haru-bot-empty">Loading activity…</div>
      ) : tasks.length === 0 ? (
        <div className="haru-bot-empty">No tasks yet.</div>
      ) : (
        <>
          <div className="haru-bot-summary" role="status">
            <span>{tasks.length} task{tasks.length === 1 ? '' : 's'}</span>
            <span>·</span>
            <span>{fmtBotTokens(totalTokens)}</span>
            <span>·</span>
            <span>{fmtBotCost(totalCost)}</span>
          </div>
          <ul className="haru-bot-tasks">
            {tasks.map((task) => {
              const active = isActiveBotTask(task);
              return (
                <li key={task.id} className="haru-bot-task">
                  <div className="haru-bot-task-head">
                    <span className="haru-bot-status" data-tone={taskStatusTone(task.status)}>
                      {task.status || 'unknown'}
                    </span>
                    <span className="haru-bot-task-prompt" title={task.prompt}>
                      {task.prompt || '(no prompt)'}
                    </span>
                    <span className="haru-bot-task-actions">
                      {active ? (
                        <GhostButton
                          title={`Cancel task ${task.id}`}
                          tone="error"
                          disabled={busyTaskId !== null}
                          onClick={() => { void cancelTask(task); }}
                        >
                          <PhosphorIcon icon={StopCircleIcon} size={11} strokeWidth={1.6} color="currentColor" />
                        </GhostButton>
                      ) : (
                        <GhostButton
                          title={`Retry task ${task.id}`}
                          disabled={busyTaskId !== null}
                          onClick={() => { void retryTask(task); }}
                        >
                          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                        </GhostButton>
                      )}
                    </span>
                  </div>
                  <div className="haru-bot-task-meta">
                    <span>{task.created_at_ms ? fmtBotAge(task.created_at_ms, Date.now()) : 'unknown time'}</span>
                    <span>·</span>
                    <span>{fmtBotTokens(botTaskTokens(task))}</span>
                    <span>·</span>
                    <span>{fmtBotCost(botTaskCost(task))}</span>
                    {task.retry_of && <><span>·</span><span>retry</span></>}
                  </div>
                  {task.error && <div className="haru-bot-task-error">{task.error}</div>}
                </li>
              );
            })}
          </ul>
        </>
      )}
      <div className="haru-bot-subsection">
        <div className="haru-bot-panel-head">
          <span className="haru-bot-panel-title">Audit</span>
        </div>
        {auditError && <div className="haru-bot-error" role="alert">{auditError}</div>}
        {!auditLoaded ? (
          <div className="haru-bot-empty">Loading audit…</div>
        ) : audit.length === 0 ? (
          <div className="haru-bot-empty">No audit entries yet.</div>
        ) : (
          <ul className="haru-bot-tasks" aria-label={`Audit entries for ${bot.name}`}>
            {audit.map((entry, index) => {
              const id = entry.id || `audit-${index}`;
              const decision = entry.decision || 'decision';
              const reason = entry.reason || '';
              return (
                <li key={id} className="haru-bot-task">
                  <div className="haru-bot-task-head">
                    <span className="haru-bot-status">{decision}</span>
                    <span className="haru-bot-task-prompt" title={reason}>
                      {reason || '(no reason)'}
                    </span>
                  </div>
                  <div className="haru-bot-task-meta">
                    <span>{fmtWhen(entry.created_at_ms)}</span>
                    {entry.action && <><span>·</span><span>{entry.action}</span></>}
                    {entry.tool && <><span>·</span><span>{entry.tool}</span></>}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}

type BotRoutineTask = ScheduledTask & { bot_id?: string | null };

/** Interval routines assigned to one crew member. */
function BotRoutinesPanel({
  bot,
  onNotice,
}: {
  bot: BotProfile;
  onNotice: (message: string | null) => void;
}) {
  const [routines, setRoutines] = useState<BotRoutineTask[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [intervalMinutes, setIntervalMinutes] = useState('30');
  const [creating, setCreating] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadRoutines = useCallback(async () => {
    setLoading(true);
    try {
      const list = await scheduledTasksList(bot.dir);
      if (!alive.current) return;
      const rows = (Array.isArray(list) ? list : []) as BotRoutineTask[];
      setRoutines(rows.filter((task) => task.bot_id === bot.id));
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) {
        setLoading(false);
        setLoaded(true);
      }
    }
  }, [bot.dir, bot.id]);

  useEffect(() => {
    void loadRoutines();
  }, [loadRoutines]);

  const minutes = Number(intervalMinutes.trim());
  const canCreate = !creating
    && Boolean(name.trim())
    && Boolean(prompt.trim())
    && Number.isFinite(minutes)
    && minutes >= 1;

  const createRoutine = async () => {
    if (!canCreate) return;
    setCreating(true);
    onNotice(null);
    try {
      await invoke<BotRoutineTask>('scheduled_tasks_create_automation', {
        input: {
          dir: bot.dir,
          name: name.trim(),
          prompt: prompt.trim(),
          trigger_kind: 'interval',
          interval_minutes: Math.max(1, Math.round(minutes)),
          bot_id: bot.id,
        },
      });
      if (!alive.current) return;
      setName('');
      setPrompt('');
      setIntervalMinutes('30');
      await loadRoutines();
    } catch (e) {
      onNotice(`Could not create routine: ${errorText(e)}`);
    } finally {
      if (alive.current) setCreating(false);
    }
  };

  const toggleRoutine = async (task: BotRoutineTask) => {
    if (busyId) return;
    setBusyId(task.id);
    try {
      await scheduledTasksToggle(task.id, !task.enabled);
      await loadRoutines();
    } catch (e) {
      onNotice(`Could not update routine: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyId(null);
    }
  };

  const runRoutineNow = async (task: BotRoutineTask) => {
    if (busyId) return;
    setBusyId(task.id);
    try {
      await scheduledTasksRunNow(task.id);
      await loadRoutines();
    } catch (e) {
      onNotice(`Could not run routine: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyId(null);
    }
  };

  const deleteRoutine = async (task: BotRoutineTask) => {
    if (busyId) return;
    const label = task.name.trim() || task.prompt || task.id;
    if (!window.confirm(`Delete routine '${label}'? This cannot be undone.`)) return;
    setBusyId(task.id);
    try {
      await scheduledTasksDelete(task.id);
      await loadRoutines();
    } catch (e) {
      onNotice(`Could not delete routine: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyId(null);
    }
  };

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Routines panel for ${bot.name}`}>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {loading && !loaded ? (
        <div className="haru-bot-empty">Loading routines…</div>
      ) : routines.length === 0 ? (
        <div className="haru-bot-empty">No routines yet.</div>
      ) : (
        <ul className="haru-bot-routine-list">
          {routines.map((task) => {
            const label = task.name.trim() || task.prompt || task.id;
            const busy = busyId === task.id;
            return (
              <li key={task.id} className="haru-bot-routine">
                <div className="haru-bot-routine-head">
                  <span className="haru-bot-routine-name" title={label}>{label}</span>
                  <span className="haru-bot-routine-cadence">{formatScheduleLabel(task)}</span>
                  <span className="haru-bot-routine-state" data-enabled={task.enabled ? 'true' : 'false'}>
                    {task.enabled ? 'enabled' : 'paused'}
                  </span>
                </div>
                <div className="haru-bot-routine-prompt" title={task.prompt}>{task.prompt}</div>
                <div className="haru-bot-task-actions">
                  <GhostButton
                    title={`${task.enabled ? 'Pause' : 'Enable'} routine ${label}`}
                    disabled={busy}
                    onClick={() => { void toggleRoutine(task); }}
                  >
                    <PhosphorIcon
                      icon={PowerIcon}
                      size={11}
                      strokeWidth={1.6}
                      color={task.enabled ? 'var(--success)' : 'currentColor'}
                    />
                  </GhostButton>
                  <GhostButton
                    title={`Run routine ${label} now`}
                    disabled={busy}
                    onClick={() => { void runRoutineNow(task); }}
                  >
                    <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                  <GhostButton
                    title={`Delete routine ${label}`}
                    tone="error"
                    disabled={busy}
                    onClick={() => { void deleteRoutine(task); }}
                  >
                    <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      <div className="haru-bot-routine-form">
        <label style={BOT_FIELD_STYLE}>
          <span style={BOT_LABEL_STYLE}>Routine name</span>
          <input
            aria-label={`Routine name for ${bot.name}`}
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="e.g. Nightly review"
            style={BOT_INPUT_STYLE}
          />
        </label>
        <label style={BOT_FIELD_STYLE}>
          <span style={BOT_LABEL_STYLE}>Prompt</span>
          <textarea
            aria-label={`Routine prompt for ${bot.name}`}
            rows={2}
            value={prompt}
            onChange={(event) => setPrompt(event.target.value)}
            placeholder="What should this crew member do on each run?"
            style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 44 }}
          />
        </label>
        <div className="haru-bot-routine-row">
          <label style={{ ...BOT_FIELD_STYLE, flex: '1 1 120px' }}>
            <span style={BOT_LABEL_STYLE}>Every (minutes)</span>
            <input
              aria-label={`Routine interval minutes for ${bot.name}`}
              type="number"
              min={1}
              value={intervalMinutes}
              onChange={(event) => setIntervalMinutes(event.target.value)}
              style={BOT_INPUT_STYLE}
            />
          </label>
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Add routine for ${bot.name}`}
            disabled={!canCreate}
            onClick={() => { void createRoutine(); }}
          >
            <PhosphorIcon icon={PlusIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {creating ? 'Adding…' : 'Add routine'}
          </button>
        </div>
        <span className="haru-bot-hint">Name, prompt and an interval of at least 1 minute are required.</span>
      </div>
    </div>
  );
}

function fmtWhen(ms?: number | null): string {
  return ms ? fmtBotAge(ms, Date.now()) : 'unknown time';
}

function jsonText(value: unknown): string {
  if (typeof value === 'string') return value;
  if (value && typeof value === 'object' && 'json' in value) {
    const embedded = (value as { json?: unknown }).json;
    if (typeof embedded === 'string') return embedded;
  }
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

function journalEntryLabel(entry: CrewMemoryJournalEntry): string {
  const parse = (raw?: string | null): string | null => {
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as { key?: unknown; value?: unknown };
      if (parsed && typeof parsed === 'object') {
        if (typeof parsed.key === 'string' && parsed.key.trim()) return parsed.key;
        if (typeof parsed.value === 'string' && parsed.value.trim()) return parsed.value;
      }
    } catch {
      // fall through to the next label source
    }
    return null;
  };
  return parse(entry.after_json)
    || parse(entry.before_json)
    || entry.fact_id
    || entry.reason
    || entry.op
    || entry.id;
}

/** Per-crew memory facts, add/forget form and optional journal/undo view. */
function BotMemoryPanel({
  bot,
  onNotice,
}: {
  bot: BotProfile;
  onNotice: (message: string | null) => void;
}) {
  const [facts, setFacts] = useState<CrewMemoryFact[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [factKey, setFactKey] = useState('');
  const [factValue, setFactValue] = useState('');
  const [saving, setSaving] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [journalOpen, setJournalOpen] = useState(false);
  const [journal, setJournal] = useState<CrewMemoryJournalEntry[]>([]);
  const [journalLoading, setJournalLoading] = useState(false);
  const [journalError, setJournalError] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadFacts = useCallback(async () => {
    setLoading(true);
    try {
      const list = await crewMemoryList(bot.id);
      if (!alive.current) return;
      setFacts(Array.isArray(list) ? list : []);
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) {
        setLoading(false);
        setLoaded(true);
      }
    }
  }, [bot.id]);

  useEffect(() => {
    void loadFacts();
  }, [loadFacts]);

  const loadJournal = useCallback(async () => {
    setJournalLoading(true);
    try {
      const list = await crewMemoryJournal(bot.id, 30);
      if (!alive.current) return;
      setJournal(Array.isArray(list) ? list : []);
      setJournalError(null);
    } catch (e) {
      if (!alive.current) return;
      setJournalError(errorText(e));
    } finally {
      if (alive.current) setJournalLoading(false);
    }
  }, [bot.id]);

  useEffect(() => {
    if (!journalOpen) return;
    void loadJournal();
  }, [journalOpen, loadJournal]);

  const addFact = async () => {
    const key = factKey.trim();
    const value = factValue.trim();
    if (!key || !value || saving) return;
    setSaving(true);
    onNotice(null);
    try {
      await crewMemoryRemember({
        botId: bot.id,
        key,
        value,
        source: 'user',
        confidence: 1,
      });
      if (!alive.current) return;
      setFactKey('');
      setFactValue('');
      await loadFacts();
      if (journalOpen) await loadJournal();
    } catch (e) {
      onNotice(`Could not remember fact: ${errorText(e)}`);
    } finally {
      if (alive.current) setSaving(false);
    }
  };

  const forgetFact = async (fact: CrewMemoryFact) => {
    const id = fact.id || fact.key;
    if (!id || busyId) return;
    setBusyId(id);
    onNotice(null);
    try {
      await crewMemoryForget(bot.id, id);
      if (!alive.current) return;
      await loadFacts();
      if (journalOpen) await loadJournal();
    } catch (e) {
      onNotice(`Could not forget fact: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyId(null);
    }
  };

  const undoJournal = async (entry: CrewMemoryJournalEntry) => {
    const id = entry.id;
    if (!id || busyId) return;
    setBusyId(id);
    onNotice(null);
    try {
      await crewMemoryUndo(id);
      if (!alive.current) return;
      await loadFacts();
      await loadJournal();
      onNotice('Memory change undone.');
    } catch (e) {
      onNotice(`Could not undo memory change: ${errorText(e)}`);
    } finally {
      if (alive.current) setBusyId(null);
    }
  };

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Memory panel for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Memory</span>
        <GhostButton title={`Refresh memory for ${bot.name}`} onClick={() => { void loadFacts(); }}>
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      </div>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {loading && !loaded ? (
        <div className="haru-bot-empty">Loading memory…</div>
      ) : facts.length === 0 ? (
        <div className="haru-bot-empty">No facts remembered yet.</div>
      ) : (
        <ul className="haru-bot-fact-list" aria-label={`Memory facts for ${bot.name}`}>
          {facts.map((fact, index) => {
            const id = fact.id || fact.key || `fact-${index}`;
            const label = fact.key || '(untitled)';
            const verified = fact.verified === true;
            const provenance = fact.provenance || fact.source || 'unknown';
            return (
              <li key={id} className="haru-bot-fact">
                <div className="haru-bot-fact-head">
                  <span className="haru-bot-fact-key" title={label}>{label}</span>
                  <span className="haru-bot-status" data-tone={verified ? 'success' : 'muted'}>
                    {verified ? 'verified' : 'unverified'}
                  </span>
                  <span className="haru-bot-fact-source" title={`provenance: ${provenance}`}>{provenance}</span>
                  <span className="haru-bot-task-actions">
                    <GhostButton
                      title={`Forget memory fact ${label}`}
                      tone="error"
                      disabled={busyId !== null}
                      onClick={() => { void forgetFact(fact); }}
                    >
                      <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} color="currentColor" />
                    </GhostButton>
                  </span>
                </div>
                <div className="haru-bot-fact-value">{fact.value}</div>
              </li>
            );
          })}
        </ul>
      )}
      <div className="haru-bot-routine-form">
        <div className="haru-bot-fields">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Fact key</span>
            <input
              aria-label={`Memory key for ${bot.name}`}
              value={factKey}
              onChange={(event) => setFactKey(event.target.value)}
              placeholder="e.g. preferred test command"
              style={BOT_INPUT_STYLE}
            />
          </label>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Fact value</span>
            <input
              aria-label={`Memory value for ${bot.name}`}
              value={factValue}
              onChange={(event) => setFactValue(event.target.value)}
              placeholder="e.g. npm run test"
              style={BOT_INPUT_STYLE}
            />
          </label>
        </div>
        <div className="haru-bot-routine-row">
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Add memory fact for ${bot.name}`}
            disabled={saving || !factKey.trim() || !factValue.trim()}
            onClick={() => { void addFact(); }}
          >
            <PhosphorIcon icon={PlusIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {saving ? 'Adding…' : 'Add fact'}
          </button>
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Toggle memory journal for ${bot.name}`}
            aria-expanded={journalOpen}
            onClick={() => setJournalOpen((open) => !open)}
          >
            <PhosphorIcon icon={BookOpenIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {journalOpen ? 'Hide journal' : 'Journal'}
          </button>
        </div>
      </div>
      {journalOpen && (
        <div className="haru-bot-journal" role="region" aria-label={`Memory journal for ${bot.name}`}>
          {journalError && <div className="haru-bot-error" role="alert">{journalError}</div>}
          {journalLoading ? (
            <div className="haru-bot-empty">Loading journal…</div>
          ) : journal.length === 0 ? (
            <div className="haru-bot-empty">No memory changes yet.</div>
          ) : (
            <ul className="haru-bot-tasks">
              {journal.map((entry, index) => {
                const id = entry.id || `journal-${index}`;
                const action = entry.op || 'change';
                const label = journalEntryLabel(entry);
                return (
                  <li key={id} className="haru-bot-task">
                    <div className="haru-bot-task-head">
                      <span className="haru-bot-status">{action}</span>
                      <span className="haru-bot-task-prompt" title={label}>{label}</span>
                      <span className="haru-bot-task-actions">
                        <GhostButton
                          title={`Undo journal entry ${id}`}
                          disabled={busyId !== null}
                          onClick={() => { void undoJournal(entry); }}
                        >
                          <PhosphorIcon icon={ArrowCounterClockwiseIcon} size={11} strokeWidth={1.6} color="currentColor" />
                        </GhostButton>
                      </span>
                    </div>
                    <div className="haru-bot-task-meta">
                      <span>{fmtWhen(entry.created_at_ms)}</span>
                      {entry.reason && <><span>·</span><span>{entry.reason}</span></>}
                      {entry.source && <><span>·</span><span>{entry.source}</span></>}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

/** Crew rooms: create a room, view its messages and send as this crew member. */
function BotRoomsPanel({
  bot,
  allBots,
  onNotice,
}: {
  bot: BotProfile;
  allBots: BotProfile[];
  onNotice: (message: string | null) => void;
}) {
  const [rooms, setRooms] = useState<CrewRoom[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [roomName, setRoomName] = useState('');
  const [roomTopic, setRoomTopic] = useState('');
  const [memberIds, setMemberIds] = useState<string[]>([bot.id]);
  const [creating, setCreating] = useState(false);
  const [selectedRoomId, setSelectedRoomId] = useState<string | null>(null);
  const [messages, setMessages] = useState<CrewRoomMessage[]>([]);
  const [messagesLoading, setMessagesLoading] = useState(false);
  const [messagesError, setMessagesError] = useState<string | null>(null);
  const [messagesRevision, setMessagesRevision] = useState(0);
  const [content, setContent] = useState('');
  const [recipient, setRecipient] = useState('');
  const [wake, setWake] = useState(false);
  const [sending, setSending] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadRooms = useCallback(async () => {
    setLoading(true);
    try {
      const list = await crewRoomList(bot.dir);
      if (!alive.current) return;
      setRooms(Array.isArray(list) ? list : []);
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) {
        setLoading(false);
        setLoaded(true);
      }
    }
  }, [bot.dir]);

  useEffect(() => {
    void loadRooms();
  }, [loadRooms]);

  useEffect(() => {
    if (!selectedRoomId) {
      setMessages([]);
      setMessagesError(null);
      setMessagesLoading(false);
      return;
    }
    let cancelled = false;
    setMessagesLoading(true);
    setMessagesError(null);
    crewRoomMessages(selectedRoomId, 50)
      .then((list) => {
        if (cancelled) return;
        setMessages(Array.isArray(list) ? list : []);
      })
      .catch((e) => {
        if (cancelled) return;
        setMessagesError(errorText(e));
      })
      .finally(() => {
        if (!cancelled) setMessagesLoading(false);
      });
    return () => { cancelled = true; };
  }, [selectedRoomId, messagesRevision]);

  const botLabel = (id?: string | null): string => {
    if (!id) return 'room';
    return allBots.find((member) => member.id === id)?.name || id;
  };

  const toggleMember = (id: string) => {
    setMemberIds((current) => (
      current.includes(id) ? current.filter((value) => value !== id) : [...current, id]
    ));
  };

  const createRoom = async () => {
    const name = roomName.trim();
    if (!name || creating) return;
    setCreating(true);
    onNotice(null);
    try {
      await crewRoomCreate({
        name,
        topic: roomTopic.trim(),
        dir: bot.dir,
        memberBotIds: memberIds,
      });
      if (!alive.current) return;
      setRoomName('');
      setRoomTopic('');
      await loadRooms();
    } catch (e) {
      onNotice(`Could not create room: ${errorText(e)}`);
    } finally {
      if (alive.current) setCreating(false);
    }
  };

  const sendMessage = async () => {
    const body = content.trim();
    if (!selectedRoomId || !body || sending) return;
    setSending(true);
    onNotice(null);
    try {
      await crewMessageSend({
        roomId: selectedRoomId,
        fromBotId: bot.id,
        toBotId: recipient || null,
        content: body,
        wake,
      });
      if (!alive.current) return;
      setContent('');
      setMessagesRevision((value) => value + 1);
    } catch (e) {
      onNotice(`Could not send message: ${errorText(e)}`);
    } finally {
      if (alive.current) setSending(false);
    }
  };

  const selectedRoom = rooms.find((room) => room.id === selectedRoomId) ?? null;

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Rooms panel for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Rooms</span>
        <GhostButton title={`Refresh rooms for ${bot.name}`} onClick={() => { void loadRooms(); }}>
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      </div>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {loading && !loaded ? (
        <div className="haru-bot-empty">Loading rooms…</div>
      ) : rooms.length === 0 ? (
        <div className="haru-bot-empty">No rooms yet.</div>
      ) : (
        <ul className="haru-bot-tasks" aria-label={`Rooms for ${bot.name}`}>
          {rooms.map((room) => {
            const members = room.member_bot_ids ?? room.members ?? null;
            const selected = selectedRoomId === room.id;
            return (
              <li key={room.id}>
                <button
                  type="button"
                  className="haru-bot-room-btn"
                  aria-pressed={selected}
                  aria-label={`Open room ${room.name}`}
                  onClick={() => setSelectedRoomId(selected ? null : room.id)}
                >
                  <span className="haru-bot-room-name">{room.name}</span>
                  {room.topic && <span className="haru-bot-room-topic">{room.topic}</span>}
                  {members ? (
                    <span className="haru-bot-room-meta">
                      {members.length} member{members.length === 1 ? '' : 's'}
                      {members.length > 0 ? ` · ${members.map((id) => botLabel(id)).join(', ')}` : ''}
                    </span>
                  ) : room.dir ? (
                    <span className="haru-bot-room-meta">{basename(room.dir)}</span>
                  ) : null}
                </button>
              </li>
            );
          })}
        </ul>
      )}
      <div className="haru-bot-routine-form">
        <div className="haru-bot-fields">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Room name</span>
            <input
              aria-label={`Room name for ${bot.name}`}
              value={roomName}
              onChange={(event) => setRoomName(event.target.value)}
              placeholder="e.g. Release triage"
              style={BOT_INPUT_STYLE}
            />
          </label>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Topic (optional)</span>
            <input
              aria-label={`Room topic for ${bot.name}`}
              value={roomTopic}
              onChange={(event) => setRoomTopic(event.target.value)}
              placeholder="What is this room for?"
              style={BOT_INPUT_STYLE}
            />
          </label>
        </div>
        {allBots.length > 0 && (
          <div className="haru-bot-member-picks" role="group" aria-label={`Room members for ${bot.name}`}>
            {allBots.map((member) => (
              <label key={member.id} className="haru-bot-member-pick">
                <input
                  type="checkbox"
                  aria-label={`Include ${member.name} in room`}
                  checked={memberIds.includes(member.id)}
                  onChange={() => toggleMember(member.id)}
                />
                {member.name}
              </label>
            ))}
          </div>
        )}
        <div className="haru-bot-routine-row">
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Create room for ${bot.name}`}
            disabled={creating || !roomName.trim()}
            onClick={() => { void createRoom(); }}
          >
            <PhosphorIcon icon={PlusIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {creating ? 'Creating…' : 'Create room'}
          </button>
        </div>
      </div>
      {selectedRoom && (
        <div className="haru-bot-subsection" role="region" aria-label={`Messages in ${selectedRoom.name}`}>
          <div className="haru-bot-panel-head">
            <span className="haru-bot-panel-title">{selectedRoom.name} messages</span>
          </div>
          {messagesError && <div className="haru-bot-error" role="alert">{messagesError}</div>}
          {messagesLoading ? (
            <div className="haru-bot-empty">Loading messages…</div>
          ) : messages.length === 0 ? (
            <div className="haru-bot-empty">No messages yet.</div>
          ) : (
            <ul className="haru-bot-tasks">
              {messages.map((message, index) => {
                const from = message.from_bot_id ?? message.from ?? null;
                const to = message.to_bot_id ?? message.to ?? null;
                const fromLabel = message.from_name || botLabel(from);
                return (
                  <li key={message.id || `msg-${index}`} className="haru-bot-message">
                    <div className="haru-bot-message-head">
                      <span>{fromLabel}</span>
                      <span>→</span>
                      <span>{to ? botLabel(to) : 'room'}</span>
                      {message.kind && <span className="haru-bot-status">{message.kind}</span>}
                      {message.wake && <span className="haru-bot-status" data-tone="active">wake</span>}
                      <span>{fmtWhen(message.created_at_ms)}</span>
                    </div>
                    <div className="haru-bot-message-body">{message.content}</div>
                  </li>
                );
              })}
            </ul>
          )}
          <div className="haru-bot-routine-form">
            <label style={BOT_FIELD_STYLE}>
              <span style={BOT_LABEL_STYLE}>Send as {bot.name}</span>
              <textarea
                aria-label={`Message for room ${selectedRoom.name}`}
                rows={2}
                value={content}
                onChange={(event) => setContent(event.target.value)}
                placeholder="Write a message for the room…"
                style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 44 }}
              />
            </label>
            <div className="haru-bot-routine-row">
              <label style={{ ...BOT_FIELD_STYLE, flex: '1 1 140px' }}>
                <span style={BOT_LABEL_STYLE}>To</span>
                <select
                  aria-label={`Message recipient for ${bot.name}`}
                  value={recipient}
                  onChange={(event) => setRecipient(event.target.value)}
                  style={BOT_INPUT_STYLE}
                >
                  <option value="">Everyone in room</option>
                  {allBots
                    .filter((member) => member.id !== bot.id)
                    .map((member) => (
                      <option key={member.id} value={member.id}>{member.name}</option>
                    ))}
                </select>
              </label>
              <label className="haru-bot-check" style={{ flex: '0 0 auto' }}>
                <input
                  type="checkbox"
                  aria-label={`Wake recipient for ${bot.name}`}
                  checked={wake}
                  onChange={(event) => setWake(event.target.checked)}
                />
                <span style={BOT_LABEL_STYLE}>Wake</span>
              </label>
              <button
                type="button"
                className="haru-bot-add-routine"
                aria-label={`Send message as ${bot.name}`}
                disabled={sending || !content.trim()}
                onClick={() => { void sendMessage(); }}
              >
                <PhosphorIcon icon={PaperPlaneTiltIcon} size={11} strokeWidth={1.6} color="currentColor" />
                {sending ? 'Sending…' : 'Send'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** Crew artifacts: create a titled artifact and list this crew member's artifacts. */
function BotArtifactsPanel({
  bot,
  onNotice,
}: {
  bot: BotProfile;
  onNotice: (message: string | null) => void;
}) {
  const [artifacts, setArtifacts] = useState<CrewArtifact[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [title, setTitle] = useState('');
  const [kind, setKind] = useState('note');
  const [content, setContent] = useState('');
  const [creating, setCreating] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadArtifacts = useCallback(async () => {
    setLoading(true);
    try {
      const list = await crewArtifactList(bot.id, null, 50);
      if (!alive.current) return;
      setArtifacts(Array.isArray(list) ? list : []);
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) {
        setLoading(false);
        setLoaded(true);
      }
    }
  }, [bot.id]);

  useEffect(() => {
    void loadArtifacts();
  }, [loadArtifacts]);

  const createArtifact = async () => {
    const artifactTitle = title.trim();
    const artifactContent = content.trim();
    if (!artifactTitle || !artifactContent || creating) return;
    setCreating(true);
    onNotice(null);
    try {
      await crewArtifactCreate({
        botId: bot.id,
        roomId: null,
        title: artifactTitle,
        kind: kind.trim() || 'note',
        content: artifactContent,
        provenance: 'user',
      });
      if (!alive.current) return;
      setTitle('');
      setContent('');
      await loadArtifacts();
    } catch (e) {
      onNotice(`Could not create artifact: ${errorText(e)}`);
    } finally {
      if (alive.current) setCreating(false);
    }
  };

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Artifacts panel for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Artifacts</span>
        <GhostButton title={`Refresh artifacts for ${bot.name}`} onClick={() => { void loadArtifacts(); }}>
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      </div>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {loading && !loaded ? (
        <div className="haru-bot-empty">Loading artifacts…</div>
      ) : artifacts.length === 0 ? (
        <div className="haru-bot-empty">No artifacts yet.</div>
      ) : (
        <ul className="haru-bot-tasks" aria-label={`Artifacts for ${bot.name}`}>
          {artifacts.map((artifact, index) => (
            <li key={artifact.id || `artifact-${index}`} className="haru-bot-task">
              <div className="haru-bot-task-head">
                <span className="haru-bot-status">{artifact.kind || 'note'}</span>
                <span className="haru-bot-task-prompt" title={artifact.title}>{artifact.title}</span>
                <span className="haru-bot-fact-source">{artifact.provenance || 'manual'}</span>
              </div>
              <div className="haru-bot-task-meta">
                <span>{fmtWhen(artifact.created_at_ms)}</span>
              </div>
              <div className="haru-bot-artifact-body">{artifact.content}</div>
            </li>
          ))}
        </ul>
      )}
      <div className="haru-bot-routine-form">
        <div className="haru-bot-fields">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Title</span>
            <input
              aria-label={`Artifact title for ${bot.name}`}
              value={title}
              onChange={(event) => setTitle(event.target.value)}
              placeholder="e.g. Release checklist"
              style={BOT_INPUT_STYLE}
            />
          </label>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Kind</span>
            <input
              aria-label={`Artifact kind for ${bot.name}`}
              value={kind}
              onChange={(event) => setKind(event.target.value)}
              placeholder="note, report, file"
              style={BOT_INPUT_STYLE}
            />
          </label>
        </div>
        <label style={BOT_FIELD_STYLE}>
          <span style={BOT_LABEL_STYLE}>Content</span>
          <textarea
            aria-label={`Artifact content for ${bot.name}`}
            rows={3}
            value={content}
            onChange={(event) => setContent(event.target.value)}
            placeholder="Write the artifact content…"
            style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 60 }}
          />
        </label>
        <div className="haru-bot-routine-row">
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Add artifact for ${bot.name}`}
            disabled={creating || !title.trim() || !content.trim()}
            onClick={() => { void createArtifact(); }}
          >
            <PhosphorIcon icon={FileTextIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {creating ? 'Adding…' : 'Add artifact'}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Crew diagnostics: summary, issues and refresh. */
function BotDiagnosticsPanel({ bot }: { bot: BotProfile }) {
  const [diagnostics, setDiagnostics] = useState<CrewDiagnostics | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const loadDiagnostics = useCallback(async () => {
    setLoading(true);
    try {
      const result = await crewDiagnostics(bot.id);
      if (!alive.current) return;
      setDiagnostics(result ?? null);
      setError(null);
    } catch (e) {
      if (!alive.current) return;
      setError(errorText(e));
    } finally {
      if (alive.current) {
        setLoading(false);
        setLoaded(true);
      }
    }
  }, [bot.id]);

  useEffect(() => {
    void loadDiagnostics();
  }, [loadDiagnostics]);

  const issues = Array.isArray(diagnostics?.issues) ? diagnostics.issues : [];
  const ok = typeof diagnostics?.ok === 'boolean'
    ? diagnostics.ok
    : typeof diagnostics?.healthy === 'boolean'
      ? diagnostics.healthy
      : diagnostics
        ? issues.length === 0
          && diagnostics.dir_exists !== false
          && diagnostics.provider_available !== false
        : null;
  const summary = typeof diagnostics?.summary === 'string' && diagnostics.summary.trim()
    ? diagnostics.summary
    : (() => {
      const parts: string[] = [];
      if (typeof diagnostics?.provider_status === 'string' && diagnostics.provider_status.trim()) {
        parts.push(diagnostics.provider_status);
      }
      if (typeof diagnostics?.tasks_total === 'number') {
        parts.push(`${diagnostics.tasks_total} task${diagnostics.tasks_total === 1 ? '' : 's'}`);
      }
      if (typeof diagnostics?.memory_count === 'number') {
        parts.push(`${diagnostics.memory_count} fact${diagnostics.memory_count === 1 ? '' : 's'}`);
      }
      if (typeof diagnostics?.audit_count === 'number') {
        parts.push(`${diagnostics.audit_count} audit`);
      }
      if (typeof diagnostics?.dir_exists === 'boolean') {
        parts.push(diagnostics.dir_exists ? 'directory ok' : 'directory missing');
      }
      if (parts.length > 0) return parts.join(' · ');
      if (ok === true) return 'All checks passed.';
      if (issues.length > 0) return `${issues.length} issue${issues.length === 1 ? '' : 's'} found.`;
      return 'Diagnostics completed.';
    })();

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Diagnostics panel for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Diagnostics</span>
        <GhostButton
          title={`Refresh diagnostics for ${bot.name}`}
          disabled={loading}
          onClick={() => { void loadDiagnostics(); }}
        >
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
      </div>
      {error && <div className="haru-bot-error" role="alert">{error}</div>}
      {loading && !loaded ? (
        <div className="haru-bot-empty">Running diagnostics…</div>
      ) : (
        <>
          <div className="haru-bot-diagnostics-summary" role="status">
            {ok === true && <span className="haru-bot-status" data-tone="success">healthy</span>}
            {ok === false && <span className="haru-bot-status" data-tone="error">attention</span>}
            <span>{summary}</span>
          </div>
          {issues.length > 0 && (
            <ul className="haru-bot-tasks" aria-label={`Diagnostic issues for ${bot.name}`}>
              {issues.map((issue, index) => {
                const rawSeverity = typeof issue === 'string'
                  ? 'info'
                  : (issue.severity || issue.level || 'info');
                const severity = rawSeverity.toLowerCase();
                const tone = severity.startsWith('err') || severity === 'fail' || severity === 'critical'
                  ? 'error'
                  : severity.startsWith('warn')
                    ? 'warning'
                    : 'info';
                const message = typeof issue === 'string'
                  ? issue
                  : issue.message || issue.detail || issue.code || 'Issue';
                return (
                  <li key={`${index}-${message}`} className="haru-bot-issue" data-severity={tone}>
                    <span className="haru-bot-status">{rawSeverity}</span>
                    <span>{message}</span>
                  </li>
                );
              })}
            </ul>
          )}
        </>
      )}
    </div>
  );
}

/** Crew admin: sync to server, profile export/import and backup export/import. */
function BotAdminPanel({
  bot,
  onNotice,
  onReload,
}: {
  bot: BotProfile;
  onNotice: (message: string | null) => void;
  onReload: () => void;
}) {
  const [syncing, setSyncing] = useState(false);
  const [exportingProfile, setExportingProfile] = useState(false);
  const [importingProfile, setImportingProfile] = useState(false);
  const [exportingBackup, setExportingBackup] = useState(false);
  const [importingBackup, setImportingBackup] = useState(false);
  const [exportedProfile, setExportedProfile] = useState('');
  const [importProfileText, setImportProfileText] = useState('');
  const [backupText, setBackupText] = useState('');
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  const syncToServer = async () => {
    if (syncing) return;
    setSyncing(true);
    onNotice(null);
    try {
      const result = await crewSyncLocalBot(bot.id);
      if (!alive.current) return;
      const action = result && typeof result === 'object' && typeof result.action === 'string'
        ? result.action
        : null;
      if (action === 'created') {
        onNotice(`Saved '${bot.name}' to the server.`);
      } else if (action === 'updated') {
        onNotice(`Updated '${bot.name}' on the server.`);
      } else {
        onNotice(`Synced '${bot.name}' to the server.`);
      }
    } catch (e) {
      onNotice(`Could not sync '${bot.name}': ${errorText(e)}`);
    } finally {
      if (alive.current) setSyncing(false);
    }
  };

  const exportProfile = async () => {
    if (exportingProfile) return;
    setExportingProfile(true);
    onNotice(null);
    try {
      const result = await crewProfileExport(bot.id);
      if (!alive.current) return;
      const text = jsonText(result);
      setExportedProfile(text);
      const copied = await copyToClipboard(text);
      onNotice(copied
        ? `Copied profile JSON for '${bot.name}' to clipboard.`
        : `Exported profile JSON for '${bot.name}'. Copy it below.`);
    } catch (e) {
      onNotice(`Could not export profile: ${errorText(e)}`);
    } finally {
      if (alive.current) setExportingProfile(false);
    }
  };

  const importProfile = async () => {
    const raw = importProfileText.trim();
    if (!raw || importingProfile) return;
    onNotice(null);
    try {
      JSON.parse(raw);
    } catch (e) {
      onNotice(`Could not import profile: invalid JSON (${errorText(e)})`);
      return;
    }
    setImportingProfile(true);
    try {
      await crewProfileImport(raw, bot.dir);
      if (!alive.current) return;
      setImportProfileText('');
      onNotice(`Imported profile into '${bot.dir}'.`);
      onReload();
    } catch (e) {
      onNotice(`Could not import profile: ${errorText(e)}`);
    } finally {
      if (alive.current) setImportingProfile(false);
    }
  };

  const exportBackup = async () => {
    if (exportingBackup) return;
    setExportingBackup(true);
    onNotice(null);
    try {
      const result = await crewBackupExport();
      if (!alive.current) return;
      const text = jsonText(result);
      setBackupText(text);
      const copied = await copyToClipboard(text);
      onNotice(copied
        ? 'Copied backup JSON to clipboard.'
        : 'Exported backup JSON. Copy it below.');
    } catch (e) {
      onNotice(`Could not export backup: ${errorText(e)}`);
    } finally {
      if (alive.current) setExportingBackup(false);
    }
  };

  const importBackup = async () => {
    const raw = backupText.trim();
    if (!raw || importingBackup) return;
    onNotice(null);
    try {
      JSON.parse(raw);
    } catch (e) {
      onNotice(`Could not import backup: invalid JSON (${errorText(e)})`);
      return;
    }
    setImportingBackup(true);
    try {
      const imported = await crewBackupImport(raw);
      if (!alive.current) return;
      onNotice(typeof imported === 'number'
        ? `Imported ${imported} profile${imported === 1 ? '' : 's'} from backup.`
        : 'Imported backup.');
      onReload();
    } catch (e) {
      onNotice(`Could not import backup: ${errorText(e)}`);
    } finally {
      if (alive.current) setImportingBackup(false);
    }
  };

  return (
    <div className="haru-bot-panel" role="region" aria-label={`Admin panel for ${bot.name}`}>
      <div className="haru-bot-panel-head">
        <span className="haru-bot-panel-title">Admin</span>
      </div>
      <div className="haru-bot-admin-grid">
        <div className="haru-bot-admin-row">
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Sync ${bot.name} to server`}
            disabled={syncing}
            onClick={() => { void syncToServer(); }}
          >
            <PhosphorIcon icon={CloudArrowUpIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {syncing ? 'Syncing…' : 'Sync to server'}
          </button>
          <button
            type="button"
            className="haru-bot-add-routine"
            aria-label={`Export profile for ${bot.name}`}
            disabled={exportingProfile}
            onClick={() => { void exportProfile(); }}
          >
            <PhosphorIcon icon={DownloadSimpleIcon} size={11} strokeWidth={1.6} color="currentColor" />
            {exportingProfile ? 'Exporting…' : 'Export profile'}
          </button>
        </div>
        {exportedProfile && (
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Exported profile JSON</span>
            <textarea
              aria-label={`Exported profile JSON for ${bot.name}`}
              className="haru-bot-json-area"
              rows={3}
              readOnly
              value={exportedProfile}
              style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 60 }}
            />
          </label>
        )}
        <div className="haru-bot-routine-form">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Import profile JSON</span>
            <textarea
              aria-label={`Import profile JSON for ${bot.name}`}
              className="haru-bot-json-area"
              rows={2}
              value={importProfileText}
              onChange={(event) => setImportProfileText(event.target.value)}
              placeholder="Paste a crew profile JSON here…"
              style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 48 }}
            />
          </label>
          <div className="haru-bot-admin-row">
            <button
              type="button"
              className="haru-bot-add-routine"
              aria-label={`Import profile for ${bot.name}`}
              disabled={importingProfile || !importProfileText.trim()}
              onClick={() => { void importProfile(); }}
            >
              <PhosphorIcon icon={UploadSimpleIcon} size={11} strokeWidth={1.6} color="currentColor" />
              {importingProfile ? 'Importing…' : 'Import profile'}
            </button>
          </div>
        </div>
        <div className="haru-bot-routine-form">
          <div className="haru-bot-admin-row">
            <button
              type="button"
              className="haru-bot-add-routine"
              aria-label={`Export backup for ${bot.name}`}
              disabled={exportingBackup}
              onClick={() => { void exportBackup(); }}
            >
              <PhosphorIcon icon={DownloadSimpleIcon} size={11} strokeWidth={1.6} color="currentColor" />
              {exportingBackup ? 'Exporting…' : 'Export backup'}
            </button>
            <button
              type="button"
              className="haru-bot-add-routine"
              aria-label={`Import backup for ${bot.name}`}
              disabled={importingBackup || !backupText.trim()}
              onClick={() => { void importBackup(); }}
            >
              <PhosphorIcon icon={UploadSimpleIcon} size={11} strokeWidth={1.6} color="currentColor" />
              {importingBackup ? 'Importing…' : 'Import backup'}
            </button>
          </div>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Backup JSON</span>
            <textarea
              aria-label={`Backup JSON for ${bot.name}`}
              className="haru-bot-json-area"
              rows={2}
              value={backupText}
              onChange={(event) => setBackupText(event.target.value)}
              placeholder="Backup JSON appears here after export, or paste one to import."
              style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 48 }}
            />
          </label>
        </div>
      </div>
    </div>
  );
}

/**
 * Persistent bots: saved personas with a fixed provider/model and one thread.
 *
 * All of this state is local to the section: the panel only mirrors the list
 * length into the tab badge and lends its notice slot for action errors, so the
 * Runs/Pipelines/World sections are untouched by this addition.
 */
export function BotsPanel({
  projectPath,
  onCountChange,
  onNotice,
  initialCreate = false,
  onFormChange,
  initialRunId = null,
  onBotsChange,
  onOpenThread,
  onOpenProviderSettings,
  runningThreadIds,
}: {
  projectPath: string;
  onCountChange?: (count: number) => void;
  onNotice: (message: string | null) => void;
  initialCreate?: boolean;
  onFormChange?: (open: boolean) => void;
  initialRunId?: string | null;
  onBotsChange?: (bots: BotProfile[]) => void;
  onOpenProviderSettings?: () => void;
  runningThreadIds?: ReadonlySet<string>;
  onOpenThread?: (threadId: string, dir: string) => void;
}) {
  const [bots, setBots] = useState<BotProfile[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);

  const currentProvider = useStore((s) => s.profile?.aiEditApiProvider?.trim() || 'openai');
  const currentModel = useStore((s) => s.profile?.aiModel?.trim());
  const [providers, setProviders] = useState<ProviderInfo[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [revision, setRevision] = useState(0);
  const [snapshot, setSnapshot] = useState(true);

  const [formOpen, setFormOpen] = useState(initialCreate);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [avatar, setAvatar] = useState(crewPurpleAvatars[0].id);
  const showForm = (open: boolean) => {
    setFormOpen(open);
    onFormChange?.(open);
  };
  const [name, setName] = useState('');
  const [persona, setPersona] = useState('');
  const [kind, setKind] = useState<string>('general');
  const [provider, setProvider] = useState('');
  const [model, setModel] = useState('');
  const [models, setModels] = useState<ProviderModelListResponse['models'] | null>(null);
  const selected = providers?.find((row) => row.provider === (snapshot ? currentProvider : provider));
  const usable = selected && providerIsUsable(selected);
  const pinnedModel = snapshot
    ? currentModel || selected?.model?.trim() || selected?.default_model?.trim()
    : models?.find((row) => row.id === model)?.id ?? (editingId && model ? model : undefined);
  const [dir, setDir] = useState(projectPath);
  const [maxTurns, setMaxTurns] = useState('');
  const [memoryEnabled, setMemoryEnabled] = useState(false);
  const [memoryNotes, setMemoryNotes] = useState('');
  const [permissionLevel, setPermissionLevel] = useState<BotPermissionLevel>('ask');
  const [allowedTools, setAllowedTools] = useState('');
  const [deniedTools, setDeniedTools] = useState('');
  const [creating, setCreating] = useState(false);

  const [runOpenId, setRunOpenId] = useState(initialRunId);
  const [runTask, setRunTask] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [botPanels, setBotPanels] = useState<Record<string, BotPanelTab | null>>({});
  const [tasksRevision, setTasksRevision] = useState(0);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const list = await botList();
      setBots(list);
      setLoaded(true);
      onCountChange?.(list.length);
      onBotsChange?.(list);
    } catch (e) {
      onNotice(`Could not load crew: ${errorText(e)}`);
    } finally {
      setLoading(false);
    }
  }, [onCountChange, onNotice, onBotsChange]);

  useEffect(() => {
    void load();
  }, [load]);

  // The directory field follows the open project until the person edits it.
  useEffect(() => {
    setDir((current) => current || projectPath);
  }, [projectPath]);

  const refreshProviders = useCallback(() => {
    setProviders(null);
    setFailed(false);
    setRevision((value) => value + 1);
  }, []);

  useEffect(() => {
    if (!formOpen) return;
    let cancelled = false;
    window.addEventListener('haru:provider-models-invalidated', refreshProviders);
    providerList().then((rows) => {
      if (!cancelled) setProviders(rows.filter((row) => row.has_key));
    }).catch(() => {
      if (!cancelled) setFailed(true);
    });
    return () => {
      cancelled = true;
      window.removeEventListener('haru:provider-models-invalidated', refreshProviders);
    };
  }, [formOpen, revision, refreshProviders]);

  // Discovery is read-only: never change the composer's profile or provider defaults.
  useEffect(() => {
    if (!formOpen || snapshot || !usable) {
      setModels(null);
      return;
    }
    let cancelled = false;
    providerListModels(provider, { force: revision > 0 }).then((response) => {
      if (cancelled) return;
      const available = response.source !== 'error' && response.source !== 'unavailable'
        && providerIsUsable({ ...response, has_key: true });
      setModels(available ? filterModelsForProvider(provider, response.models)
        .filter((row) => !unsupportedModelReason(row)) : []);
    }).catch(() => {
      if (!cancelled) setModels([]);
    });
    return () => { cancelled = true; };
  }, [formOpen, snapshot, usable, provider, revision]);

  const openProviderSettings = () => {
    onOpenProviderSettings?.();
    requestSettingsTab('providers');
    useAgentWindowStore.getState().setSettingsOpen(true);
    window.dispatchEvent(new CustomEvent('haru:open-settings'));
  };

  const resetForm = () => {
    setEditingId(null);
    setAvatar(crewPurpleAvatars[0].id);
    setName('');
    setPersona('');
    setKind('general');
    setSnapshot(true);
    setProvider('');
    setModel('');
    setModels(null);
    setDir(projectPath);
    setMaxTurns('');
    setMemoryEnabled(false);
    setMemoryNotes('');
    setPermissionLevel('ask');
    setAllowedTools('');
    setDeniedTools('');
  };

  const openCreateForm = () => {
    resetForm();
    setProviders(null);
    setFailed(false);
    showForm(true);
  };

  const startEdit = (bot: BotProfile) => {
    setEditingId(bot.id);
    setName(bot.name);
    setPersona(bot.persona ?? '');
    setKind(bot.kind || 'general');
    if (bot.provider) {
      setSnapshot(false);
      setProvider(bot.provider);
      setModel(bot.model ?? '');
    } else {
      setSnapshot(true);
      setProvider('');
      setModel('');
    }
    setModels(null);
    setDir(bot.dir || projectPath);
    setMaxTurns(bot.max_turns != null ? String(bot.max_turns) : '');
    setAvatar(normalizeCrewAvatar(bot.avatar));
    setMemoryEnabled(Boolean(bot.memory_enabled));
    setMemoryNotes(bot.memory_notes ?? '');
    setPermissionLevel(normalizePermissionLevel(bot.permission_level));
    setAllowedTools((bot.allowed_tools ?? []).join(', '));
    setDeniedTools((bot.denied_tools ?? []).join(', '));
    setProviders(null);
    setFailed(false);
    showForm(true);
  };

  const closeForm = () => {
    if (editingId) resetForm();
    showForm(false);
  };

  const updateAvatar = async (bot: BotProfile, choice: string) => {
    onNotice(null);
    try {
      await botUpdate(bot.id, { avatar: choice });
      await load();
    } catch (e) {
      onNotice(`Could not update avatar for '${bot.name}': ${errorText(e)}`);
    }
  };

  const submitBot = async () => {
    const trimmedName = name.trim();
    if (!trimmedName || creating || !selected || !usable || !pinnedModel || !dir.trim()) return;
    setCreating(true);
    onNotice(null);
    const turns = maxTurns.trim() ? Number(maxTurns) : null;
    const fields = {
      name: trimmedName,
      persona: persona.trim(),
      kind,
      provider: selected.provider,
      model: pinnedModel,
      dir: dir.trim(),
      max_turns: turns !== null && Number.isFinite(turns) ? turns : null,
      avatar,
      memory_enabled: memoryEnabled,
      memory_notes: memoryNotes.trim(),
      permission_level: permissionLevel,
      allowed_tools: parseToolList(allowedTools),
      denied_tools: parseToolList(deniedTools),
    };
    try {
      if (editingId) {
        await botUpdate(editingId, fields);
      } else {
        await botCreate(fields);
      }
      resetForm();
      showForm(false);
      await load();
    } catch (e) {
      onNotice(editingId
        ? `Could not update the crew member: ${errorText(e)}`
        : `Could not create the crew member: ${errorText(e)}`);
    } finally {
      setCreating(false);
    }
  };

  const runBot = async (bot: BotProfile) => {
    const task = runTask.trim();
    if (!task || busyId) return;
    setBusyId(bot.id);
    onNotice(null);
    try {
      const result = await botRun(bot.id, task);
      setRunTask('');
      setRunOpenId(null);
      setTasksRevision((value) => value + 1);
      onNotice(`Crew member '${bot.name}' running — thread ${result.thread_id}`);
      await load();
    } catch (e) {
      onNotice(`Could not run '${bot.name}': ${errorText(e)}`);
    } finally {
      setBusyId(null);
    }
  };

  const toggleBot = async (bot: BotProfile) => {
    if (busyId) return;
    setBusyId(bot.id);
    onNotice(null);
    try {
      await botUpdate(bot.id, { enabled: !bot.enabled });
      await load();
    } catch (e) {
      onNotice(`Could not ${bot.enabled ? 'disable' : 'enable'} '${bot.name}': ${errorText(e)}`);
    } finally {
      setBusyId(null);
    }
  };

  const deleteBot = async (bot: BotProfile) => {
    if (busyId) return;
    if (!window.confirm(`Delete crew member '${bot.name}'? This cannot be undone.`)) return;
    setBusyId(bot.id);
    onNotice(null);
    try {
      await botDelete(bot.id);
      if (runOpenId === bot.id) setRunOpenId(null);
      await load();
    } catch (e) {
      onNotice(`Could not delete '${bot.name}': ${errorText(e)}`);
    } finally {
      setBusyId(null);
    }
  };

  /** Hand the bot's thread to the ADE, then raise its window. */
  const openBotInAde = (bot: BotProfile) => {
    if (!bot.thread_id) return;
    if (onOpenThread) return onOpenThread(bot.thread_id, bot.dir);
    // Queued cross-window delivery: works whether the ADE is already open
    // or freshly created (pending handoff key covers the cold-boot race).
    void openBotThreadInAgent({ threadId: bot.thread_id, dir: bot.dir });
  };

  const toggleBotPanel = (botId: string, panel: BotPanelTab) => {
    setBotPanels((current) => ({
      ...current,
      [botId]: current[botId] === panel ? null : panel,
    }));
  };

  const providerStatus = failed ? 'Could not load desktop providers.'
    : !providers ? 'Loading desktop providers…'
    : !providers.length ? 'Connect a provider in Settings to create a crew member.'
    : snapshot && (!usable || !pinnedModel) ? 'Current setup unavailable. Choose a linked provider or check Settings.'
    : snapshot ? `${currentProvider} · ${pinnedModel}`
    : !providers.some(providerIsUsable) ? 'No linked providers are available. Check Settings.'
    : !provider ? 'Choose a linked desktop provider.'
    : !usable ? 'This provider is unavailable. Check Settings.'
    : !models ? 'Loading models…'
    : !models.length ? 'No runnable models found. Refresh or check Settings.'
    : 'This choice applies only to this crew member.';

  return (
    <div style={{ display: 'flex', flexDirection: 'column', flex: 1, minHeight: 0 }}>
      {!formOpen && <div style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '0 8px 6px', flexShrink: 0 }}>
        <GhostButton title="Refresh crew" onClick={() => { void load(); }}>
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
        </GhostButton>
        <GhostButton
          title="New crew member"
          onClick={openCreateForm}
        >
          <PhosphorIcon icon={PlusIcon} size={11} strokeWidth={1.6} color="currentColor" />
          New crew
        </GhostButton>
      </div>}

      {formOpen && (
        <form
          aria-label={editingId ? 'Edit crew member' : 'New crew member'}
          onSubmit={(event) => {
            event.preventDefault();
            void submitBot();
          }}
          className="haru-bot-form"
        >
          <div className="haru-bot-crew" role="group" aria-label="Choose an avatar">
            {crewPurpleAvatars.map((option) => (
              <button
                type="button"
                key={option.id}
                aria-label={option.label}
                title={`${option.label} avatar`}
                aria-pressed={avatar === option.id}
                onClick={() => setAvatar(option.id)}
              >
                <img alt="" width={104} height={104} src={avatarImageSrc(option.id)} />
                {option.label}
              </button>
            ))}
          </div>
          <div className="haru-bot-fields">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Name</span>
            <input
              aria-label="Crew member name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="e.g. Code reviewer"
              style={BOT_INPUT_STYLE}
            />
          </label>
            <label style={BOT_FIELD_STYLE}>
              <span style={BOT_LABEL_STYLE}>Role</span>
              <select
                aria-label="Crew member role"
                value={kind}
                onChange={(event) => setKind(event.target.value)}
                style={BOT_INPUT_STYLE}
              >
                {kind && !(BOT_KINDS as readonly string[]).includes(kind) && (
                  <option value={kind}>{kind}</option>
                )}
                {BOT_KINDS.map((value) => (
                  <option key={value} value={value}>
                    {{general: 'General', research: 'Research', edit: 'Editing', verify: 'Verification', pr: 'Pull requests', bug: 'Bug fixes'}[value]}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Instructions</span>
            <textarea aria-label="Crew member instructions" rows={3} value={persona}
              onChange={(event) => setPersona(event.target.value)}
              placeholder="What should this bot do? Describe its goals and how it should work."
              style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 60 }} />
          </label>
          <div className="haru-bot-provider">
            <label style={BOT_FIELD_STYLE}>
              <span style={BOT_LABEL_STYLE}>Model source</span>
              <select aria-label="Crew member provider setup" value={snapshot ? 'current' : 'linked'}
                onChange={(event) => { setSnapshot(event.target.value === 'current'); setModel(''); setModels(null); }} style={BOT_INPUT_STYLE}>
                <option value="current">Use current model</option>
                <option value="linked">Choose a linked provider</option>
              </select>
            </label>
          {!snapshot && (
            <div className="haru-bot-fields">
              <label style={BOT_FIELD_STYLE}>
                <span style={BOT_LABEL_STYLE}>Linked desktop provider</span>
                <select aria-label="Crew member provider" value={provider} style={BOT_INPUT_STYLE}
                  onChange={(event) => { setProvider(event.target.value); setModel(''); setModels(null); }}>
                  <option value="">Choose provider</option>
                  {providers?.map((row) => (
                    <option key={row.provider} value={row.provider} disabled={!providerIsUsable(row)}>
                      {row.name ? `${row.name} (${row.provider})` : row.provider}
                      {!providerIsUsable(row) && ' — unavailable'}
                    </option>
                  ))}
                </select>
              </label>
              <label style={BOT_FIELD_STYLE}>
                <span style={BOT_LABEL_STYLE}>Model</span>
                <select aria-label="Crew member model" value={model} disabled={!usable || !models?.length}
                  onChange={(event) => setModel(event.target.value)} style={BOT_INPUT_STYLE}>
                  <option value="">Choose model</option>
                  {models?.map((row) => (
                    <option key={row.id} value={row.id}>{row.name && row.name !== row.id ? `${row.name} (${row.id})` : row.id}</option>
                  ))}
                </select>
              </label>
            </div>
          )}
          <span role="status" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflowWrap: 'anywhere' }}>
            {providerStatus}
          </span>
          {(!usable || !pinnedModel || !snapshot) && <div className="haru-bot-links">
            <button type="button" onClick={openProviderSettings}>Provider settings</button>
            <button type="button" onClick={refreshProviders}>Refresh</button>
          </div>}
          </div>
          <details open={Boolean(editingId)}>
          <summary>Memory &amp; permissions</summary>
          <div className="haru-bot-stack">
            <label className="haru-bot-check">
              <input
                type="checkbox"
                aria-label="Crew member memory enabled"
                checked={memoryEnabled}
                onChange={(event) => setMemoryEnabled(event.target.checked)}
              />
              <span style={BOT_LABEL_STYLE}>Enable memory</span>
            </label>
            <label style={BOT_FIELD_STYLE}>
              <span style={BOT_LABEL_STYLE}>Memory notes</span>
              <textarea
                aria-label="Crew member memory notes"
                rows={2}
                value={memoryNotes}
                onChange={(event) => setMemoryNotes(event.target.value)}
                placeholder="Notes this crew should remember across runs."
                style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 48 }}
              />
            </label>
            <label style={BOT_FIELD_STYLE}>
              <span style={BOT_LABEL_STYLE}>Permission level</span>
              <select
                aria-label="Crew member permission level"
                value={permissionLevel}
                onChange={(event) => setPermissionLevel(normalizePermissionLevel(event.target.value))}
                style={BOT_INPUT_STYLE}
              >
                {BOT_PERMISSION_OPTIONS.map((option) => (
                  <option key={option.value} value={option.value}>{option.label}</option>
                ))}
              </select>
            </label>
            <div className="haru-bot-fields">
              <label style={BOT_FIELD_STYLE}>
                <span style={BOT_LABEL_STYLE}>Allowed tools</span>
                <textarea
                  aria-label="Crew member allowed tools"
                  rows={2}
                  value={allowedTools}
                  onChange={(event) => setAllowedTools(event.target.value)}
                  placeholder="read_file, write_to_file"
                  style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 44 }}
                />
              </label>
              <label style={BOT_FIELD_STYLE}>
                <span style={BOT_LABEL_STYLE}>Denied tools</span>
                <textarea
                  aria-label="Crew member denied tools"
                  rows={2}
                  value={deniedTools}
                  onChange={(event) => setDeniedTools(event.target.value)}
                  placeholder="run_command"
                  style={{ ...BOT_INPUT_STYLE, resize: 'vertical', minHeight: 44 }}
                />
              </label>
            </div>
            <span className="haru-bot-hint">Tool names are comma or new-line separated. Leave empty for no restriction.</span>
          </div>
          </details>
          <details open={!projectPath}>
          <summary>Workspace &amp; limits</summary>
          <div className="haru-bot-fields">
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Project directory</span>
            <input
              aria-label="Crew member directory"
              value={dir}
              onChange={(event) => setDir(event.target.value)}
              placeholder="C:\work\project"
              style={BOT_INPUT_STYLE}
            />
          </label>
          <label style={BOT_FIELD_STYLE}>
            <span style={BOT_LABEL_STYLE}>Max turns (optional)</span>
            <input
              aria-label="Crew member max turns"
              type="number"
              min={1}
              value={maxTurns}
              onChange={(event) => setMaxTurns(event.target.value)}
              placeholder="Unlimited"
              style={BOT_INPUT_STYLE}
            />
          </label>
          </div>
          </details>
          <footer>
            <button type="button" disabled={creating} onClick={closeForm}>Cancel</button>
            <button type="submit" disabled={creating || !name.trim() || !dir.trim() || !usable || !pinnedModel}>
              {creating ? (editingId ? 'Saving…' : 'Creating…') : (editingId ? 'Save changes' : 'Create crew member')}
            </button>
          </footer>
        </form>
      )}

      {formOpen ? null : !loaded ? (
        loading ? (
          <StateBlock
            busy
            icon={<PhosphorIcon icon={RobotIcon} size={30} strokeWidth={1.3} color="currentColor" />}
            sentence="Reading crew…"
          />
        ) : (
          <StateBlock
            tone="error"
            icon={<PhosphorIcon icon={AlertCircleIcon} size={30} strokeWidth={1.3} color="currentColor" />}
            sentence="Crew could not be loaded."
            action={
              <GhostButton title="Retry loading crew" tone="accent" onClick={() => { void load(); }}>
                <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                Retry
              </GhostButton>
            }
          />
        )
      ) : bots.length === 0 ? (
        <StateBlock
          icon={<BotAvatar id="empty" size={128} />}
          sentence="No crew members yet. Create one with a fixed provider, model and persona on this device."
        />
      ) : (
        <div className="haru-agents-list">
          {bots.map((bot) => (
            <div
              key={bot.id}
              style={{ display: 'flex', flexDirection: 'column', gap: 2, padding: '6px 8px', borderRadius: 8, transition: 'background 0.12s' }}
              onMouseEnter={(event) => { event.currentTarget.style.background = 'var(--bg-hover)'; }}
              onMouseLeave={(event) => { event.currentTarget.style.background = 'transparent'; }}
            >
              <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                <BotAvatar id={bot.id} avatar={bot.avatar} editName={bot.name} size={76} running={bot.thread_id !== null && runningThreadIds?.has(bot.thread_id)} onChange={(choice) => { void updateAvatar(bot, choice); }} />
                <span
                  style={{
                    fontWeight: 600,
                    fontSize: 'var(--font-xs)',
                    color: bot.enabled ? 'var(--text-main)' : 'var(--text-dim)',
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap',
                  }}
                >
                  {bot.name}
                </span>
                <span
                  style={{
                    flexShrink: 0,
                    padding: '0 5px',
                    borderRadius: 4,
                    background: 'var(--overlay-active)',
                    color: 'var(--text-muted)',
                    fontFamily: FONTS.mono,
                    fontSize: 'var(--font-3xs)',
                  }}
                >
                  {bot.kind}
                </span>
                <span
                  style={{
                    minWidth: 0,
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap',
                    fontFamily: FONTS.mono,
                    fontSize: 'var(--font-3xs)',
                    color: 'var(--text-dim)',
                  }}
                >
                  {bot.provider ? `${bot.provider}${bot.model ? ` · ${bot.model}` : ''}` : 'session default'}
                </span>
                <span style={{ marginLeft: 'auto', display: 'flex', alignItems: 'center', gap: 4, flexShrink: 0 }}>
                  <GhostButton
                    title={`Run ${bot.name}`}
                    disabled={busyId === bot.id}
                    onClick={() => {
                      setRunOpenId(runOpenId === bot.id ? null : bot.id);
                      setRunTask('');
                    }}
                  >
                    <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                  <GhostButton
                    title={`Edit ${bot.name}`}
                    disabled={busyId === bot.id}
                    onClick={() => startEdit(bot)}
                  >
                    <PhosphorIcon icon={PencilSimpleLineIcon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                  {bot.thread_id && (
                    <GhostButton title={`Open ${bot.name} in Aleph`} onClick={() => openBotInAde(bot)}>
                      <PhosphorIcon icon={ArrowUpRight01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                    </GhostButton>
                  )}
                  <GhostButton
                    title={`${bot.enabled ? 'Disable' : 'Enable'} ${bot.name}`}
                    disabled={busyId === bot.id}
                    onClick={() => { void toggleBot(bot); }}
                  >
                    <PhosphorIcon
                      icon={PowerIcon}
                      size={11}
                      strokeWidth={1.6}
                      color={bot.enabled ? 'var(--success)' : 'currentColor'}
                    />
                  </GhostButton>
                  <GhostButton
                    title={`Delete ${bot.name}`}
                    tone="error"
                    disabled={busyId === bot.id}
                    onClick={() => { void deleteBot(bot); }}
                  >
                    <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                </span>
              </div>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 6,
                  minWidth: 0,
                  fontFamily: FONTS.mono,
                  fontSize: 'var(--font-3xs)',
                  color: 'var(--text-dim)',
                }}
              >
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={bot.dir}>
                  {basename(bot.dir) || 'no directory'}
                </span>
                <span>·</span>
                <span style={{ flexShrink: 0 }}>
                  {bot.last_run_at_ms ? `last run ${fmtBotAge(bot.last_run_at_ms, Date.now())}` : 'never run'}
                </span>
                <span>·</span>
                <span style={{ flexShrink: 0, color: bot.enabled ? 'var(--success)' : 'var(--text-dim)' }}>
                  {bot.enabled ? 'enabled' : 'disabled'}
                </span>
                {bot.thread_id && (
                  <span
                    style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                    title={bot.thread_id}
                  >
                    · thread {bot.thread_id}
                  </span>
                )}
              </div>
              <div className="haru-bot-row-toggles" role="group" aria-label={`Panels for ${bot.name}`}>
                {BOT_PANEL_TABS.map((tab) => {
                  const active = botPanels[bot.id] === tab.id;
                  return (
                    <button
                      key={tab.id}
                      type="button"
                      className="haru-bot-toggle"
                      aria-expanded={active}
                      aria-label={`${tab.label} for ${bot.name}`}
                      onClick={() => toggleBotPanel(bot.id, tab.id)}
                    >
                      <PhosphorIcon
                        icon={CaretDownIcon}
                        size={10}
                        strokeWidth={1.8}
                        color="currentColor"
                        style={{ transform: active ? 'rotate(0deg)' : 'rotate(-90deg)', transition: 'transform 0.12s ease' }}
                      />
                      {tab.label}
                    </button>
                  );
                })}
              </div>
              <BotActivityPanel
                bot={bot}
                open={botPanels[bot.id] === 'activity'}
                refreshKey={tasksRevision}
                onNotice={onNotice}
                onChanged={() => { void load(); }}
              />
              {botPanels[bot.id] === 'routines' && (
                <BotRoutinesPanel bot={bot} onNotice={onNotice} />
              )}
              {botPanels[bot.id] === 'memory' && (
                <BotMemoryPanel bot={bot} onNotice={onNotice} />
              )}
              {botPanels[bot.id] === 'rooms' && (
                <BotRoomsPanel bot={bot} allBots={bots} onNotice={onNotice} />
              )}
              {botPanels[bot.id] === 'artifacts' && (
                <BotArtifactsPanel bot={bot} onNotice={onNotice} />
              )}
              {botPanels[bot.id] === 'diagnostics' && (
                <BotDiagnosticsPanel bot={bot} />
              )}
              {botPanels[bot.id] === 'admin' && (
                <BotAdminPanel bot={bot} onNotice={onNotice} onReload={() => { void load(); }} />
              )}
              {runOpenId === bot.id && (
                <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 4 }}>
                  <input
                    aria-label={`Task for ${bot.name}`}
                    value={runTask}
                    onChange={(event) => setRunTask(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') {
                        event.preventDefault();
                        void runBot(bot);
                      }
                    }}
                    placeholder="What should this bot do?"
                    style={{ ...BOT_INPUT_STYLE, flex: 1 }}
                  />
                  <GhostButton
                    title="Start this crew run"
                    tone="accent"
                    disabled={busyId === bot.id || !runTask.trim()}
                    onClick={() => { void runBot(bot); }}
                  >
                    <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.6} color="currentColor" />
                    Run
                  </GhostButton>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

// -- Panel -------------------------------------------------------------------

export default function AgentPanel({ onClose }: { onClose: () => void }) {
  const runs = useAgentRunStore((s) => s.runs);
  const dags = useAgentRunStore((s) => s.dags);
  const ready = useAgentRunStore((s) => s.ready);
  const clearFinished = useAgentRunStore((s) => s.clearFinished);
  const cancelDag = useAgentRunStore((s) => s.cancelDag);
  const refreshProject = useAgentRunStore((s) => s.refreshProject);

  const worldSessions = useWorldStore((s) => s.sessions);
  const worldDags = useWorldStore((s) => s.dags);
  const worldDir = useWorldStore((s) => s.activeDir);
  const worldRefresh = useWorldStore((s) => s.refresh);

  const projectPath = useHaruStore((s) => s.currentProject?.path) ?? '';
  const projectName = useHaruStore((s) => s.currentProject?.name) ?? basename(projectPath);

  const [section, setSection] = useState<Section>('runs');
  const [selected, setSelected] = useState<{ kind: 'run' | 'dag'; id: string } | null>(null);
  // Bots own their state inside `BotsPanel`; the panel only mirrors the list
  // length into the tab badge.
  const [botCount, setBotCount] = useState(0);
  // `fatalError` replaces the list (a refresh could not reach the backend);
  // `notice` is an inline, dismissible report from a single failed action so a
  // failed abort never hides the list the user was reading.
  const [fatalError, setFatalError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // The console is project-scoped. `runs`/`dags` accumulate across projects in
  // this window, so showing them all here made a previous project's history
  // look like this project's activity.
  const projectRuns = useMemo(
    () => runs.filter((run) => runMatchesProject(run.dir, projectPath)),
    [runs, projectPath],
  );
  const projectDags = useMemo(
    () => dags.filter((dag) => runMatchesProject(dag.dir, projectPath)),
    [dags, projectPath],
  );
  const hiddenScopeCount = runs.length - projectRuns.length + (dags.length - projectDags.length);

  // Live means "a run this window observed". Durable `Running` rows rehydrated
  // from SQLite are stale by construction until an event re-confirms them.
  const liveRuns = useMemo(() => projectRuns.filter(isConfirmedLiveRun), [projectRuns]);
  const staleRuns = useMemo(() => projectRuns.filter(isStaleAgentRun), [projectRuns]);
  const liveDags = useMemo(() => projectDags.filter((d) => isActiveDag(d.status)), [projectDags]);

  const orderedRuns = useMemo(() => {
    const rank = (run: AgentRun) => (isConfirmedLiveRun(run) ? 0 : isStaleAgentRun(run) ? 1 : 2);
    return [...projectRuns].sort((a, b) => rank(a) - rank(b) || b.startedAt - a.startedAt);
  }, [projectRuns]);
  const orderedDags = useMemo(
    () => [...projectDags].sort((a, b) => b.startedAt - a.startedAt),
    [projectDags],
  );

  const worldSessionList = useMemo(
    () => Object.values(worldSessions).sort((a, b) => {
      const la = isLiveWorldStatus(str(a.status)) ? 0 : 1;
      const lb = isLiveWorldStatus(str(b.status)) ? 0 : 1;
      if (la !== lb) return la - lb;
      return num(b.started_at_ms) - num(a.started_at_ms);
    }),
    [worldSessions],
  );
  const worldDagList = useMemo(
    () => Object.values(worldDags).sort((a, b) => num(b.started_at_ms) - num(a.started_at_ms)),
    [worldDags],
  );
  const liveWorld = useMemo(
    () => worldSessionList.filter((e) => isLiveWorldStatus(str(e.status))).length
      + worldDagList.filter((e) => isLiveWorldStatus(str(e.status))).length,
    [worldSessionList, worldDagList],
  );

  const runningTotal = liveRuns.length + liveDags.length + liveWorld;

  // One shared 1s tick for every relative label in the panel - no per-row timers,
  // and it only runs while something is actually in flight.
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (runningTotal === 0) {
      setTick(0);
      return;
    }
    setTick(Date.now());
    const id = setInterval(() => setTick(Date.now()), 1000);
    return () => clearInterval(id);
  }, [runningTotal]);

  const elapsedFor = useCallback(
    (startedAt: number, live: boolean) =>
      live && tick > 0 ? Math.max(0, tick - startedAt) : undefined,
    [tick],
  );

  // A cleared, vanished or out-of-scope selection must not leave a detail pane
  // pointing at nothing.
  useEffect(() => {
    if (!selected) return;
    const alive = selected.kind === 'run'
      ? projectRuns.some((r) => r.id === selected.id)
      : projectDags.some((d) => d.dagId === selected.id);
    if (!alive) setSelected(null);
  }, [selected, projectRuns, projectDags]);

  const worldLoading = !worldDir || (!!projectPath && !samePath(worldDir, projectPath));

  const refreshAll = useCallback(async () => {
    setFatalError(null);
    try {
      await Promise.all([
        projectPath ? refreshProject(projectPath) : Promise.resolve(),
        worldDir ? worldRefresh(worldDir) : Promise.resolve(),
      ]);
    } catch (e) {
      setFatalError(e instanceof Error ? e.message : String(e));
    }
  }, [projectPath, worldDir, refreshProject, worldRefresh]);

  /** Focus linkage: switch to the run's project, then open the file it is on. */
  const focusTarget = useCallback(async (dir?: string, file?: string) => {
    setNotice(null);
    try {
      if (dir) {
        const hs = useHaruStore.getState();
        const target = hs.projects.find((pr) => samePath(pr.path, dir));
        if (target && hs.currentProject?.id !== target.id) await hs.selectProject(target);
      }
      if (file) await useStore.getState().openFile(file);
      window.dispatchEvent(new CustomEvent('haru:open-file-tree'));
    } catch (e) {
      setNotice(e instanceof Error ? e.message : String(e));
    }
  }, []);

  const abortRun = useCallback(async (run: AgentRun) => {
    // A sub-agent has no handle of its own - the harness session that spawned it
    // is what `harness_abort` stops. `ui-panel` is the placeholder parent used by
    // ad-hoc spawns and is not a real session, so it is not abortable.
    const sid = run.parentSessionId;
    if (!sid || sid === 'ui-panel') {
      setNotice('This run has no harness session to abort - cancel its pipeline instead.');
      return;
    }
    setNotice(null);
    try {
      await harnessAbort(sid);
    } catch (e) {
      setNotice(`Could not abort ${sid}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, []);

  const abortWorldSession = useCallback(async (sessionId: string) => {
    setNotice(null);
    try {
      await harnessAbort(sessionId);
    } catch (e) {
      setNotice(`Could not abort ${sessionId}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, []);

  const cancelWorldDag = useCallback(async (dagId: string) => {
    setNotice(null);
    try {
      await cancelDag(dagId);
    } catch (e) {
      setNotice(`Could not cancel ${dagId}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [cancelDag]);

  const counts: Record<Section, number> = {
    runs: projectRuns.length,
    pipelines: projectDags.length,
    world: worldSessionList.length + worldDagList.length,
    bots: botCount,
  };

  const selectedRun = selected?.kind === 'run' ? projectRuns.find((r) => r.id === selected.id) ?? null : null;
  const selectedDag = selected?.kind === 'dag' ? projectDags.find((d) => d.dagId === selected.id) ?? null : null;
  const detailOpen = (selectedRun || selectedDag) !== null;

  const renderList = () => {
    if (fatalError) {
      return (
        <StateBlock
          tone="error"
          icon={<PhosphorIcon icon={AlertCircleIcon} size={30} strokeWidth={1.3} color="currentColor" />}
          sentence={fatalError}
          action={
            <GhostButton title="Retry" onClick={() => { void refreshAll(); }} tone="accent">
              <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
              Retry
            </GhostButton>
          }
        />
      );
    }

    if (section === 'runs') {
      if (!ready) {
        return (
          <StateBlock
            busy
            icon={<PhosphorIcon icon={CommentAdd01Icon} size={30} strokeWidth={1.3} color="currentColor" />}
            sentence="Connecting to the agent runtime…"
          />
        );
      }
      if (projectRuns.length === 0) {
        const hint = hiddenScopeCount > 0
          ? `${hiddenScopeCount} item${hiddenScopeCount === 1 ? '' : 's'} from other projects ${hiddenScopeCount === 1 ? 'is' : 'are'} hidden here.`
          : 'Runs appear here when an agent starts in this project.';
        return (
          <StateBlock
            icon={<PhosphorIcon icon={CommentAdd01Icon} size={30} strokeWidth={1.3} color="currentColor" />}
            sentence={`No agent runs in ${projectName || 'this project'} yet.`}
            hint={hint}
            action={
              <GhostButton title="Open Crew workspace" tone="accent" onClick={() => { void openAgentWindow(); }}>
                <PhosphorIcon icon={ArrowUpRight01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                Open agent workspace
              </GhostButton>
            }
          />
        );
      }
      return (
        <div className="haru-agents-list">
          {staleRuns.length > 0 && (
            <div className="haru-agents-note" role="status">
              <span className="haru-agents-note-icon">
                <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.6} color="currentColor" />
              </span>
              <span>
                {staleRuns.length === 1
                  ? '1 run was last recorded in flight but has no live harness session. It is not counted as live.'
                  : `${staleRuns.length} runs were last recorded in flight but have no live harness session. They are not counted as live.`}
              </span>
            </div>
          )}
          <AnimatePresence initial={false}>
            {orderedRuns.map((run) => {
              const stale = isStaleAgentRun(run);
              return (
                <motion.div
                  key={run.id}
                  layout="position"
                  initial={{ opacity: 0, y: 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, y: -4 }}
                  transition={{ duration: 0.18, ease: EASE }}
                >
                  <RunRow
                    run={run}
                    selected={selected?.kind === 'run' && selected.id === run.id}
                    progressDots
                    live={!stale}
                    staleAge={stale ? fmtAge(run.startedAt, Date.now()) : undefined}
                    elapsed={elapsedFor(run.startedAt, isConfirmedLiveRun(run))}
                    onSelect={() => setSelected({ kind: 'run', id: run.id })}
                  />
                </motion.div>
              );
            })}
          </AnimatePresence>
        </div>
      );
    }

    if (section === 'pipelines') {
      if (projectDags.length === 0) {
        const hint = hiddenScopeCount > 0
          ? `${hiddenScopeCount} item${hiddenScopeCount === 1 ? '' : 's'} from other projects ${hiddenScopeCount === 1 ? 'is' : 'are'} hidden here.`
          : 'Pipelines appear here when a multi-agent run starts in this project.';
        return (
          <StateBlock
            icon={<PhosphorIcon icon={Layers01Icon} size={30} strokeWidth={1.3} color="currentColor" />}
            sentence={`No pipelines in ${projectName || 'this project'} yet.`}
            hint={hint}
            action={
              <GhostButton title="Refresh runs" tone="accent" onClick={() => { void refreshAll(); }}>
                <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                Refresh
              </GhostButton>
            }
          />
        );
      }
      return (
        <div className="haru-agents-list">
          <AnimatePresence initial={false}>
            {orderedDags.map((dag) => (
              <motion.div
                key={dag.dagId}
                layout="position"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.18, ease: EASE }}
              >
                <DagRow
                  dag={dag}
                  selected={selected?.kind === 'dag' && selected.id === dag.dagId}
                  progressDots
                  elapsed={elapsedFor(dag.startedAt, isActiveDag(dag.status))}
                  onSelect={() => setSelected({ kind: 'dag', id: dag.dagId })}
                />
              </motion.div>
            ))}
          </AnimatePresence>
        </div>
      );
    }

    if (section === 'bots') {
      return (
        <BotsPanel
          projectPath={projectPath}
          onCountChange={setBotCount}
          onNotice={setNotice}
        />
      );
    }

    if (worldLoading) {
      return (
        <StateBlock
          busy
          icon={<PhosphorIcon icon={Globe02Icon} size={30} strokeWidth={1.3} color="currentColor" />}
          sentence="Reading the harness world for this project…"
        />
      );
    }
    if (counts.world === 0) {
      return (
        <StateBlock
          icon={<PhosphorIcon icon={Globe02Icon} size={30} strokeWidth={1.3} color="currentColor" />}
          sentence={`No harness sessions or pipelines are registered in ${projectName || 'this project'}.`}
          hint="The world is the harness's live view. Finished sessions are not kept here."
          action={
            <GhostButton title="Refresh world" tone="accent" onClick={() => { void refreshAll(); }}>
              <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
              Refresh
            </GhostButton>
          }
        />
      );
    }
    return (
      <div className="haru-agents-list">
        {worldSessionList.map((entry) => {
          const id = str(entry.session_id);
          return (
            <WorldSessionRow
              key={`s:${id}`}
              entry={entry}
              elapsed={elapsedFor(num(entry.started_at_ms), isLiveWorldStatus(str(entry.status)))}
              onFocus={() => { void focusTarget(str(entry.dir)); }}
              onAbort={() => { void abortWorldSession(id); }}
            />
          );
        })}
        {worldDagList.map((entry) => {
          const id = str(entry.dag_id);
          return (
            <WorldDagRow
              key={`d:${id}`}
              entry={entry}
              elapsed={elapsedFor(num(entry.started_at_ms), isLiveWorldStatus(str(entry.status)))}
              onCancel={() => { void cancelWorldDag(id); }}
            />
          );
        })}
      </div>
    );
  };

  return (
    <div className="haru-agents">
      <div className="haru-agents-header">
        <span style={{ color: 'var(--accent)', display: 'flex', flexShrink: 0 }}>
          <PhosphorIcon icon={CommentAdd01Icon} size={14} strokeWidth={1.6} color="currentColor" />
        </span>
        <span className="haru-agents-title">Crew</span>
        <span
          className="haru-agents-scope"
          title={
            projectPath
              ? `Showing runs for ${projectPath}${hiddenScopeCount > 0 ? ` - ${hiddenScopeCount} from other projects hidden` : ''}`
              : 'No project is open'
          }
        >
          {projectName || 'No project'}
        </span>
        {runningTotal > 0 && (
          <span className="haru-agents-live" title={`${runningTotal} live agent ${runningTotal === 1 ? 'run' : 'runs'}`}>
            <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)' }} />
            {runningTotal} live
          </span>
        )}
        <span className="haru-agents-actions">
          <GhostButton title="Refresh crew" onClick={() => { void refreshAll(); }}>
            <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
          </GhostButton>
          <GhostButton title="Clear finished runs and pipelines" onClick={() => { clearFinished(); setSelected(null); }}>
            <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} color="currentColor" />
          </GhostButton>
          <GhostButton title="Open Crew workspace" onClick={() => { void openAgentWindow(); }}>
            <PhosphorIcon icon={ArrowUpRight01Icon} size={11} strokeWidth={1.6} color="currentColor" />
          </GhostButton>
          <GhostButton title="Close the Crew console" onClick={onClose}>
            <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.6} color="currentColor" />
          </GhostButton>
        </span>
      </div>

      <div className="haru-agents-split">
        <div className={`haru-agents-list-pane${detailOpen ? ' haru-agents-detail' : ''}`}>
          <div className="haru-agents-tabs" role="group" aria-label="Crew views">
            {SECTIONS.map((s) => {
              const active = section === s.id;
              return (
                <motion.button
                  key={s.id}
                  type="button"
                  className="haru-agents-tab"
                  onClick={() => { setSection(s.id); setSelected(null); }}
                  aria-pressed={active}
                  whileTap={{ scale: 0.96 }}
                  transition={{ duration: 0.14, ease: EASE }}
                >
                  <PhosphorIcon icon={s.icon} size={12} strokeWidth={1.5} color="currentColor" />
                  {s.label}
                  <span className="haru-agents-tab-count">{counts[s.id]}</span>
                </motion.button>
              );
            })}
          </div>
          <AnimatePresence initial={false}>
            {notice && (
              <motion.div
                key="notice"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto' }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.18, ease: EASE }}
                style={{ overflow: 'hidden', flexShrink: 0 }}
              >
                <div
                  role="alert"
                  style={{
                    display: 'flex', alignItems: 'center', gap: 7, margin: '6px 8px 0', padding: '6px 8px',
                    borderRadius: 8,
                    background: 'color-mix(in srgb, var(--error) 8%, transparent)',
                    border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
                  }}
                >
                  <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.6} color="var(--error)" style={{ flexShrink: 0 }} />
                  <span style={{ flex: 1, minWidth: 0, fontSize: 'var(--font-2xs)', color: 'var(--error)', fontFamily: FONTS.mono, wordBreak: 'break-word' }}>{notice}</span>
                  <GhostButton title="Dismiss" onClick={() => setNotice(null)}>
                    <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                  </GhostButton>
                </div>
              </motion.div>
            )}
          </AnimatePresence>
          <div style={{ display: 'flex', flexDirection: 'column', flex: 1, minHeight: 0 }}>
            {renderList()}
          </div>
        </div>

        <AnimatePresence initial={false}>
          {selectedRun && (
            <motion.div
              key={`run:${selectedRun.id}`}
              className="haru-agents-detail-pane"
              initial={{ opacity: 0, x: 16 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 16 }}
              transition={{ duration: 0.2, ease: EASE }}
            >
              <RunDetail
                run={selectedRun}
                live={!isStaleAgentRun(selectedRun)}
                elapsed={elapsedFor(selectedRun.startedAt, isConfirmedLiveRun(selectedRun))}
                onClose={() => setSelected(null)}
                onAbort={isStaleAgentRun(selectedRun) ? undefined : () => { void abortRun(selectedRun); }}
                onFocus={() => {
                  void focusTarget(
                    selectedRun.dir,
                    selectedRun.currentFile ?? selectedRun.modifiedFiles?.[0],
                  );
                }}
              />
            </motion.div>
          )}
          {selectedDag && (
            <motion.div
              key={`dag:${selectedDag.dagId}`}
              className="haru-agents-detail-pane"
              initial={{ opacity: 0, x: 16 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 16 }}
              transition={{ duration: 0.2, ease: EASE }}
            >
              <DagDetail
                dag={selectedDag}
                elapsed={elapsedFor(selectedDag.startedAt, isActiveDag(selectedDag.status))}
                onClose={() => setSelected(null)}
              />
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}
