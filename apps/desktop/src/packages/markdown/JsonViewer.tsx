import { useMemo, type CSSProperties } from 'react';

export interface JsonViewerProps {
  /** A value to serialise. */
  value?: unknown;
  /** Raw JSON text, used when `value` is absent or unparseable. */
  source?: string;
  maxHeight?: number;
  style?: CSSProperties;
}

/**
 * Pretty-print JSON without ever throwing: invalid or partial text is shown
 * verbatim, which is exactly what a streamed or malformed payload is.
 */
export function JsonViewer({ value, source, maxHeight = 320, style }: JsonViewerProps) {
  const text = useMemo(() => {
    try {
      if (value !== undefined) return JSON.stringify(value, null, 2) ?? 'null';
      if (source === undefined) return '';
      return JSON.stringify(JSON.parse(source), null, 2);
    } catch {
      return source ?? '';
    }
  }, [value, source]);

  return (
    <pre
      className="haru-json-viewer"
      style={{
        margin: '8px 0',
        padding: '9px 11px',
        borderRadius: 8,
        background: 'var(--bg-surface)',
        border: '1px solid var(--border-subtle)',
        color: 'var(--text-muted)',
        fontFamily: 'var(--font-mono, monospace)',
        fontSize: 'var(--font-xs)',
        lineHeight: 1.6,
        maxHeight,
        overflow: 'auto',
        whiteSpace: 'pre-wrap',
        overflowWrap: 'anywhere',
        ...style,
      }}
    >
      {text}
    </pre>
  );
}
