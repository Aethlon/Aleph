import type { ScheduledTask } from '../../lib/api/scheduledTasks';
import { mapTaskStatus } from './automationGraph';

type ActivityTask = Pick<ScheduledTask, 'enabled' | 'last_status'>;

export default function AutomationActivity({ tasks }: { tasks: readonly ActivityTask[] }) {
  // The scheduler exposes one latest status per automation, not a run history.
  const latest = tasks.filter(t => t.last_status?.trim()).map(t => mapTaskStatus(t.last_status?.trim()));
  const rows = [
    { label: 'Schedules', count: tasks.filter(t => t.enabled).length, total: tasks.length, status: 'Active', tone: 'accent' },
    ...(['completed', 'running', 'queued', 'error', 'idle'] as const).flatMap(state => {
      const count = latest.filter(status => status === state).length;
      const [status, tone] = {
        completed: ['Completed', 'success'],
        running: ['Running', 'accent'],
        queued: ['Queued', 'warning'],
        error: ['Failed', 'error'],
        idle: ['Other', 'text-muted'],
      }[state];
      return count ? [{ label: 'Latest runs', count, total: latest.length, status, tone }] : [];
    }),
  ];

  return (
    <section className="haw-sched-activity" aria-label="Project automation activity">
      <h2>Project activity</h2>
      <div>
        {rows.map(({ label, count, total, status, tone }) => (
          <div key={status} className="haw-sched-metric" style={{ color: `var(--${tone})` }}>
            <span>{label}</span>
            <small>{count}/{total}</small>
            <span>{status}</span>
            <div aria-hidden="true">
              <div style={{ width: `${total ? count / total * 100 : 0}%` }} />
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}
