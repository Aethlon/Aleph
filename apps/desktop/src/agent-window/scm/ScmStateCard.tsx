import type { ComponentProps, ReactNode } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';

export type ScmStateTone = 'error' | 'warning' | 'info' | 'neutral';

export interface ScmStateCardProps {
  tone?: ScmStateTone;
  icon: ComponentProps<typeof PhosphorIcon>['icon'];
  title: string;
  description?: ReactNode;
  children?: ReactNode;
  compact?: boolean;
}

/**
 * Shared minimal state/error card for Source Control — same calm visual
 * language as the Inbox empty states and error rows.
 */
export default function ScmStateCard({
  tone = 'neutral',
  icon,
  title,
  description,
  children,
  compact = false,
}: ScmStateCardProps) {
  return (
    <section
      className={`haru-scm-state-card${compact ? ' is-compact' : ''}`}
      data-tone={tone}
      role={tone === 'error' ? 'alert' : 'status'}
    >
      <span className="haru-scm-state-icon" aria-hidden="true">
        <PhosphorIcon icon={icon} size={compact ? 15 : 18} strokeWidth={1.7} color="currentColor" />
      </span>
      <div className="haru-scm-state-copy">
        <strong>{title}</strong>
        {description && <p>{description}</p>}
      </div>
      {children && <div className="haru-scm-state-actions">{children}</div>}
    </section>
  );
}
