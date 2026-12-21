/** One notice line and the canonical empty/loading/error block. */

import { WarningCircleIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

export function InlineNotice({
  message,
  tone = 'info',
  onDismiss,
}: {
  message: string;
  tone?: 'info' | 'error';
  onDismiss?: () => void;
}) {
  return (
    <div className="crew-notice" data-tone={tone} role={tone === 'error' ? 'alert' : 'status'}>
      {tone === 'error' ? (
        <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
      ) : null}
      <span className="crew-notice-text">{message}</span>
      {onDismiss ? (
        <button type="button" className="crew-icon-btn" aria-label="Dismiss notice" onClick={onDismiss}>
          <PhosphorIcon icon={XIcon} size={11} strokeWidth={1.8} color="currentColor" />
        </button>
      ) : null}
    </div>
  );
}

/**
 * Empty / loading / unavailable states follow the house rule: icon, one
 * sentence, at most one action. Kept local and token-only so the Crew window
 * has no dependency on the IDE shell's state kit.
 */
export function StatePanel({
  icon,
  sentence,
  hint,
  actionLabel,
  onAction,
  busy = false,
  tone = 'default',
}: {
  icon: React.ReactNode;
  sentence: string;
  hint?: string;
  actionLabel?: string;
  onAction?: () => void;
  busy?: boolean;
  tone?: 'default' | 'error';
}) {
  return (
    <div className="crew-state" role={tone === 'error' ? 'alert' : busy ? 'status' : undefined}>
      <span className="crew-state-icon" aria-hidden="true" data-tone={tone}>
        {icon}
      </span>
      <p className="crew-state-sentence">{sentence}</p>
      {hint ? <p className="crew-state-hint">{hint}</p> : null}
      {busy ? (
        <span className="crew-dots" aria-label="Working">
          <span />
          <span />
          <span />
        </span>
      ) : actionLabel && onAction ? (
        <button type="button" className="crew-btn" onClick={onAction}>
          {actionLabel}
        </button>
      ) : null}
    </div>
  );
}
