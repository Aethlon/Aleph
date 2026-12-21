import { type CSSProperties, type ReactNode } from 'react';
import { Loader } from '../../motion/primitives/Loader';

export type StateTone = 'default' | 'error';

export interface StateBlockProps {
  /** Glyph shown above the sentence. */
  icon: ReactNode;
  /** One plain sentence describing the state. */
  sentence: string;
  /** Optional second sentence that explains scope or what will appear here. */
  hint?: string;
  /** One action (the guide allows exactly one). */
  action?: ReactNode;
  /** Render the shared running indicator instead of an action. */
  busy?: boolean;
  tone?: StateTone;
  style?: CSSProperties;
}

/**
 * Guide §13 empty / loading / error state: icon + one sentence + one action.
 * Token-only, so it follows every theme. This is the canonical version; the
 * local copies in AgentPanel and PanelChrome now delegate here.
 */
export function StateBlock({
  icon,
  sentence,
  hint,
  action,
  busy,
  tone = 'default',
  style,
}: StateBlockProps) {
  return (
    <div
      role={tone === 'error' ? 'alert' : busy ? 'status' : undefined}
      style={{
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'center',
        justifyContent: 'center',
        gap: 10,
        padding: '32px 20px',
        textAlign: 'center',
        ...style,
      }}
    >
      <span
        aria-hidden
        style={{ color: tone === 'error' ? 'var(--error)' : 'var(--text-dim)', display: 'flex' }}
      >
        {icon}
      </span>
      <span
        style={{
          fontFamily: 'var(--font-sans)',
          fontSize: 'var(--font-xs)',
          color: 'var(--text-main)',
          maxWidth: 340,
          lineHeight: 1.5,
        }}
      >
        {sentence}
      </span>
      {hint ? (
        <span
          style={{
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-2xs)',
            color: 'var(--text-dim)',
            maxWidth: 340,
            lineHeight: 1.5,
          }}
        >
          {hint}
        </span>
      ) : null}
      {busy ? <Loader variant="dots" size={4} gap={3} tone="accent" /> : action}
    </div>
  );
}
