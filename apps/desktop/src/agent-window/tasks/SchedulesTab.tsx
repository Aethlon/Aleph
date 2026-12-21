import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  TreeStructureIcon as HierarchyIcon,
  PlayIcon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import {
  scheduledTaskSetGate,
  scheduledTasksDelete,
  scheduledTasksList,
  scheduledTasksRunNow,
  scheduledTasksToggle,
  type ScheduledTask,
  type WakeGateKind,
} from '../../lib/api/scheduledTasks';
import { SCHEDULED_TASK, tauriName } from '../../lib/agent/stream/event-names';
import { openInChat } from '../../lib/windowAgent';
import { useAgentWindowStore } from '../agentStore';
import AutomationCanvas from './AutomationCanvas';
import {
  buildAutomationWorkflow,
  formatNextRunLabel,
  formatScheduleCadence,
} from './automationGraph';
import {
  AUTOMATION_AGENTS,
  automationAgent,
  type AutomationAgent,
} from './automationAgents';
import { ProgressDots } from '../../components/agentic/ProgressDots';
import AutomationActivity from './AutomationActivity';

function formatRelativePast(ms: number | null | undefined, now: number): string | null {
  if (!ms) return null;
  const diff = Math.max(0, now - ms);
  const secs = Math.floor(diff / 1000);
  if (secs < 60) return `${secs}s ago`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  return `${Math.floor(hrs / 24)}d ago`;
}

interface GateDraft {
  id: string;
  kind: string;
  target: string;
  budget: number;
}

export interface SchedulesTabProps {
  projectPath: string | null;
  onCountChange?: (count: number) => void;
  onCanvasOpenChange?: (open: boolean) => void;
}

export default function SchedulesTab({
  projectPath,
  onCountChange,
  onCanvasOpenChange,
}: SchedulesTabProps) {
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const [tasks, setTasks] = useState<ScheduledTask[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [delegateOpen, setDelegateOpen] = useState(false);
  const [filter, setFilter] = useState<'All' | 'Active' | 'Paused'>('All');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);

  const [agent, setAgent] = useState<AutomationAgent>('haru');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [gateDraft, setGateDraft] = useState<GateDraft | null>(null);

  useEffect(() => {
    onCanvasOpenChange?.(activeId !== null);
  }, [activeId, onCanvasOpenChange]);

  const refresh = useCallback(async () => {
    try {
      const list = await scheduledTasksList(projectPath ?? undefined);
      setTasks(list);
      onCountChange?.(list.filter((t) => t.enabled).length);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [projectPath, onCountChange]);

  useEffect(() => {
    setLoading(true);
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 15_000);
    return () => window.clearInterval(id);
  }, []);

  useEffect(() => {
    const subs = [SCHEDULED_TASK.UPDATED, SCHEDULED_TASK.TRIGGERED].map((busEvent) =>
      listen(tauriName(busEvent), () => {
        void refresh();
      }),
    );
    return () => {
      subs.forEach((p) => void p.then((unlisten) => unlisten()));
    };
  }, [refresh]);

  const handleToggle = async (task: ScheduledTask) => {
    setBusyId(task.id);
    try {
      await scheduledTasksToggle(task.id, !task.enabled);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleRunNow = async (task: ScheduledTask) => {
    setBusyId(task.id);
    try {
      await scheduledTasksRunNow(task.id);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (task: ScheduledTask) => {
    setBusyId(task.id);
    try {
      await scheduledTasksDelete(task.id);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleSaveGate = async (task: ScheduledTask) => {
    const draft = gateDraft?.id === task.id ? gateDraft : null;
    const kind = (draft?.kind ?? task.watch_gate ?? '').trim();
    const target = (draft?.target ?? task.watch_target ?? '').trim();
    const budget = draft?.budget ?? task.wake_budget_per_day ?? 4;
    setBusyId(task.id);
    try {
      await scheduledTaskSetGate(
        task.id,
        kind ? (kind as WakeGateKind) : null,
        kind ? target : null,
        budget,
      );
      setGateDraft(null);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const activeTask = activeId ? tasks.find((t) => t.id === activeId) ?? null : null;

  const renderDetail = (task: ScheduledTask) => {
    const isBusy = busyId === task.id;
    const workflow = buildAutomationWorkflow(task);
    const agentInfo = automationAgent(task.agent);
    const nextRunLabel = formatNextRunLabel(task, now);
    const lastLabel = formatRelativePast(task.last_run_at_ms, now);
    const outcomeStatus = (task.last_status ?? '').trim().toLowerCase();
    const outcomeLabel = outcomeStatus
      ? lastLabel
        ? `${outcomeStatus} · ${lastLabel}`
        : outcomeStatus
      : lastLabel
        ? `Last run ${lastLabel}`
        : task.run_count === 0
          ? 'No runs yet'
          : null;
    const title = task.name.trim() ? task.name : task.prompt;
    const gate: GateDraft =
      gateDraft?.id === task.id
        ? gateDraft
        : {
            id: task.id,
            kind: task.watch_gate ?? '',
            target: task.watch_target ?? '',
            budget: task.wake_budget_per_day ?? 4,
          };

    return (
      <article
        key={task.id}
        className="haw-sched-detail"
        data-enabled={task.enabled ? 'true' : 'false'}
      >
        <div className="haw-sched-card-top">
          <button
            type="button"
            className="haw-sched-toggle"
            data-enabled={task.enabled ? 'true' : 'false'}
            disabled={isBusy}
            aria-pressed={task.enabled}
            onClick={() => void handleToggle(task)}
            title={task.enabled ? 'Pause automation' : 'Enable automation'}
            aria-label={task.enabled ? `Pause ${title}` : `Enable ${title}`}
          >
            <PhosphorIcon icon={Tick02Icon} size={11} strokeWidth={2.4} color="currentColor" />
          </button>
          <div className="haw-sched-card-title-wrap">
            <div className="haw-sched-card-title-row">
              <span className="haw-sched-card-name" title={title}>
                {title}
              </span>
              <span className="haw-sched-state" data-enabled={task.enabled ? 'true' : 'false'}>
                <span className="haw-sched-state-dot" aria-hidden="true" />
                {task.enabled ? 'Active' : 'Paused'}
              </span>
            </div>
            {task.prompt.trim() && task.prompt.trim() !== title.trim() && (
              <p className="haw-sched-card-prompt" title={task.prompt}>
                {task.prompt}
              </p>
            )}
          </div>
          <div className="haw-sched-card-actions">
            <button
              type="button"
              className="haw-sched-run-btn"
              disabled={isBusy}
              onClick={() => void handleRunNow(task)}
              title="Run automation now"
              aria-label={`Run ${title} now`}
            >
              <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={2} color="currentColor" />
              <span>Run now</span>
            </button>
            <button
              type="button"
              className="haw-sched-run-btn"
                    title="Open details"
              aria-label={`Open ${title} details`}
            >
              <span>Details</span>
            </button>
            <button
              type="button"
              className="haw-sched-del-btn"
              disabled={isBusy}
              onClick={() => void handleDelete(task)}
              title="Delete automation"
              aria-label={`Delete ${title}`}
            >
              <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
          </div>
        </div>
        <div className="haw-sched-card-meta">
          <span className="haw-sched-meta-item">{formatScheduleCadence(task)}</span>
          {nextRunLabel && <span className="haw-sched-meta-item">{nextRunLabel}</span>}
          {outcomeLabel && (
            <span className="haw-sched-outcome" data-status={outcomeStatus || 'idle'}>
              <span className="haw-sched-outcome-dot" aria-hidden="true" />
              {(outcomeStatus === 'running' || outcomeStatus === 'queued') && (
                <ProgressDots />
              )}
              {outcomeLabel}
            </span>
          )}
          <span className="haw-sched-meta-item haw-sched-agent" data-agent={agentInfo.id} title={agentInfo.detail}>
            {agentInfo.label}
          </span>
          <span className="haw-sched-meta-item">
            {task.run_count} {task.run_count === 1 ? 'run' : 'runs'}
          </span>
          <span className="haw-sched-meta-item" title={`${workflow.nodes.length} workflow nodes`}>
            {workflow.nodes.length} steps
          </span>
          {task.worktree && (
            <span className="haw-sched-meta-item" title="Runs in an isolated git worktree">
              Worktree
            </span>
          )}
        </div>
        <div className="haw-sched-gate">
          <div className="haw-sched-gate-row">
            <span className="haw-sched-gate-label">Wake gate</span>
            <select
              value={gate.kind}
              disabled={isBusy}
              onChange={(e) => setGateDraft({ ...gate, kind: e.target.value })}
              aria-label="Wake gate"
            >
              <option value="">Every run</option>
              <option value="branch-head">Branch head</option>
              <option value="file-hash">File hash</option>
              <option value="pr-checks">PR checks</option>
            </select>
            {gate.kind && (
              <input
                value={gate.target}
                disabled={isBusy}
                placeholder={
                  gate.kind === 'branch-head'
                    ? 'main'
                    : gate.kind === 'file-hash'
                      ? 'src/main.rs'
                      : 'PR 123'
                }
                onChange={(e) => setGateDraft({ ...gate, target: e.target.value })}
                aria-label="Wake gate target"
              />
            )}
            {gate.kind && (
              <select
                value={gate.budget}
                disabled={isBusy}
                onChange={(e) => setGateDraft({ ...gate, budget: Number(e.target.value) || 4 })}
                aria-label="Wakes per day"
              >
                {[1, 2, 4, 8, 12, 24].map((count) => (
                  <option key={count} value={count}>
                    {count}/day
                  </option>
                ))}
              </select>
            )}
            <button
              type="button"
              className="haw-sched-gate-save"
              disabled={isBusy}
              onClick={() => void handleSaveGate(task)}
            >
              Save
            </button>
          </div>
          <div className="haw-sched-gate-status">
            {task.watch_gate ? (
              <>
                <span>
                  {task.watch_gate}
                  {task.watch_target ? ` · ${task.watch_target}` : ''}
                </span>
                <span>
                  {task.wakes_today ?? 0}/{task.wake_budget_per_day ?? 4} wakes today
                </span>
                {task.watch_last_value && (
                  <span title={task.watch_last_value}>
                    value {task.watch_last_value.slice(0, 10)}…
                  </span>
                )}
                {task.watch_error && (
                  <span className="haw-sched-gate-error" title={task.watch_error}>
                    probe failed
                  </span>
                )}
              </>
            ) : (
              <span>Wakes on every due slot.</span>
            )}
          </div>
        </div>
      </article>
    );
  };

  const askAgentToCreate = () => {
    const chosen = automationAgent(agent);
    useAgentWindowStore.getState().setView('home');
    window.setTimeout(() => {
      void openInChat({
        text: `Create an automation workflow for this project using \`schedule_task\` with \`agent: '${chosen.id}'\` (${chosen.label}). Include a clear trigger, prompt, \`workflow\` nodes, and optional GenUI blocks. Confirm the created automation back to me.\n\nWhat should this automation do: `,
        title: 'Create Automation',
        source: 'component',
      });
    }, 220);
  };

  if (activeTask) {
    return (
      <AutomationCanvas
        task={activeTask}
        busy={busyId === activeTask.id}
        onBack={() => setActiveId(null)}
        onToggle={handleToggle}
        onRunNow={handleRunNow}
        onOpenSession={(sid) => openConversation(sid)}
      />
    );
  }

  const visible = tasks.filter((task) => filter === 'All' || task.enabled === (filter === 'Active'));
  const selected = visible.find((task) => task.id === selectedId) ?? visible[0];

  return (
    <div className="haw-sched">
      {error && (
        <div className="haw-sched-error" role="alert">
          <span>
            {error.includes('not found')
              ? `${error} (Restart Aleph desktop app so the updated backend commands are active.)`
              : error}
          </span>
        </div>
      )}

      {!delegateOpen && (
        <div className="haw-sched-toolbar">
          <div className="haw-sched-filters" role="group" aria-label="Filter automations">
            {(['All', 'Active', 'Paused'] as const).map((value) => (
              <button key={value} type="button" aria-pressed={filter === value} onClick={() => setFilter(value)}>
                {value}
              </button>
            ))}
          </div>
          <div className="haw-sched-toolbar-actions">
            <button
              type="button"
              className="haw-sched-new-btn"
              onClick={() => setDelegateOpen(true)}
              disabled={!projectPath}
            >
              <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={2} color="currentColor" />
              New automation
            </button>
          </div>
        </div>
      )}

      {delegateOpen && projectPath && (
        <div className="haw-sched-composer">
          <div className="haw-sched-composer-header">
            <div className="haw-sched-composer-heading">
              <h2>Create with an agent</h2>
              <p>Pick a specialist, then describe the automation in chat. The agent creates it for you — no manual form.</p>
            </div>
            <button
              type="button"
              className="haw-sched-close"
              aria-label="Close automation delegate"
              onClick={() => setDelegateOpen(false)}
            >
              <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.5} color="currentColor" />
            </button>
          </div>

          <div className="haw-sched-field">
            <span>Delegate to</span>
            <div className="haw-sched-agents" role="group" aria-label="Automation agent">
              {AUTOMATION_AGENTS.map((option) => (
                <button
                  key={option.id}
                  type="button"
                  className="haw-sched-agent-pill"
                  data-selected={agent === option.id ? 'true' : 'false'}
                  title={option.detail}
                  onClick={() => setAgent(option.id)}
                >
                  <span>{option.label}</span>
                  <small>{option.short}</small>
                </button>
              ))}
            </div>
            <small className="haw-sched-hint">
              {AUTOMATION_AGENTS.find((option) => option.id === agent)?.detail}
            </small>
          </div>

          <div className="haw-sched-composer-foot">
            <span />
            <div className="haw-sched-composer-actions">
              <button
                type="button"
                className="haw-sched-btn-ghost"
                onClick={() => setDelegateOpen(false)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="haw-sched-btn-primary"
                onClick={() => {
                  setDelegateOpen(false);
                  askAgentToCreate();
                }}
              >
                <PhosphorIcon icon={CommentAdd01Icon} size={13} strokeWidth={1.8} color="currentColor" />
                Delegate to {automationAgent(agent).label}
              </button>
            </div>
          </div>
        </div>
      )}

      {!projectPath ? (
        <div className="haw-tasks-empty">
          <strong>Select a project to manage automations</strong>
          <p>Workflows and background triggers are scoped to each workspace.</p>
        </div>
      ) : loading ? (
        <div className="haw-tasks-empty">
          <strong>Loading automations...</strong>
        </div>
      ) : !delegateOpen && (
        <div className="haw-sched-split">
          <div className="haw-sched-inbox" role="group" aria-label="Automations">
            {visible.map((task) => (
              <button key={task.id} type="button" aria-current={selected?.id === task.id}
                onClick={() => setSelectedId(task.id)}>
                <strong>{task.name.trim() || task.prompt}</strong>
                <span className="haw-sched-state" data-enabled={task.enabled}>
                  <span className="haw-sched-state-dot" aria-hidden="true" />
                  {task.enabled ? 'Active' : 'Paused'}
                </span>
                <small>{automationAgent(task.agent).label} · {formatScheduleCadence(task)}</small>
              </button>
            ))}
            {!selected && (
              <div className="haw-sched-section-empty">
                <PhosphorIcon icon={HierarchyIcon} size={24} />
                <p>{tasks.length ? `No ${filter.toLowerCase()} automations.` : 'No automations yet.'}</p>
                {tasks.length > 0 && (
                  <button type="button" className="haw-sched-btn-ghost" onClick={() => setFilter('All')}>Show all</button>
                )}
              </div>
            )}
          </div>
          <div className="haw-sched-inspector">
            {selected && renderDetail(selected)}
            <AutomationActivity tasks={tasks} />
          </div>
        </div>
      )}
    </div>
  );
}
