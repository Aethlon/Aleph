import * as React from 'react';
import { cx } from './_control';
import './chart.css';

export interface ChartDatum {
  label: string;
  value: number;
  /** Any CSS colour, normally a `var(--…)` token. */
  color?: string;
}

export interface ChartProps {
  data: readonly ChartDatum[];
  type?: 'bar' | 'line';
  height?: number;
  ariaLabel?: string;
  description?: string;
  valueFormat?: (value: number) => string;
  showLegend?: boolean;
  className?: string;
  style?: React.CSSProperties;
}

const DEFAULT_COLORS = [
  'var(--accent)',
  'var(--info)',
  'var(--success)',
  'var(--warning)',
  'var(--error)',
  'var(--accent-2)',
  'var(--text-muted)',
];

const VIEW_WIDTH = 320;

/**
 * A small token-driven chart.
 *
 * Upstream shadcn `Chart` is a Recharts wrapper; HARU does not take a
 * charting dependency, so this is a HARU-owned SVG. It is deliberately
 * small: bar or line, one series, a `<title>`/`<desc>` plus a visible legend
 * that repeats every value as text, so the drawing is decorative and the
 * numbers stay accessible.
 */
export function Chart({
  data,
  type = 'bar',
  height = 160,
  ariaLabel = 'Chart',
  description,
  valueFormat = (value) => String(value),
  showLegend = true,
  className,
  style,
}: ChartProps) {
  const id = React.useId();
  const titleId = `${id}-title`;
  const descriptionId = `${id}-desc`;

  if (!data.length) {
    return (
      <figure className={cx('haru-chart', className)} style={style}>
        <p className="haru-chart-empty">No data</p>
      </figure>
    );
  }

  const margin = 8;
  const innerWidth = VIEW_WIDTH - margin * 2;
  const innerHeight = Math.max(height - margin * 2, 1);
  const max = Math.max(...data.map((datum) => Math.max(0, datum.value)), 0) || 1;
  const colorFor = (datum: ChartDatum, index: number) =>
    datum.color ?? DEFAULT_COLORS[index % DEFAULT_COLORS.length];

  const points = data.map((datum, index) => {
    const x =
      data.length === 1
        ? margin + innerWidth / 2
        : margin + (index / (data.length - 1)) * innerWidth;
    const y = margin + innerHeight - (Math.max(0, datum.value) / max) * innerHeight;
    return { x, y, datum, index };
  });

  return (
    <figure className={cx('haru-chart', className)} style={style}>
      <svg
        className="haru-chart-svg"
        viewBox={`0 0 ${VIEW_WIDTH} ${height}`}
        role="img"
        aria-labelledby={titleId}
        aria-describedby={description ? descriptionId : undefined}
      >
        <title id={titleId}>{ariaLabel}</title>
        {description ? <desc id={descriptionId}>{description}</desc> : null}
        <line
          x1={margin}
          y1={margin + innerHeight}
          x2={margin + innerWidth}
          y2={margin + innerHeight}
          stroke="var(--border-subtle)"
          strokeWidth={1}
        />
        {type === 'bar'
          ? data.map((datum, index) => {
              const slot = innerWidth / data.length;
              const barWidth = Math.min(slot * 0.64, 36);
              const x = margin + slot * index + (slot - barWidth) / 2;
              const barHeight = (Math.max(0, datum.value) / max) * innerHeight;
              const y = margin + innerHeight - barHeight;
              return (
                <rect
                  key={`${datum.label}-${index}`}
                  x={x}
                  y={y}
                  width={barWidth}
                  height={Math.max(barHeight, datum.value > 0 ? 1 : 0)}
                  rx={2}
                  fill={colorFor(datum, index)}
                >
                  <title>{`${datum.label}: ${valueFormat(datum.value)}`}</title>
                </rect>
              );
            })
          : (
              <>
                <polyline
                  points={points.map((point) => `${point.x},${point.y}`).join(' ')}
                  fill="none"
                  stroke="var(--accent)"
                  strokeWidth={2}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
                {points.map((point) => (
                  <circle
                    key={`${point.datum.label}-${point.index}`}
                    cx={point.x}
                    cy={point.y}
                    r={2.75}
                    fill={colorFor(point.datum, point.index)}
                  >
                    <title>{`${point.datum.label}: ${valueFormat(point.datum.value)}`}</title>
                  </circle>
                ))}
              </>
            )}
      </svg>

      {showLegend ? (
        <figcaption className="haru-chart-legend">
          <ul>
            {data.map((datum, index) => (
              <li key={`${datum.label}-${index}`}>
                <span
                  className="haru-chart-swatch"
                  style={{ background: colorFor(datum, index) }}
                  aria-hidden="true"
                />
                <span className="haru-chart-label">{datum.label}</span>
                <span className="haru-chart-value">{valueFormat(datum.value)}</span>
              </li>
            ))}
          </ul>
        </figcaption>
      ) : null}
    </figure>
  );
}
