// Shared borderless chrome for the three new surfaces (cost / impact / git).
//
// Lives under `cost/` only because those three directories are the entire set
// of paths this change is allowed to create; nothing here is cost-specific.
// Everything follows UI_STYLE_GUIDE §1 and §5: no chrome borders (depth comes
// from the surface ladder + overlays), colours only through `var(--*)` tokens,
// animations on `[0.16, 1, 0.3, 1]` under 240ms, and running states rendered
// with `ProgressDots` rather than a spinner.
import { type ReactNode } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import type { Icon as IconComponent } from '@phosphor-icons/react';
import {
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import ProgressDots from '../agentic/ProgressDots';
import { FONTS } from '../agentic/constants';

export const EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];

export type Tone = 'default' | 'accent' | 'warning' | 'error' | 'success';

export function toneColor(tone: Tone): string {
  switch (tone) {
    case 'accent':
      return 'var(--accent)';
    case 'warning':
      return 'var(--warning)';
    case 'error':
      return 'var(--error)';
    case 'success':
      return 'var(--success)';
    default:
      return 'var(--text-dim)';
  }
}

/** Panel body: one surface step down from the dock card, no border. */
export function PanelBody({ children, style }: { children: ReactNode; style?: React.CSSProperties }) {
  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 10,
        padding: 12,
        minHeight: 0,
        overflowY: 'auto',
        ...style,
      }}
    >
      {children}
    </div>
  );
}

export function PanelHeader({
  title,
  subtitle,
  icon,
  actions,
}: {
  title: string;
  subtitle?: string;
  icon?: IconComponent;
  actions?: ReactNode;
}) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        padding: '10px 12px 8px',
        flex: '0 0 auto',
      }}
    >
      {icon ? (
        <span style={{ display: 'flex', color: 'var(--text-dim)' }}>
          <PhosphorIcon icon={icon} size={14} strokeWidth={1.6} color="currentColor" />
        </span>
      ) : null}
      <span style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0, flex: 1 }}>
        <span
          style={{
            fontFamily: FONTS.sans,
            fontSize: 'var(--font-sm)',
            fontWeight: 600,
            color: 'var(--text-main)',
            letterSpacing: '0.01em',
          }}
        >
          {title}
        </span>
        {subtitle ? (
          <span
            style={{
              fontFamily: FONTS.sans,
              fontSize: 'var(--font-2xs)',
              color: 'var(--text-dim)',
              lineHeight: 1.4,
            }}
          >
            {subtitle}
          </span>
        ) : null}
      </span>
      {actions}
    </div>
  );
}

export function SectionLabel({ children, tone = 'default' }: { children: ReactNode; tone?: Tone }) {
  return (
    <span
      style={{
        fontFamily: FONTS.sans,
        fontSize: 'var(--font-3xs)',
        fontWeight: 600,
        letterSpacing: '0.08em',
        textTransform: 'uppercase',
        color: toneColor(tone),
      }}
    >
      {children}
    </span>
  );
}

export function GhostButton({
  title,
  onClick,
  children,
  tone = 'default',
  disabled,
  busy,
  active,
}: {
  title: string;
  onClick: () => void;
  children: ReactNode;
  tone?: Tone;
  disabled?: boolean;
  busy?: boolean;
  active?: boolean;
}) {
  const inert = Boolean(disabled || busy);
  return (
    <motion.button
      type="button"
      onClick={onClick}
      disabled={inert}
      title={title}
      aria-label={title}
      aria-busy={busy || undefined}
      whileTap={inert ? undefined : { scale: 0.94 }}
      transition={{ duration: 0.14, ease: EASE }}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 5,
        padding: '3px 8px',
        borderRadius: 6,
        background: active ? 'var(--overlay-active)' : 'transparent',
        color: active ? 'var(--accent)' : toneColor(tone),
        fontFamily: FONTS.sans,
        fontSize: 'var(--font-2xs)',
        lineHeight: 1.5,
        cursor: inert ? 'default' : 'pointer',
        opacity: inert ? 0.45 : 1,
        whiteSpace: 'nowrap',
      }}
      onMouseEnter={(e) => {
        if (!inert) e.currentTarget.style.background = 'var(--overlay-hover)';
      }}
      onMouseLeave={(e) => {
        if (!inert) e.currentTarget.style.background = active ? 'var(--overlay-active)' : 'transparent';
      }}
    >
      {busy ? <ProgressDots size={3} gap={2} /> : children}
    </motion.button>
  );
}

/** Guide §5 empty state: icon + one sentence + one action. Promoted to the
 *  shared design system; kept exported here for existing call sites. */
export { StateBlock } from '../../packages/ui/patterns/StateBlock';

/**
 * Real error state, never a silent no-op. The raw backend text is kept visible
 * in a `<details>`-less subtitle so a failure is diagnosable without opening
 * devtools; callers pass the sentence they want the user to read.
 */
export function ErrorBlock({
  sentence,
  detail,
  onRetry,
  tone = 'error',
}: {
  sentence: string;
  detail?: string | null;
  onRetry?: () => void;
  tone?: Tone;
}) {
  return (
    <motion.div
      role="alert"
      initial={{ opacity: 0, y: -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2, ease: EASE }}
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 6,
        padding: '9px 10px',
        borderRadius: 8,
        background: 'var(--overlay-hover)',
        boxShadow: `inset 0 0 0 1px color-mix(in oklch, ${toneColor(tone)} 34%, transparent)`,
      }}
    >
      <span style={{ display: 'flex', alignItems: 'flex-start', gap: 6 }}>
        <span style={{ color: toneColor(tone), display: 'flex', paddingTop: 1 }}>
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </span>
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-main)', lineHeight: 1.45 }}>
          {sentence}
        </span>
      </span>
      {detail ? (
        <span
          style={{
            fontFamily: FONTS.mono,
            fontSize: 'var(--font-3xs)',
            color: 'var(--text-dim)',
            lineHeight: 1.45,
            wordBreak: 'break-word',
            paddingLeft: 19,
          }}
        >
          {detail}
        </span>
      ) : null}
      {onRetry ? (
        <span style={{ paddingLeft: 19 }}>
          <GhostButton title="Try again" onClick={onRetry} tone={tone}>
            Try again
          </GhostButton>
        </span>
      ) : null}
    </motion.div>
  );
}

/** Label/value pair; the layout the summary grids in all three panels use. */
export function Stat({
  label,
  value,
  tone = 'default',
  hint,
}: {
  label: string;
  value: string;
  tone?: Tone;
  hint?: string;
}) {
  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 2,
        padding: '7px 9px',
        borderRadius: 7,
        background: 'var(--bg-base)',
        minWidth: 0,
      }}
      title={hint}
    >
      <span
        style={{
          fontFamily: FONTS.sans,
          fontSize: 'var(--font-3xs)',
          letterSpacing: '0.07em',
          textTransform: 'uppercase',
          color: 'var(--text-dim)',
        }}
      >
        {label}
      </span>
      <span
        style={{
          fontFamily: FONTS.mono,
          fontSize: 'var(--font-sm)',
          color: tone === 'default' ? 'var(--text-main)' : toneColor(tone),
          lineHeight: 1.3,
        }}
      >
        {value}
      </span>
    </div>
  );
}

/** Hairline divider via the dock-ring token - never a layout border. */
export function Divider() {
  return (
    <span
      aria-hidden
      style={{
        display: 'block',
        height: 1,
        background: 'var(--dock-ring)',
        flex: '0 0 auto',
      }}
    />
  );
}
