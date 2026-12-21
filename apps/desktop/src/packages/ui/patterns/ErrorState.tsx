import { type CSSProperties, type ReactNode } from 'react';
import { WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from './StateBlock';

export interface ErrorStateProps {
  title?: string;
  description?: string;
  action?: ReactNode;
  icon?: ReactNode;
  style?: CSSProperties;
}

/** Canonical error state: one sentence, an optional hint, one action. */
export function ErrorState({
  title = 'Something went wrong.',
  description,
  action,
  icon,
  style,
}: ErrorStateProps) {
  return (
    <StateBlock
      icon={icon ?? <PhosphorIcon icon={WarningCircleIcon} size={22} strokeWidth={1.6} color="currentColor" />}
      sentence={title}
      hint={description}
      action={action}
      tone="error"
      style={style}
    />
  );
}
