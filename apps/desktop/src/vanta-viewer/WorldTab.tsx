import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../components/PhosphorIcon';
import {
  CheckSquareIcon as Task01Icon,
} from '@phosphor-icons/react';
import { vantaWorldState, type VantaTaskView, type VantaWorldView } from '../lib/api/vanta';
import { Loader } from '../packages/motion';
import { Notice } from './OverviewTab';

/**
 * The World tab: what the world's agents are working on.
 *
 * The world is the scheduling layer underneath the code graph — agents, claims
 * and tasks. The claims already have a home in the IDE; tasks are the part a
 * reader cannot infer from the index, because they describe *work in flight*
 * rather than the shape of the code.
 *
 * Three distinctions are kept visible rather than collapsed:
 *
 * - **Running, then open, then finished.** A task being worked on now is the
 *   first thing a reader looks for, a queued one is what happens next, and
 *   finished work is history. Sorting by that order is what makes the list a
 *   status board rather than a log.
 * - **Finished is newest first.** The view carries no timestamp, so id is the
 *   ordering that exists: task ids are monotonic and `vanta_world_state`
 *   returns the most recent 200. Running and pending stay oldest-first because
 *   that is the order work is picked up in.
 * - **An unknown state is shown, not dropped.** `state` is an open string so a
 *   newer backend cannot make rows disappear; an unknown value sorts last and
 *   renders its raw label.
 *
 * The tab is read-only on purpose. Tasks are settled by the runtime, and a
 * viewer that could mint or cancel one would be a second writer of the thing
 * the runtime owns.
 */

type TaskGroup = 'running' | 'pending' | 'finished' | 'other';

const GROUP_ORDER: Record<TaskGroup, number> = {
  running: 0,
  pending: 1,
  finished: 2,
  other: 3,
};

function groupOf(state: string): TaskGroup {
  switch (state) {
    case 'running':
      return 'running';
    case 'pending':
      return 'pending';
    case 'done':
    case 'failed':
    case 'cancelled':
      return 'finished';
    default:
      return 'other';
  }
}

/** Running first, then pending, then finished newest first. */
export function orderTasks(tasks: VantaTaskView[]): VantaTaskView[] {
  return [...tasks].sort((a, b) => {
    const groupA = groupOf(a.state);
    const groupB = groupOf(b.state);
    const rank = GROUP_ORDER[groupA] - GROUP_ORDER[groupB];
    if (rank !== 0) return rank;
    return groupA === 'finished' || groupA === 'other' ? b.id - a.id : a.id - b.id;
  });
}

function stateColor(state: string): string {
  switch (state) {
    case 'running':
      return 'var(--accent)';
    case 'pending':
      return 'var(--info)';
    case 'done':
      return 'var(--success)';
    case 'failed':
      return 'var(--error)';
    case 'cancelled':
      return 'var(--text-faint)';
    default:
      return 'var(--text-tertiary)';
  }
}

export default function WorldTab({ dir }: { dir: string }) {
  const [world, setWorld] = useState<VantaWorldView | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setWorld(await vantaWorldState(dir));
    } catch (e) {
      // A failed read is not the same as an empty world: say so rather than
      // rendering a plausible-looking zero.
      setError(e instanceof Error ? e.message : String(e));
      setWorld(null);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    void load();
  }, [load]);

  const tasks = useMemo(() => orderTasks(world?.tasks ?? []), [world]);
  const counts = useMemo(() => {
    let running = 0;
    let open = 0;
    for (const task of tasks) {
      if (task.state === 'running') running += 1;
      if (task.state === 'pending') open += 1;
    }
    return { running, open, total: tasks.length };
  }, [tasks]);

  if (loading) return <Notice text="Reading the world…" />;
  if (error) return <Notice text={error} tone="error" />;

  if (world === null) {
    return (
      <EmptyWorld
        title="Vanta is not open for this project"
        detail="The inspector reads a world that is already running; it never starts one. Open the project in Aleph, then refresh."
        onRefresh={load}
      />
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-[var(--border-subtle)] px-3 py-2 text-[11px] text-[var(--text-tertiary)]">
        <PhosphorIcon
          icon={Task01Icon}
          size={12}
          strokeWidth={1.8}
          color="currentColor"
          className="text-[var(--text-faint)]"
        />
        <span data-testid="world-running-count" className="inline-flex items-center gap-1.5">
          {counts.running > 0 && <Loader variant="dots" size={3} gap={2} className="text-[var(--accent)]" />}
          <span className="font-medium text-[var(--text-main)]">{counts.running}</span> running
        </span>
        <span className="text-[var(--text-faint)]">·</span>
        <span
          data-testid="world-open-count"
          title="Pending — still waiting for an agent to pick them up"
        >
          <span className="font-medium text-[var(--text-main)]">{counts.open}</span> open
        </span>
        <span className="text-[var(--text-faint)]">·</span>
        <span data-testid="world-total-count">{counts.total} tasks</span>
        <button
          type="button"
          onClick={() => void load()}
          className="ml-auto rounded-[var(--radius-button)] px-2 py-0.5 transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]"
        >
          Refresh
        </button>
      </div>

      {tasks.length === 0 ? (
        <EmptyWorld
          title="No world tasks yet"
          detail="Tasks appear here when an agent run registers work in the world. Start a session in Aleph and this list follows it."
          onRefresh={load}
        />
      ) : (
        <ul aria-label="World tasks" className="min-h-0 flex-1 overflow-y-auto">
          {tasks.map((task) => (
            <TaskRow key={task.id} task={task} />
          ))}
        </ul>
      )}
    </div>
  );
}

function TaskRow({ task }: { task: VantaTaskView }) {
  const finished = groupOf(task.state) === 'finished';
  return (
    <li
      data-testid="world-task"
      data-task-id={task.id}
      data-state={task.state}
      className={
        finished
          ? 'flex items-center gap-3 border-b border-[var(--border-subtle)] px-3 py-1.5 opacity-70'
          : 'flex items-center gap-3 border-b border-[var(--border-subtle)] px-3 py-1.5'
      }
    >
      <StateBadge state={task.state} />
      <span className="w-[44px] shrink-0 font-mono text-[10px] text-[var(--text-faint)]">
        #{task.id}
      </span>
      <span className="min-w-0 flex-1 truncate text-[11px]" title={task.summary}>
        {task.summary}
      </span>
      <span
        className={
          task.assignee
            ? 'max-w-[170px] shrink-0 truncate text-[10px] text-[var(--text-tertiary)]'
            : 'max-w-[170px] shrink-0 truncate text-[10px] text-[var(--text-faint)]'
        }
        title={task.assignee ?? undefined}
        data-testid="world-task-assignee"
      >
        {task.assignee ?? 'unassigned'}
      </span>
    </li>
  );
}

function StateBadge({ state }: { state: string }) {
  const color = stateColor(state);
  return (
    <span
      data-testid="world-task-state"
      data-state={state}
      className="inline-flex w-[88px] shrink-0 items-center gap-1.5 rounded-[var(--radius-sm)] border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[9px] font-medium uppercase tracking-[0.06em]"
      style={{ color }}
    >
      {state === 'running' ? (
        <Loader variant="dots" size={3} gap={2} />
      ) : (
        <span
          aria-hidden="true"
          className="h-1.5 w-1.5 shrink-0 rounded-full"
          style={{ background: color }}
        />
      )}
      <span className="truncate">{state}</span>
    </span>
  );
}

function EmptyWorld({
  title,
  detail,
  onRefresh,
}: {
  title: string;
  detail: string;
  onRefresh: () => Promise<void>;
}) {
  return (
    <div className="flex h-full items-center justify-center px-8">
      <div className="max-w-[300px] text-center">
        <PhosphorIcon
          icon={Task01Icon}
          size={22}
          strokeWidth={1.5}
          color="currentColor"
          className="mx-auto text-[var(--text-faint)]"
        />
        <p className="mt-3 text-[12px] font-medium">{title}</p>
        <p className="mt-1.5 text-[11px] leading-[1.6] text-[var(--text-tertiary)]">{detail}</p>
        <button
          type="button"
          onClick={() => void onRefresh()}
          className="mt-3 rounded-[var(--radius-button)] border border-[var(--border-subtle)] px-2.5 py-1 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]"
        >
          Refresh
        </button>
      </div>
    </div>
  );
}
