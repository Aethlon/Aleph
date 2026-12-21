import React, { useRef, useEffect, useState } from 'react';

interface StreamingTextProps {
  content: string;
  isStreaming: boolean;
  className?: string;
}

function parseMarkdownSafe(text: string): React.ReactNode[] {
  if (!text) return [];
  const nodes: React.ReactNode[] = [];
  const lines = text.split('\n');
  let i = 0;
  let inCodeBlock = false;
  let codeBuffer = '';

  for (const line of lines) {
    if (line.startsWith('```')) {
      if (inCodeBlock) {
        nodes.push(
          <pre key={`code-${i}`} className="streaming-code-block">
            <code>{codeBuffer}</code>
          </pre>
        );
        codeBuffer = '';
        inCodeBlock = false;
      } else {
        inCodeBlock = true;
      }
      i++;
      continue;
    }
    if (inCodeBlock) {
      codeBuffer += (codeBuffer ? '\n' : '') + line;
      i++;
      continue;
    }

    if (line.startsWith('## ')) {
      nodes.push(<h3 key={`h-${i}`} className="streaming-h3">{line.slice(3)}</h3>);
    } else if (line.startsWith('### ')) {
      nodes.push(<h4 key={`h-${i}`} className="streaming-h4">{line.slice(4)}</h4>);
    } else if (line.startsWith('- ')) {
      nodes.push(<li key={`li-${i}`} className="streaming-li">{line.slice(2)}</li>);
    } else if (line.startsWith('> ')) {
      nodes.push(<blockquote key={`bq-${i}`} className="streaming-blockquote">{line.slice(2)}</blockquote>);
    } else if (line.match(/^\d+\.\s/)) {
      nodes.push(<li key={`ol-${i}`} className="streaming-li">{line.replace(/^\d+\.\s/, '')}</li>);
    } else if (line.trim() === '') {
      if (i > 0) nodes.push(<br key={`br-${i}`} />);
    } else {
      const rendered = renderInline(line);
      nodes.push(<p key={`p-${i}`} className="streaming-p">{rendered}</p>);
    }
    i++;
  }

  if (inCodeBlock && codeBuffer) {
    nodes.push(
      <pre key="code-final" className="streaming-code-block">
        <code>{codeBuffer}</code>
        {codeBuffer && <span className="streaming-cursor" />}
      </pre>
    );
  }

  return nodes;
}

function renderInline(text: string): React.ReactNode[] {
  const parts: React.ReactNode[] = [];
  const remaining = text;
  let key = 0;

  const inlineRegex = /(`[^`]+`)|(\*\*[^*]+\*\*)|(\*[^*]+\*)|(\[[^\]]+\]\([^)]+\))/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = inlineRegex.exec(remaining)) !== null) {
    if (match.index > lastIndex) {
      parts.push(remaining.slice(lastIndex, match.index));
    }
    if (match[1]) {
      parts.push(<code key={`c-${key}`} className="inline-code">{match[1].slice(1, -1)}</code>);
    } else if (match[2]) {
      parts.push(<strong key={`b-${key}`}>{match[2].slice(2, -2)}</strong>);
    } else if (match[3]) {
      parts.push(<em key={`i-${key}`}>{match[3].slice(1, -1)}</em>);
    } else if (match[4]) {
      const linkText = match[4].match(/\[([^\]]+)\]/)?.[1] || '';
      const linkUrl = match[4].match(/\(([^)]+)\)/)?.[1] || '';
      parts.push(<a key={`a-${key}`} href={linkUrl} target="_blank" rel="noopener noreferrer">{linkText}</a>);
    }
    key++;
    lastIndex = match.index + match[0].length;
  }
  if (lastIndex < text.length) {
    parts.push(remaining.slice(lastIndex));
  }
  return parts;
}

export function StreamingText({ content, isStreaming, className = '' }: StreamingTextProps) {
  const endRef = useRef<HTMLSpanElement>(null);
  const [showCursor, setShowCursor] = useState(true);

  // Live text accumulates in a ref and is flushed to the DOM at most once per
  // animation frame, coalescing rapid deltas.
  const contentRef = useRef(content);
  const rafRef = useRef<number | null>(null);
  const [displayed, setDisplayed] = useState(content);

  useEffect(() => {
    contentRef.current = content;
    if (!isStreaming) {
      if (rafRef.current != null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
      setDisplayed(content);
      return;
    }
    if (rafRef.current == null) {
      rafRef.current = requestAnimationFrame(() => {
        rafRef.current = null;
        setDisplayed(contentRef.current);
      });
    }
  }, [content, isStreaming]);

  useEffect(() => {
    return () => {
      if (rafRef.current != null) cancelAnimationFrame(rafRef.current);
    };
  }, []);

  useEffect(() => {
    if (endRef.current) {
      endRef.current.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
  }, [displayed]);

  useEffect(() => {
    if (!isStreaming) {
      setShowCursor(false);
      return;
    }
    const interval = setInterval(() => {
      setShowCursor((prev) => !prev);
    }, 530);
    return () => clearInterval(interval);
  }, [isStreaming]);

  return (
    <div className={`streaming-text ${className} ${isStreaming ? 'is-streaming' : 'is-complete'}`}>
      {isStreaming ? (
        <span style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>{displayed}</span>
      ) : (
        parseMarkdownSafe(content)
      )}
      {isStreaming && showCursor && (
        <span ref={endRef} className="streaming-cursor" aria-hidden="true" />
      )}
    </div>
  );
}
