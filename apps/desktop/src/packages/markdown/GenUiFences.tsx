import { useMemo } from 'react';
import GenUiWidget from './GenUIRenderer';

/**
 * Reasoning text is plain prose, not markdown, so a `haru-ui` fence the model
 * wrote inside its thought used to stay a wall of raw JSON. This splits only
 * closed `haru-ui` fences out of the text and renders them through the normal
 * GenUI renderer; every other character keeps the caller's own styling.
 *
 * Streaming-safe: a fence without its closing backticks is text, so a partial
 * thought never mounts a widget.
 */

export interface GenUiFenceSegment {
  kind: 'text' | 'genui';
  value: string;
}

/** One reasoning trace should not turn into a dashboard. */
export const MAX_GENUI_FENCES_PER_TEXT = 3;

const GENUI_FENCE = /```[ \t]*(?:haru-ui|genui|widget|ui-widget)(?:[ \t]+[^\r\n`]*)?[ \t]*\r?\n([\s\S]*?)```/gi;

export function splitGenUiFences(text: string): GenUiFenceSegment[] {
  const segments: GenUiFenceSegment[] = [];
  let last = 0;
  let rendered = 0;
  for (const match of text.matchAll(GENUI_FENCE)) {
    const start = match.index ?? 0;
    const source = match[1] ?? '';
    if (!source.trim()) continue;
    if (rendered >= MAX_GENUI_FENCES_PER_TEXT) break;
    if (start > last) segments.push({ kind: 'text', value: text.slice(last, start) });
    segments.push({ kind: 'genui', value: source });
    rendered += 1;
    last = start + match[0].length;
  }
  if (last < text.length) segments.push({ kind: 'text', value: text.slice(last) });
  return segments;
}

export function GenUiFenceText({ text }: { text: string }) {
  const segments = useMemo(() => splitGenUiFences(text), [text]);
  const hasWidget = segments.some((segment) => segment.kind === 'genui');
  if (!hasWidget) return <>{text}</>;
  return (
    <>
      {segments.map((segment, index) =>
        segment.kind === 'genui' ? (
          <GenUiWidget key={`genui-${index}`} source={segment.value} closed />
        ) : (
          <span key={`text-${index}`}>{segment.value}</span>
        ),
      )}
    </>
  );
}

export interface SalvagedGenUiFence {
  title?: string;
  artifactId?: string;
}

/**
 * Metadata from an unterminated genui fence. A persisted tool result is
 * clipped at 16k characters, so a large diagram loses its closing fence (and
 * its JSON is no longer parseable) but keeps the leading title/artifactId.
 * Returns null for a closed fence: the normal splitter owns that one.
 */
export function salvageGenUiFence(text: string): SalvagedGenUiFence | null {
  const open = /```[ \t]*(?:haru-ui|genui|widget|ui-widget)[^\r\n]*\r?\n/i.exec(text);
  if (!open) return null;
  const body = text.slice((open.index ?? 0) + open[0].length);
  if (body.includes('```')) return null;
  const read = (key: string): string | undefined => {
    const match = new RegExp(`"${key}"\\s*:\\s*"((?:[^"\\\\]|\\\\.)+)"`).exec(body);
    if (!match) return undefined;
    try {
      return JSON.parse(`"${match[1]}"`) as string;
    } catch {
      return match[1];
    }
  };
  const title = read('title');
  const artifactId = read('artifactId');
  if (!title && !artifactId) return null;
  return { title, artifactId };
}
