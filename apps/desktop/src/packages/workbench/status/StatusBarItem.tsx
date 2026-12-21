import type { ReactNode } from 'react';
import '../workbench.css';

export type StatusTone = 'default' | 'muted' | 'accent' | 'success' | 'warning' | 'error';

/**
 * One cell of a `StatusBar`.
 *
 * A span by default. Give it `onSelect` and it becomes a real button with a
 * pressed state, which is how the IDE's indexer/diagnostics/agents chips
 * behave. Tone is a data attribute so the stylesheet owns the colour.
 */
export interface StatusBarItemProps {
  children: ReactNode;
  tone?: StatusTone;
  icon?: ReactNode;
  title?: string;
  ariaLabel?: string;
  pressed?: boolean;
  onSelect?: () => void;
  className?: string;
}

export default function StatusBarItem({
  children,
  tone = 'default',
  icon,
  title,
  ariaLabel,
  pressed,
  onSelect,
  className,
}: StatusBarItemProps) {
  const content = (
    <>
      {icon ? <span aria-hidden="true">{icon}</span> : null}
      {children}
    </>
  );
  const classes = `haru-workbench-status-item${className ? ` ${className}` : ''}`;

  if (!onSelect) {
    return (
      <span className={classes} data-tone={tone} data-pressed={pressed} title={title} aria-label={ariaLabel}>
        {content}
      </span>
    );
  }

  return (
    <button
      type="button"
      className={classes}
      data-tone={tone}
      data-pressed={pressed}
      title={title}
      aria-label={ariaLabel}
      aria-pressed={pressed}
      onClick={onSelect}
    >
      {content}
    </button>
  );
}
