import { useMemo } from 'react';
import katex from 'katex';
import 'katex/dist/katex.min.css';

// `tex` is untrusted (LLM chat output). `trust: true` would let \href, \url,
// \includegraphics and \htmlClass inject arbitrary markup/URLs into the live DOM,
// so it stays off and `throwOnError` routes rejected input to a plain-text
// fallback that React escapes.
function render(tex: string, displayMode: boolean): string | null {
  try {
    return katex.renderToString(tex, {
      throwOnError: true,
      displayMode,
      trust: false,
    });
  } catch {
    return null;
  }
}

const fallbackStyle: React.CSSProperties = {
  color: 'var(--error)',
  fontSize: 'var(--font-2xs)',
};

export const MathBlock = KatexMathBlock;
export const MathInline = KatexMathInline;

interface KatexMathInlineProps {
  tex: string;
}

export function KatexMathInline({ tex }: KatexMathInlineProps) {
  const html = useMemo(() => render(tex, false), [tex]);

  if (html === null) {
    return <span style={fallbackStyle}>{tex}</span>;
  }

  return (
    <span
      dangerouslySetInnerHTML={{ __html: html }}
      style={{ display: 'inline', fontSize: 'inherit', color: 'inherit' }}
    />
  );
}

interface KatexMathBlockProps {
  tex: string;
}

export function KatexMathBlock({ tex }: KatexMathBlockProps) {
  const html = useMemo(() => render(tex, true), [tex]);

  if (html === null) {
    return <span style={fallbackStyle}>{tex}</span>;
  }

  return (
    <div
      dangerouslySetInnerHTML={{ __html: html }}
      style={{
        margin: '12px 0',
        padding: '8px 0',
        display: 'flex',
        justifyContent: 'center',
        overflowX: 'auto',
      }}
    />
  );
}
