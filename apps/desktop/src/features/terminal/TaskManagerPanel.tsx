// Task manager - every process HARU is running, in one list.
//
// This is the surface `backend/src/pty/tasks.rs::haru_task_list` was written for
// and never had. A "task" there is any of three things, and the list has to show
// all three with the same columns:
//
//   terminal ? a live `zed_terminal` PTY (the user's own shell - read only; the
//              task manager never spawns and never silently kills a shell)
//   job      ? a durable `background::jobs` entry
//   command  ? a chat background command from `run_command_background`
//
// Stopping reuses the three kill paths that already exist rather than adding a
// fourth: `terminal_kill` (process tree + the user-PTY quota slot),
// `background_cancel`, `kill_background_command`. Each one can fail, and a
// failure renders as a real error on the row - a task that says "running" after
// you pressed Stop is worse than no button.
//
// The rows, the labels, the ordering and the kill/focus decisions all come from
// `projectTasks` in `taskManager.ts`, so they are assertable without a PTY.
import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ActivityIcon as Activity01Icon,
  XIcon as Cancel01Icon,
  ChatCircleIcon as Chat01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  SquareIcon,
  CheckSquareIcon as Task01Icon,
  TerminalIcon,
} from '@phosphor-icons/react';
import { useHaruStore } from '../../store/haruStore';
import { FONTS } from '../../components/agentic/constants';
import { Loader } from '../../packages/motion';
import {
  killTaskByKey,
  listTasks,
  projectTasks,
  shortCwd,
  summariseTasks,
  type ProjectedTask,
  type TaskTone,
} from './taskManager';
import { terminalPtyForTab } from './sessionPersistence';
import { useStore } from '../../store';
import { useSurfaceSwitch } from '../../lib/surfaceContext';

/** How often the list refreshes while something is in flight. */
const POLL_MS = 2000;
/** Refresh cadence with nothing running - slower, because nothing changes. */
const IDLE_POLL_MS = 15_000;

const TONE_COLOR: Record<TaskTone, string> = {
  running: 'var(--accent)',
  ok: 'var(--success)',
  error: 'var(--error)',
  idle: 'var(--text-dim)',
};

/** Errors raised by a Stop press, kept per row so one failure stays local. */
type KillErrors = Record<string, string>;

export const TaskManagerPanel = memo(function TaskManagerPanel() {
  const surfaceSwitch = useSurfaceSwitch();
  // Pure list polling is suspended while the IDE surface is hidden; the one
  // refresh on reactivation brings the list current again.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'ide';
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const terminalTabs = useStore((s) => s.terminalTabs);
  const [raw, setRaw] = useState<unknown[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [killErrors, setKillErrors] = useState<KillErrors>({});
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [epoch, setEpoch] = useState(0);

  const refresh = useCallback(async () => {
    try {
      const rows = await listTasks(projectPath ?? null);
      setRaw(rows);
      setLoadError(null);
    } catch (error) {
      setRaw([]);
      setLoadError(errorText(error));
    }
  }, [projectPath]);

  useEffect(() => {
    void refresh();
  }, [refresh, epoch]);

  const tasks = useMemo(() => {
    // The backend lists PTY ids; the tab strip is keyed by tab id. The registry
    // in `sessionPersistence` is what joins them, and it only holds panes whose
    // shell is actually up - so "focus" is never offered for a dead PTY.
    const terminalsByPty = new Map<string, { tabId: string; title?: string }>();
    for (const tab of terminalTabs) {
      const pty = terminalPtyForTab(tab.id);
      if (pty) terminalsByPty.set(pty, { tabId: tab.id, title: tab.title });
    }
    return projectTasks(raw, { terminalsByPty });
  }, [raw, terminalTabs]);

  const summary = useMemo(() => summariseTasks(tasks), [tasks]);

  // Exactly one interval, and it speeds up only while something is in flight —
  // the same discipline the Orbit console uses. A failed read is surfaced by
  // `loadError`, never swallowed.
  useEffect(() => {
    if (!surfaceActive) return;
    const period = summary.running > 0 ? POLL_MS : IDLE_POLL_MS;
    const timer = setInterval(() => {
      void refresh();
    }, period);
    return () => clearInterval(timer);
  }, [summary.running, refresh, surfaceActive]);

  const stop = useCallback(async (task: ProjectedTask) => {
    setBusyKey(task.key);
    setKillErrors((prev) => {
      if (!prev[task.key]) return prev;
      const next = { ...prev };
      delete next[task.key];
      return next;
    });
    try {
      // One kill path, shared with the dock command palette - see the note on
      // `killTaskByKey` for why the `msg_id` mapping lives in exactly one place.
      await killTaskByKey(task.key, projectPath);
      setEpoch((n) => n + 1);
    } catch (error) {
      setKillErrors((prev) => ({ ...prev, [task.key]: errorText(error) }));
    } finally {
      setBusyKey(null);
    }
  }, [projectPath]);

  const focus = useCallback((task: ProjectedTask) => {
    const store = useStore.getState();
    if (task.focus.type === 'terminal') {
      store.setActiveTerminalTab(task.focus.tabId);
      store.setTerminalVisible(true);
      return;
    }
    if (task.focus.type === 'chat') {
      store.setRightPanelOpen(true);
    }
  }, []);

  if (loadError && tasks.length === 0) {
    return (
      <div className="task-manager">
        <TaskHeader summary={summary} onRefresh={() => setEpoch((n) => n + 1)} />
        <div className="task-manager-body">
          <span role="alert" className="task-manager-error">
            {loadError}
          </span>
        </div>
      </div>
    );
  }

  return (
    <div className="task-manager">
      <TaskHeader summary={summary} onRefresh={() => setEpoch((n) => n + 1)} />
      <div className="task-manager-body">
        {tasks.length === 0 ? (
          <div className="task-manager-empty">
            <span style={{ color: 'var(--text-dim)', display: 'flex' }}>
              <PhosphorIcon icon={Task01Icon} size={22} strokeWidth={1.4} color="currentColor" />
            </span>
            <span className="task-manager-empty-sentence">
              Nothing is running - no terminal shells, background jobs, or chat commands.
            </span>
          </div>
        ) : (
          tasks.map((task) => (
            <TaskRow
              key={task.key}
              task={task}
              busy={busyKey === task.key}
              error={killErrors[task.key]}
              onStop={() => void stop(task)}
              onFocus={() => focus(task)}
            />
          ))
        )}
      </div>
    </div>
  );
});

function TaskHeader({ summary, onRefresh }: { summary: { total: number; running: number; failed: number }; onRefresh: () => void }) {
  return (
    <div className="task-manager-header">
      <span style={{ display: 'flex', color: 'var(--text-dim)' }}>
        <PhosphorIcon icon={Activity01Icon} size={14} strokeWidth={1.6} color="currentColor" />
      </span>
      <span style={{ flex: 1, minWidth: 0, fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
        {summary.running > 0
          ? `${summary.running} running`
          : 'Nothing running'}
        {summary.failed > 0 ? ` · ${summary.failed} failed` : ''}
      </span>
      <button type="button" className="terminal-pane-header-btn" title="Refresh the task list" onClick={onRefresh}>
        <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.6} color="currentColor" />
      </button>
    </div>
  );
}

function TaskRow({
  task,
  busy,
  error,
  onStop,
  onFocus,
}: {
  task: ProjectedTask;
  busy: boolean;
  error?: string;
  onStop: () => void;
  onFocus: () => void;
}) {
  return (
    <div className="task-manager-row" data-task-kind={task.kind}>
      <span style={{ color: TONE_COLOR[task.tone], display: 'flex', flex: '0 0 auto' }}>
        <PhosphorIcon
          icon={task.kind === 'terminal' ? TerminalIcon : task.kind === 'job' ? Task01Icon : Chat01Icon}
          size={13}
          strokeWidth={1.6}
          color="currentColor"
        />
      </span>
      <span style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 1 }}>
        <span
          className="task-manager-label"
          title={task.command || task.label}
          style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}
        >
          {task.label}
        </span>
        <span
          className="task-manager-sub"
          style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}
        >
          {[shortCwd(task.cwd), task.statusLabel, task.startedLabel, task.pid ? `pid ${task.pid}` : '']
            .filter(Boolean)
            .join(' · ')}
        </span>
      </span>
      <AnimatePresence initial={false}>
        {error ? (
          <motion.span
            key="err"
            role="alert"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
            style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--error)' }}
          >
            {error}
          </motion.span>
        ) : null}
      </AnimatePresence>
      {task.focus.type !== 'none' ? (
        <button type="button" className="terminal-pane-header-btn" title="Bring this task into view" onClick={onFocus}>
          <PhosphorIcon icon={Activity01Icon} size={12} strokeWidth={1.6} color="currentColor" />
        </button>
      ) : null}
      {task.killable ? (
        <button
          type="button"
          className="terminal-pane-header-btn"
          title={busy ? 'Stopping…' : `Stop ${task.label}`}
          aria-label={busy ? 'Stopping' : `Stop ${task.label}`}
          disabled={busy}
          onClick={onStop}
        >
          {busy ? (
            <Loader variant="dots" size={3} gap={2} />
          ) : (
            <PhosphorIcon icon={SquareIcon} size={11} strokeWidth={1.9} color="currentColor" />
          )}
        </button>
      ) : task.status === 'running' ? (
        <span className="task-manager-nokill" title="This task has no handle the backend can stop">
          <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.6} color="currentColor" />
        </span>
      ) : null}
    </div>
  );
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : String(error ?? 'Unknown error');
}
