import { type CSSProperties, type ReactNode } from 'react';
import { StateBlock } from './StateBlock';

export interface EmptyStateProps {
  icon: ReactNode;
  title: string;
  description?: string;
  action?: ReactNode;
  style?: CSSProperties;
}

/**
 * Empty state on top of the canonical `StateBlock`: the title is the sentence,
 * the description is the hint, and exactly one action is allowed.
 */
export function EmptyState({ icon, title, description, action, style }: EmptyStateProps) {
  return (
    <StateBlock
      icon={icon}
      sentence={title}
      hint={description}
      action={action}
      style={style}
    />
  );
}
