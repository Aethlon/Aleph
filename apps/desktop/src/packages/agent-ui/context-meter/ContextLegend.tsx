import { formatTokens } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * ContextLegend — what the meter's segments mean.
 *
 * A percentage is shown only when a real positive total and the item's token
 * count are both supplied. Without a total the legend lists labels and token
 * counts alone, rather than dividing by a made-up denominator.
 */
export interface ContextLegendItem {
  id: string;
  label: string;
  tokens?: number | null;
  color?: string;
}

export interface ContextLegendProps {
  items: ContextLegendItem[];
  total?: number | null;
  showPercent?: boolean;
  className?: string;
}

const FALLBACKS = [
  'var(--accent)',
  'var(--info)',
  'var(--warning)',
  'var(--success)',
  'var(--text-dim)',
];

export default function ContextLegend({
  items,
  total,
  showPercent = false,
  className,
}: ContextLegendProps) {
  if (items.length === 0) return null;
  const knownTotal = typeof total === 'number' && Number.isFinite(total) && total > 0 ? total : null;

  return (
    <ul className={`haru-au-legend${className ? ` ${className}` : ''}`} aria-label="Context breakdown">
      {items.map((item, index) => {
        const tokens =
          typeof item.tokens === 'number' && Number.isFinite(item.tokens) && item.tokens >= 0
            ? item.tokens
            : null;
        const percent =
          showPercent && knownTotal !== null && tokens !== null
            ? Math.round((tokens / knownTotal) * 100)
            : null;
        return (
          <li key={item.id} className="haru-au-legend-row">
            <span
              className="haru-au-legend-dot"
              style={{ background: item.color ?? FALLBACKS[index % FALLBACKS.length] }}
              aria-hidden="true"
            />
            <span className="haru-au-legend-label">{item.label}</span>
            {tokens !== null || percent !== null ? (
              <span className="haru-au-legend-value">
                {tokens !== null ? `${formatTokens(tokens)} tok` : ''}
                {percent !== null ? `${tokens !== null ? ' · ' : ''}${percent}%` : ''}
              </span>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}
