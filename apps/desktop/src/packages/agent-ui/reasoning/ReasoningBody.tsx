import type { ReactNode } from 'react';
import { reasoningFrom } from './trace';
import '../agent-ui-controls.css';

/**
 * ReasoningBody — renders only reasoning the model actually supplied.
 *
 * `reasoningFrom` is the gate: absent or whitespace-only text renders nothing,
 * so the transcript never claims the model reasoned when it did not. The text
 * is plain prose (pre-wrapped), never re-parsed as markdown.
 */
export interface ReasoningBodyProps {
  text?: string | null;
  /** Caller-provided content, used only when `text` is absent. */
  children?: ReactNode;
  id?: string;
  maxHeight?: number;
  ariaLabel?: string;
  className?: string;
}

export default function ReasoningBody({
  text,
  children,
  id,
  maxHeight,
  ariaLabel = 'Reasoning',
  className,
}: ReasoningBodyProps) {
  const trace = reasoningFrom({ reasoning: text });
  if (!trace && !children) return null;

  return (
    <div
      id={id}
      role="note"
      aria-label={ariaLabel}
      className={`haru-au-reasoning-body${maxHeight ? ' haru-au-scroll' : ''}${className ? ` ${className}` : ''}`}
      style={maxHeight ? { maxHeight, overflowY: 'auto' } : undefined}
    >
      {trace ? trace.text : children}
    </div>
  );
}
