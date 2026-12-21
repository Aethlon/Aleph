import { WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import { formatTokens, usagePercent } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * ContextWarning — the "window is filling up" banner.
 *
 * It renders only when a real percentage is known (supplied directly or
 * computed from both `used` and `limit`) and that percentage crosses the
 * threshold. No numbers means no banner: the warning never guesses.
 */
export interface ContextWarningProps {
  percent?: number | null;
  used?: number | null;
  limit?: number | null;
  /** Percent at which the quiet warning appears. Default 80. */
  threshold?: number;
  /** Percent at which it becomes an alert. Default 90. */
  criticalThreshold?: number;
  estimated?: boolean;
  onCompact?: () => void;
  onOpenSettings?: () => void;
  compacting?: boolean;
  className?: string;
}

export default function ContextWarning({
  percent,
  used,
  limit,
  threshold = 80,
  criticalThreshold = 90,
  estimated = false,
  onCompact,
  onOpenSettings,
  compacting = false,
  className,
}: ContextWarningProps) {
  const known =
    typeof percent === 'number' && Number.isFinite(percent)
      ? percent
      : usagePercent(used, limit);

  if (known === null || !Number.isFinite(known) || known < threshold) return null;

  const rounded = Math.round(known);
  const critical = known >= criticalThreshold;
  const usedLabel = formatTokens(used);
  const limitLabel = formatTokens(limit);
  const tokensText =
    usedLabel !== null && limitLabel !== null ? `${usedLabel} of ${limitLabel} tokens` : null;

  return (
    <div
      className={`haru-au-warning${className ? ` ${className}` : ''}`}
      data-level={critical ? 'critical' : 'warning'}
      role={critical ? 'alert' : 'status'}
      aria-live="polite"
    >
      <span className="haru-au-warning-icon" aria-hidden="true">
        <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="currentColor" />
      </span>
      <div className="haru-au-warning-body">
        <span className="haru-au-warning-title">
          {critical ? 'Context window almost full' : 'Context window filling up'}
        </span>
        <span>
          {estimated ? 'About ' : ''}
          {rounded}% of the context window is used
          {tokensText ? ` (${tokensText})` : ''}.{' '}
          {critical
            ? 'Compact the thread or start a new task before the next request fails.'
            : 'Compacting keeps older turns as a summary.'}
        </span>
        {onCompact || onOpenSettings ? (
          <div className="haru-au-warning-actions">
            {onCompact ? (
              <button
                type="button"
                className="haru-au-btn haru-au-btn--sm"
                data-variant="solid"
                onClick={onCompact}
                disabled={compacting}
              >
                {compacting ? (
                  <>
                    <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
                    Compacting…
                  </>
                ) : (
                  'Compact'
                )}
              </button>
            ) : null}
            {onOpenSettings ? (
              <button type="button" className="haru-au-btn haru-au-btn--sm" onClick={onOpenSettings}>
                Context settings
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    </div>
  );
}
