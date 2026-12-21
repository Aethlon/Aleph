import './transcript-lines.css';

/** Keys that read as the human summary of a runtime notice payload. */
const SUMMARY_KEYS = [
  'message',
  'summary',
  'detail',
  'text',
  'reason',
  'event',
  'kind',
  'source',
  'status',
  'model',
] as const;

function primitive(value: unknown): string {
  if (typeof value === 'string') return value.trim();
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  return '';
}

/**
 * Turn a persisted system-notice detail into one short line.
 *
 * Notices are often a JSON blob; showing it raw is the "multi-line JSON noise"
 * a reader cannot parse. Known human keys win, then the first primitive
 * fields, then the first line as-is. The full detail stays expandable.
 */
export function summarizeNoticeDetail(detail: string): string {
  const raw = detail.trim();
  if (!raw) return '';
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return raw.split('\n')[0].replace(/\s+/g, ' ').slice(0, 160);
  }
  if (parsed === null || parsed === undefined) return '';
  if (typeof parsed !== 'object') return String(parsed).slice(0, 160);
  if (Array.isArray(parsed)) return `${parsed.length} item${parsed.length === 1 ? '' : 's'}`;
  const record = parsed as Record<string, unknown>;
  const bits: string[] = [];
  for (const key of SUMMARY_KEYS) {
    const value = primitive(record[key]);
    if (!value) continue;
    bits.push(key === 'message' || key === 'summary' || key === 'detail' || key === 'text' ? value : `${key} ${value}`);
    if (bits.length >= 3) break;
  }
  if (bits.length === 0) {
    for (const [key, value] of Object.entries(record)) {
      const rendered = primitive(value);
      if (!rendered) continue;
      bits.push(`${key} ${rendered}`);
      if (bits.length >= 3) break;
    }
  }
  const summary = bits.join(' · ').replace(/\s+/g, ' ').trim();
  return summary.length > 160 ? `${summary.slice(0, 159)}…` : summary;
}

/**
 * A system update as a quiet transcript line: label plus a compact summary.
 * The raw detail only appears after expansion.
 */
export default function SystemNoticeLine({ title, detail, compact = false }: { title: string; detail: string; compact?: boolean }) {
  const summary = compact ? detail.replace(/\s+/g, ' ').trim() : summarizeNoticeDetail(detail);
  const hasMore = !compact && detail.trim() !== summary && detail.trim().length > 0;
  if (!hasMore) {
    return (
      <div className="haru-marker-line">
        <span className="haru-marker-line-label">{title}</span>
        {summary && <span className="haru-marker-line-detail">{summary}</span>}
      </div>
    );
  }
  return (
    <details className="haru-notice-line">
      <summary>
        <span className="haru-marker-line-label">{title}</span>
        {summary && <span className="haru-marker-line-detail">{summary}</span>}
      </summary>
      <pre className="haru-notice-line-raw">{detail}</pre>
    </details>
  );
}
