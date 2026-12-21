import { useMemo } from 'react';
import type { JsonValue } from '../events/types';

/** Longest JSON string rendered; the payload is already bounded by the parser. */
const JSON_RENDER_CAP = 8_000;

/**
 * One collapsed JSON-safe detail block. `JSON.stringify` cannot throw on the
 * parser's output, but the guard keeps a hand-built payload from breaking the
 * row, and the cap keeps a large snapshot from stalling the paint.
 */
export default function RuntimeJsonDetails({
  payload,
  label = 'Details',
}: {
  payload: JsonValue;
  label?: string;
}) {
  const text = useMemo(() => {
    try {
      const raw = JSON.stringify(payload, null, 2) ?? 'null';
      return raw.length > JSON_RENDER_CAP
        ? `${raw.slice(0, JSON_RENDER_CAP)}\n… truncated`
        : raw;
    } catch {
      return '[unreadable payload]';
    }
  }, [payload]);
  return (
    <details className="haru-runtime-json">
      <summary>{label}</summary>
      <pre>{text}</pre>
    </details>
  );
}
