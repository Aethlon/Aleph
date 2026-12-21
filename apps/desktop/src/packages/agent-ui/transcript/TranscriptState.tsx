import { ChatCircleDotsIcon, ProhibitIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import '../agent-ui-controls.css';

/**
 * TranscriptState — the four non-content states a transcript can be in.
 *
 * One component instead of ad-hoc markup per surface: loading uses the shared
 * running indicator, error is an alert with a retry, and empty/unavailable
 * offer exactly one action. It never renders a fake message.
 */
export type TranscriptStateKind = 'loading' | 'empty' | 'error' | 'unavailable';

export interface TranscriptStateProps {
  state: TranscriptStateKind;
  /** Overrides the default sentence for the state. */
  message?: string;
  hint?: string;
  actionLabel?: string;
  onAction?: () => void;
  className?: string;
}

const DEFAULTS: Record<TranscriptStateKind, { sentence: string; hint?: string; action?: string }> = {
  loading: { sentence: 'Loading thread…' },
  empty: {
    sentence: 'No messages yet.',
    hint: 'Describe a task and Haru will plan it, then make the changes.',
  },
  error: { sentence: 'The thread could not be loaded.', action: 'Retry' },
  unavailable: {
    sentence: 'This thread is not in this project.',
    hint: 'Choose a thread from this project, or start a new one.',
  },
};

export default function TranscriptState({
  state,
  message,
  hint,
  actionLabel,
  onAction,
  className,
}: TranscriptStateProps) {
  const defaults = DEFAULTS[state];
  const sentence = message ?? defaults.sentence;
  const resolvedHint = hint ?? defaults.hint;
  const resolvedAction = actionLabel ?? defaults.action;

  if (state === 'loading') {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`}>
        <StateBlock
          busy
          icon={<PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.5} color="currentColor" />}
          sentence={sentence}
          hint={resolvedHint}
        />
      </div>
    );
  }

  if (state === 'error') {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`}>
        <StateBlock
          tone="error"
          icon={<PhosphorIcon icon={WarningCircleIcon} size={16} strokeWidth={1.8} color="currentColor" />}
          sentence={sentence}
          hint={resolvedHint}
          action={
            onAction && resolvedAction ? (
              <button type="button" className="haru-au-btn" data-variant="solid" onClick={onAction}>
                {resolvedAction}
              </button>
            ) : undefined
          }
        />
      </div>
    );
  }

  if (state === 'unavailable') {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`} role="status">
        <StateBlock
          icon={<PhosphorIcon icon={ProhibitIcon} size={16} strokeWidth={1.7} color="currentColor" />}
          sentence={sentence}
          hint={resolvedHint}
          action={
            onAction && resolvedAction ? (
              <button type="button" className="haru-au-btn" onClick={onAction}>
                {resolvedAction}
              </button>
            ) : undefined
          }
        />
      </div>
    );
  }

  return (
    <div className={`haru-au${className ? ` ${className}` : ''}`}>
      <StateBlock
        icon={<PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.5} color="currentColor" />}
        sentence={sentence}
        hint={resolvedHint}
        action={
          onAction && resolvedAction ? (
            <button type="button" className="haru-au-btn" onClick={onAction}>
              {resolvedAction}
            </button>
          ) : undefined
        }
      />
    </div>
  );
}
