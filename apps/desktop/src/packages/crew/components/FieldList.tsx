/**
 * Generic field renderer: the one component that draws any `CrewFieldConfig`.
 *
 * Formatting is a closed set of value shapes (text, mono, code, status chip,
 * relative time, absolute time, count). A new *field* is a config entry; a new
 * *format* would be the only reason to touch this file.
 */

import { formatClock, formatRelative, formatTimestamp, statusTone } from '../format';
import type { CrewFieldConfig, CrewFieldFormat } from '../config';
import { useNow } from '../useCrew';

export function FieldValue({
  value,
  format = 'text',
  now,
}: {
  value: string | number | null | undefined;
  format?: CrewFieldFormat;
  now: number;
}) {
  if (value === null || value === undefined || value === '') return <span className="crew-dim">—</span>;
  switch (format) {
    case 'status':
      return (
        <span className="crew-status" data-tone={statusTone(String(value))}>
          <span className="crew-status-dot" aria-hidden="true" />
          {String(value)}
        </span>
      );
    case 'relative-time':
      return <span title={formatTimestamp(Number(value))}>{formatRelative(Number(value), now)}</span>;
    case 'timestamp':
      return <span>{formatTimestamp(Number(value))}</span>;
    case 'count':
      return <span className="crew-mono">{Number(value).toLocaleString()}</span>;
    case 'mono':
      return <span className="crew-mono crew-break">{String(value)}</span>;
    case 'code':
      return <pre className="crew-code">{String(value)}</pre>;
    default:
      return <span className="crew-break">{String(value)}</span>;
  }
}

/**
 * A list of fields for one entity.
 *
 * `layout="grid"` is the detail layout (two columns, `wide` spans both);
 * `layout="inline"` is the compact card layout (one line per field).
 */
export function FieldList<T>({
  entity,
  fields,
  layout = 'grid',
  now,
}: {
  entity: T;
  fields: readonly CrewFieldConfig<T>[];
  layout?: 'grid' | 'inline';
  now?: number;
}) {
  const ticking = useNow();
  const clock = now ?? ticking;
  const visible = fields.filter((field) => {
    if (!field.hideWhenEmpty) return true;
    const value = field.value(entity);
    return value !== null && value !== undefined && value !== '';
  });
  if (visible.length === 0) return null;
  return (
    <dl className={layout === 'grid' ? 'crew-fields' : 'crew-fields crew-fields-inline'}>
      {visible.map((field) => (
        <div
          key={field.id}
          className={`crew-field${field.wide ? ' crew-field-wide' : ''}`}
          data-format={field.format ?? 'text'}
        >
          <dt>{field.label}</dt>
          <dd>
            <FieldValue value={field.value(entity)} format={field.format} now={clock} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** Clock label for an event row (24h, `--:--:--` when unknown). */
export function ClockLabel({ atMs }: { atMs: number }) {
  return <span className="crew-clock">{formatClock(atMs)}</span>;
}
