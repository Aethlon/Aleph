import { formatTokens, usagePercent } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * ContextMeter — a context-window bar that never invents a percentage.
 *
 * A percentage and a `progressbar` role appear only when both `used` and
 * `limit` are real, finite numbers. Otherwise the track is explicitly
 * indeterminate and says "usage unavailable". Segments are drawn only against
 * a known limit, so the bar cannot imply a share of a window that is unknown.
 */
export interface ContextMeterSegment {
  id: string;
  label: string;
  tokens: number;
  color?: string;
}

export interface ContextMeterProps {
  used?: number | null;
  limit?: number | null;
  segments?: ContextMeterSegment[];
  label?: string;
  showValue?: boolean;
  size?: 'sm' | 'md' | 'lg';
  estimated?: boolean;
  className?: string;
}

const SEGMENT_FALLBACKS = [
  'var(--accent)',
  'var(--info)',
  'var(--warning)',
  'var(--success)',
  'var(--text-dim)',
];

export default function ContextMeter({
  used,
  limit,
  segments = [],
  label = 'Context',
  showValue = true,
  size = 'md',
  estimated = false,
  className,
}: ContextMeterProps) {
  const percent = usagePercent(used, limit);
  const rounded = percent === null ? null : Math.round(percent);
  const level = percent === null ? 'unknown' : percent >= 90 ? 'critical' : percent >= 75 ? 'high' : 'normal';

  const knownSegments = segments.filter(
    (segment) => Number.isFinite(segment.tokens) && segment.tokens > 0,
  );
  const drawSegments = percent !== null && limit && knownSegments.length > 0;

  const usedLabel = formatTokens(used);
  const limitLabel = formatTokens(limit);
  const valueText =
    percent !== null
      ? `${estimated ? 'about ' : ''}${rounded}% of context${
          usedLabel && limitLabel ? ` (${usedLabel} of ${limitLabel} tokens)` : ''
        }`
      : 'Context usage unavailable';

  return (
    <div
      className={`haru-au haru-au-meter${className ? ` ${className}` : ''}`}
      data-size={size}
      data-level={level}
    >
      {label || showValue ? (
        <div className="haru-au-meter-label">
          {label ? <span className="haru-au-truncate">{label}</span> : null}
          {showValue ? (
            <span className="haru-au-meter-value">
              {percent !== null ? `${estimated ? '~' : ''}${rounded}%` : 'usage unavailable'}
            </span>
          ) : null}
        </div>
      ) : null}

      <div
        className="haru-au-meter-track"
        data-unknown={percent === null || undefined}
        {...(percent !== null
          ? {
              role: 'progressbar',
              'aria-valuemin': 0,
              'aria-valuemax': 100,
              'aria-valuenow': rounded ?? 0,
              'aria-valuetext': valueText,
              'aria-label': label || 'Context usage',
            }
          : { 'aria-hidden': true })}
      >
        {percent !== null && !drawSegments ? (
          <span className="haru-au-meter-fill" style={{ width: `${percent}%` }} />
        ) : null}

        {drawSegments
          ? knownSegments.map((segment, index) => {
              const width = Math.min(100, Math.max(0, (segment.tokens / (limit as number)) * 100));
              const color = segment.color ?? SEGMENT_FALLBACKS[index % SEGMENT_FALLBACKS.length];
              return (
                <span
                  key={segment.id}
                  className="haru-au-meter-seg"
                  style={{ width: `${width}%`, background: color }}
                  title={`${segment.label}: ${formatTokens(segment.tokens) ?? segment.tokens} tok`}
                />
              );
            })
          : null}
      </div>
    </div>
  );
}
