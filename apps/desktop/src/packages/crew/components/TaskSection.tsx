/**
 * Run history for one agent: rows from `/v1/agents/:id/tasks`, cancel action
 * for live runs, and the empty/loading/error states.
 */

import { ClockIcon } from '@phosphor-icons/react';
import type { CrewError, CrewTask } from '../types';
import { isLiveTask } from '../types';
import { TASK_ACTIONS, TASK_FIELDS, type CrewActionContext } from '../config';
import { EntityRow } from './EntityRow';
import { InlineNotice, StatePanel } from './Feedback';

export function TaskSection({
  tasks,
  loading,
  error,
  context,
  onRetry,
}: {
  tasks: readonly CrewTask[];
  loading: boolean;
  error: CrewError | null;
  context: CrewActionContext;
  onRetry: () => void;
}) {
  if (error) {
    return (
      <div className="crew-stack">
        <InlineNotice tone="error" message={error.message} />
        {error.retryable ? (
          <button type="button" className="crew-btn" onClick={onRetry}>
            Retry
          </button>
        ) : null}
      </div>
    );
  }
  if (loading && tasks.length === 0) {
    return <StatePanel icon={<ClockIcon size={20} />} sentence="Loading runs…" busy />;
  }
  if (tasks.length === 0) {
    return (
      <StatePanel
        icon={<ClockIcon size={20} />}
        sentence="No runs yet."
        hint="Send a prompt above and the run shows up here."
      />
    );
  }
  return (
    <>
      {loading ? <InlineNotice message="Refreshing runs…" /> : null}
      <ul className="crew-rows">
        {tasks.map((task) => (
          <EntityRow
            key={task.id}
            entity={task}
            title={task.goal || task.id}
            fields={TASK_FIELDS}
            actions={TASK_ACTIONS}
            context={context}
            actionsLabel={`Run ${task.id} actions`}
            badge={
              isLiveTask(task) ? (
                <span className="crew-status" data-tone="running">
                  <span className="crew-status-dot" aria-hidden="true" />
                  running
                </span>
              ) : undefined
            }
          />
        ))}
      </ul>
    </>
  );
}
