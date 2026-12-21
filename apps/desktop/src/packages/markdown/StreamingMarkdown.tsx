import * as React from 'react';
import { MarkdownRenderer, type MarkdownProps } from './MarkdownRenderer';
import { RenderBoundary } from './ErrorBoundary';

export interface StreamingMarkdownProps extends MarkdownProps {
  /** True while tokens are still arriving. */
  streaming?: boolean;
}

/**
 * Markdown for a live token stream.
 *
 * The parser already treats an unterminated fence as a code block and an open
 * `haru-ui` payload as pending, so partial input is expected, not exceptional.
 * This wrapper adds the last line of defence: if any block throws on a
 * half-written payload, the boundary retries as soon as the text changes and
 * falls back to the raw source in the meantime. It never unmounts the message.
 */
export const StreamingMarkdown = React.memo(function StreamingMarkdown({
  children,
  streaming = true,
  ...props
}: StreamingMarkdownProps) {
  return (
    <div
      className="haru-md-streaming"
      data-streaming={streaming || undefined}
      aria-busy={streaming || undefined}
    >
      <RenderBoundary
        resetKey={children}
        fallback={<pre className="haru-md-stream-fallback">{children}</pre>}
      >
        <MarkdownRenderer {...props}>{children}</MarkdownRenderer>
      </RenderBoundary>
    </div>
  );
});
