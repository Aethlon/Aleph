import { type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ClockIcon as Clock01Icon,
  CheckSquareIcon as Task01Icon,
} from '@phosphor-icons/react';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from '../../packages/ui/primitives/trace';

/**
 * Queue — the shadcn AI Elements Queue pattern on top of Trace, used here for
 * follow-ups waiting behind a live run. It is one line until opened, so a
 * queued message never competes with the turn that is streaming.
 */

export function Queue({ children, className }: { children: ReactNode; className?: string }) {
  return <Trace className={className}>{children}</Trace>;
}

export function QueueSection({
  label,
  count,
  defaultOpen = false,
  children,
}: {
  label: string;
  count: number;
  defaultOpen?: boolean;
  children: ReactNode;
}) {
  return (
    <TraceCollapsible defaultOpen={defaultOpen}>
      <TraceCollapsibleTrigger>
        <TraceLine>
          <TraceIcon>
            <PhosphorIcon icon={Task01Icon} size={13} strokeWidth={1.7} color="currentColor" />
          </TraceIcon>
          <TraceTitle>
            {count} {label}
          </TraceTitle>
        </TraceLine>
      </TraceCollapsibleTrigger>
      <TraceCollapsibleContent>
        <Trace>{children}</Trace>
      </TraceCollapsibleContent>
    </TraceCollapsible>
  );
}

export function QueueList({ children }: { children: ReactNode }) {
  return (
    <div className="haru-queue-list" role="list">
      {children}
    </div>
  );
}

export function QueueItem({
  children,
  title,
  actions,
}: {
  children: ReactNode;
  /** Optional line text when children are rich. */
  title?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="haru-queue-item" role="listitem">
      <span className="haru-queue-icon" aria-hidden>
        <PhosphorIcon icon={Clock01Icon} size={13} strokeWidth={1.7} color="currentColor" />
      </span>
      <span className="haru-queue-content" title={title}>
        {children}
      </span>
      {actions && <span className="haru-queue-actions">{actions}</span>}
    </div>
  );
}
