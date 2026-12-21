import { useId, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { CaretRightIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import CopyMessage from './CopyMessage';
import { describeRunFailure, type RunFailureAction } from './errorMapping';
import '../agent-ui-controls.css';
import './error-card.css';

interface ErrorKind {
  title: string;
  hint: string;
}

/**
 * Classify a raw agent error string into a human-friendly category. Kept as a
 * thin adapter over [`describeRunFailure`] so the card and the run lifecycle
 * banner can never disagree about what an error means.
 */
export function classifyError(raw: string): ErrorKind {
  const info = describeRunFailure(raw);
  return { title: info.title, hint: info.explanation };
}

/** Clean a message that may carry a `**Failed:**` or `Error:` prefix. */
export function cleanErrorText(raw: string): string {
  return raw
    .replace(/^\*\*Failed:\*\*\s*/i, '')
    .replace(/^Error:\s*/i, '')
    .trim();
}

export interface ErrorMessageCardProps {
  message: string;
  /** Wire the run's retry action; without it the card offers settings instead. */
  onRetry?: () => void;
  /** Wire the composer's model picker; without it the card offers settings. */
  onSwitchModel?: () => void;
  /** Override the default `haru:open-settings` event. */
  onOpenSettings?: () => void;
}

interface CardAction {
  key: RunFailureAction;
  label: string;
  run: () => void;
}

/**
 * The one error card in chat: icon + title + one plain line + actions.
 *
 * Borderless and quiet - a soft error wash, no box inside the transcript. The
 * raw provider text never leads: it stays behind the small Details toggle with
 * an honest copy action, so a 429 body cannot bury the sentence that says what
 * to do. The card itself is always rendered by the message surface, never
 * folded into an activity group.
 */
export default function ErrorMessageCard({
  message,
  onRetry,
  onSwitchModel,
  onOpenSettings,
}: ErrorMessageCardProps) {
  const [expanded, setExpanded] = useState(false);
  const detailsId = useId();
  const raw = cleanErrorText(message || '');
  const info = useMemo(() => describeRunFailure(raw || message || ''), [raw, message]);

  const openSettings = () => {
    if (onOpenSettings) {
      onOpenSettings();
      return;
    }
    window.dispatchEvent(new CustomEvent('haru:open-settings'));
  };

  // A declared action only becomes a button when something can perform it.
  // Otherwise it degrades to provider settings - the one surface that always
  // exists - so the card never shows a dead control.
  const resolve = (action: RunFailureAction): CardAction | null => {
    if (action === 'retry' && onRetry) return { key: action, label: 'Retry', run: onRetry };
    if (action === 'switch-model' && onSwitchModel) {
      return { key: action, label: 'Switch model', run: onSwitchModel };
    }
    if (
      action === 'open-settings' ||
      (action === 'retry' && !onRetry) ||
      (action === 'switch-model' && !onSwitchModel)
    ) {
      return { key: 'open-settings', label: 'Provider settings', run: openSettings };
    }
    return null;
  };

  const actions: CardAction[] = [];
  for (const action of [info.primaryAction, info.secondaryAction]) {
    if (!action) continue;
    const resolved = resolve(action);
    if (resolved && !actions.some((seen) => seen.key === resolved.key)) actions.push(resolved);
  }

  return (
    <section role="alert" className="haru-au haru-error-card" data-kind={info.kind}>
      <div className="haru-error-card__head">
        <span className="haru-error-card__icon">
          <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.8} />
        </span>
        <div className="haru-error-card__text">
          <span className="haru-error-card__title">{info.title}</span>
          <span className="haru-error-card__hint">{info.explanation}</span>
        </div>
      </div>

      {(actions.length > 0 || raw) && (
        <div className="haru-error-card__actions">
          {actions.map((action, index) => (
            <button
              key={action.key}
              type="button"
              className="haru-au-btn haru-au-btn--sm"
              data-variant={index === 0 ? 'solid' : undefined}
              onClick={action.run}
            >
              {action.label}
            </button>
          ))}
          {raw && (
            <button
              type="button"
              className="haru-au-btn haru-au-btn--sm haru-error-card__details-toggle"
              aria-expanded={expanded}
              aria-controls={detailsId}
              onClick={() => setExpanded((value) => !value)}
            >
              <motion.span
                aria-hidden
                animate={{ rotate: expanded ? 90 : 0 }}
                transition={{ duration: 0.14 }}
                style={{ display: 'inline-flex' }}
              >
                <PhosphorIcon icon={CaretRightIcon} size={10} strokeWidth={1.8} />
              </motion.span>
              {expanded ? 'Hide' : 'Details'}
            </button>
          )}
        </div>
      )}

      {raw && (
        <div id={detailsId}>
          <AnimatePresence initial={false}>
            {expanded && (
              <motion.div
                key="details"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto' }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
                style={{ overflow: 'hidden' }}
              >
                <div className="haru-error-card__details">
                  <pre className="haru-error-card__raw">{raw}</pre>
                  <CopyMessage text={raw} label="Copy details" copiedLabel="Copied" />
                </div>
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      )}
    </section>
  );
}
