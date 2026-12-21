import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { copyText, COPY_FEEDBACK_MS, type CopyState } from './copy';

export type TerminalStatus = 'ok' | 'err' | 'info';

export interface TerminalOutputProps {
  /** The command that produced the output. Omit for bare output. */
  command?: string;
  output: string;
  status?: TerminalStatus;
  /** Max body height before it scrolls. */
  maxHeight?: number;
  /** Show a copy action beside the command line. */
  copyable?: boolean;
  style?: CSSProperties;
}

const STATUS_COLOR: Record<TerminalStatus, string> = {
  ok: 'var(--success)',
  err: 'var(--error)',
  info: 'var(--text-dim)',
};

/** Copy control that reports the clipboard's real outcome (never a fake "Copied"). */
function TerminalCopyButton({ text }: { text: string }) {
  const [state, setState] = useState<CopyState>('idle');
  const timer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    [],
  );
  const label = state === 'copied' ? 'Copied' : state === 'failed' ? 'Copy failed' : 'Copy';
  return (
    <button
      type="button"
      aria-label={`Copy command${state === 'idle' ? '' : ` (${label})`}`}
      aria-live="polite"
      onClick={() => {
        void copyText(text).then((ok) => {
          setState(ok ? 'copied' : 'failed');
          if (timer.current !== null) window.clearTimeout(timer.current);
          timer.current = window.setTimeout(() => setState('idle'), COPY_FEEDBACK_MS);
        });
      }}
      style={{
        flexShrink: 0,
        padding: '2px 6px',
        borderRadius: 'var(--radius-sm, 6px)',
        border: '1px solid var(--border-subtle)',
        background: 'transparent',
        color: state === 'failed' ? 'var(--error)' : state === 'copied' ? 'var(--success)' : 'var(--text-dim)',
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-3xs)',
        cursor: 'pointer',
      }}
    >
      {label}
    </button>
  );
}

/**
 * A quiet terminal transcript: the command line, then its output. It is
 * read-only; running a command is the shell job's job, not the transcript's.
 */
export function TerminalOutput({
  command,
  output,
  status = 'ok',
  maxHeight = 260,
  copyable = false,
  style,
}: TerminalOutputProps) {
  return (
    <div
      className="haru-terminal-output"
      data-status={status}
      style={{
        margin: '8px 0',
        borderRadius: 'var(--radius-button)',
        background: 'var(--bg-surface)',
        border: '1px solid var(--border-subtle)',
        overflow: 'hidden',
        fontFamily: 'var(--font-mono, monospace)',
        fontSize: 'var(--font-xs)',
        lineHeight: 1.6,
        ...style,
      }}
    >
      {command && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 8,
            padding: '6px 10px',
            borderBottom: '1px solid var(--border-subtle)',
            color: 'var(--text-muted)',
            overflowX: 'auto',
            whiteSpace: 'nowrap',
          }}
        >
          <span aria-hidden="true" style={{ color: STATUS_COLOR[status] }}>
            $
          </span>
          <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{command}</span>
          {copyable && <TerminalCopyButton text={command} />}
        </div>
      )}
      <pre
        style={{
          margin: 0,
          padding: '9px 11px',
          maxHeight,
          overflow: 'auto',
          color: 'var(--text-muted)',
          whiteSpace: 'pre-wrap',
          overflowWrap: 'anywhere',
        }}
      >
        {output}
      </pre>
    </div>
  );
}
