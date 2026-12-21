import { useMemo, useState } from 'react';
import { FloppyDiskIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { extractVisualizationData, formatCellValue, type VizSeriesPoint } from './model';
import type { RendererProps } from './rendererTypes';

function BarChart({ series }: { series: VizSeriesPoint[] }) {
  const width = 520;
  const height = 220;
  const pad = 28;
  const max = Math.max(1, ...series.map((point) => Math.abs(point.value)));
  const slot = (width - pad * 2) / Math.max(1, series.length);
  const barWidth = Math.min(48, slot * 0.62);
  return (
    <svg className="haru-artifact-chart" viewBox={`0 0 ${width} ${height}`} role="img" aria-label="Bar chart">
      <line x1={pad} y1={height - pad} x2={width - pad} y2={height - pad} stroke="var(--border-strong)" />
      {series.map((point, index) => {
        const barHeight = (Math.abs(point.value) / max) * (height - pad * 2);
        const x = pad + index * slot + (slot - barWidth) / 2;
        const y = height - pad - barHeight;
        return (
          <g key={`${point.label}-${index}`}>
            <rect x={x} y={y} width={barWidth} height={Math.max(1, barHeight)} rx={4} fill="var(--accent)" />
            <text x={x + barWidth / 2} y={height - pad + 14} textAnchor="middle" fontSize={10} fill="var(--text-dim)">
              {point.label}
            </text>
            <text x={x + barWidth / 2} y={Math.max(12, y - 5)} textAnchor="middle" fontSize={10} fill="var(--text-muted)">
              {point.value}
            </text>
          </g>
        );
      })}
    </svg>
  );
}

function LineChart({ series }: { series: VizSeriesPoint[] }) {
  const width = 520;
  const height = 220;
  const pad = 28;
  const max = Math.max(1, ...series.map((point) => Math.abs(point.value)));
  const step = series.length > 1 ? (width - pad * 2) / (series.length - 1) : 0;
  const points = series.map((point, index) => {
    const x = series.length > 1 ? pad + index * step : width / 2;
    const y = height - pad - (Math.abs(point.value) / max) * (height - pad * 2);
    return { ...point, x, y };
  });
  const polyline = points.map((point) => `${point.x},${point.y}`).join(' ');
  return (
    <svg className="haru-artifact-chart" viewBox={`0 0 ${width} ${height}`} role="img" aria-label="Line chart">
      <line x1={pad} y1={height - pad} x2={width - pad} y2={height - pad} stroke="var(--border-strong)" />
      {points.length > 1 && (
        <polyline points={polyline} fill="none" stroke="var(--accent)" strokeWidth={2} />
      )}
      {points.map((point, index) => (
        <g key={`${point.label}-${index}`}>
          <circle cx={point.x} cy={point.y} r={3.5} fill="var(--accent)" />
          <text x={point.x} y={height - pad + 14} textAnchor="middle" fontSize={10} fill="var(--text-dim)">
            {point.label}
          </text>
          <text x={point.x} y={Math.max(12, point.y - 8)} textAnchor="middle" fontSize={10} fill="var(--text-muted)">
            {point.value}
          </text>
        </g>
      ))}
    </svg>
  );
}

export default function VisualizationRenderer({
  source,
  state,
  readOnly,
  saving,
  onChangeSource,
  onSaveSource,
}: RendererProps) {
  const data = useMemo(() => extractVisualizationData(state, source), [state, source]);
  const [filter, setFilter] = useState('');
  const [chartKind, setChartKind] = useState<'bar' | 'line'>('bar');

  const needle = filter.trim().toLowerCase();
  const filteredRows = useMemo(() => {
    if (!needle) return data.rows;
    return data.rows.filter((row) =>
      data.columns.some((column) => formatCellValue(row[column]).toLowerCase().includes(needle)),
    );
  }, [data.columns, data.rows, needle]);

  return (
    <div className="haru-artifact-split">
      <section className="haru-artifact-pane" aria-label="Visualization preview">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Visualization</span>
          {data.series.length > 0 && (
            <div className="haru-artifact-inline-actions" role="group" aria-label="Chart type">
              <button
                type="button"
                className={`haru-artifact-chip${chartKind === 'bar' ? ' is-active' : ''}`}
                aria-pressed={chartKind === 'bar'}
                onClick={() => setChartKind('bar')}
              >
                Bar
              </button>
              <button
                type="button"
                className={`haru-artifact-chip${chartKind === 'line' ? ' is-active' : ''}`}
                aria-pressed={chartKind === 'line'}
                onClick={() => setChartKind('line')}
              >
                Line
              </button>
            </div>
          )}
        </header>
        <div className="haru-artifact-pane-body haru-artifact-viz-body">
          {data.rows.length === 0 && data.series.length === 0 ? (
            <p className="haru-artifact-muted">
              No table rows or numeric series found in state or source JSON.
            </p>
          ) : (
            <>
              {data.series.length > 0 && (
                <div className="haru-artifact-chart-wrap">
                  {chartKind === 'bar' ? <BarChart series={data.series} /> : <LineChart series={data.series} />}
                </div>
              )}
              {data.columns.length > 0 && (
                <div className="haru-artifact-table-wrap">
                  <label className="haru-artifact-search">
                    <span className="haru-artifact-sr-only">Filter rows</span>
                    <input
                      type="search"
                      aria-label="Filter rows"
                      placeholder="Filter rows"
                      value={filter}
                      onChange={(event) => setFilter(event.target.value)}
                    />
                  </label>
                  <table className="haru-artifact-table">
                    <thead>
                      <tr>
                        {data.columns.map((column) => (
                          <th key={column}>{column}</th>
                        ))}
                      </tr>
                    </thead>
                    <tbody>
                      {filteredRows.map((row, index) => (
                        <tr key={index}>
                          {data.columns.map((column) => (
                            <td key={column}>{formatCellValue(row[column])}</td>
                          ))}
                        </tr>
                      ))}
                      {filteredRows.length === 0 && (
                        <tr>
                          <td colSpan={Math.max(1, data.columns.length)} className="haru-artifact-muted">
                            No rows match “{filter}”.
                          </td>
                        </tr>
                      )}
                    </tbody>
                  </table>
                </div>
              )}
            </>
          )}
        </div>
      </section>
      <section className="haru-artifact-pane" aria-label="Visualization source">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Source JSON</span>
          {!readOnly && (
            <button
              type="button"
              className="haru-artifact-btn haru-artifact-btn-primary"
              onClick={() => void onSaveSource()}
              disabled={saving}
            >
              <PhosphorIcon icon={FloppyDiskIcon} size={14} strokeWidth={1.7} color="currentColor" />
              {saving ? 'Saving…' : 'Save'}
            </button>
          )}
        </header>
        <div className="haru-artifact-pane-body">
          <textarea
            className="haru-artifact-textarea"
            aria-label="Visualization source editor"
            value={source}
            readOnly={readOnly}
            spellCheck={false}
            onChange={(event) => onChangeSource(event.target.value)}
          />
        </div>
      </section>
    </div>
  );
}
