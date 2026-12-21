// Shared surface vocabulary for the two Run & Debug surfaces: the rail panel
// (`DebugPanel.tsx`) and the bottom-dock console (`DebugConsole.tsx`).
//
// WHY A THIRD FILE: both surfaces have to make the same statement about the
// session. "Running" must not be a green word in one and a grey word in the
// other, the collapsible section header must be the same control, and the
// "nothing here yet" block must be the same icon+sentence+action triple
// (docs/UI_STYLE_GUIDE.md §5). When each component owned its own copy they
// drifted - the panel grew a one-line grey placeholder the console did not
// have. So the phase record, its glyph, the section header, the section body
// and the empty block live here and both surfaces render them.
//
// The `haru-debug-*` classes below are defined in `run-debug.css`. That sheet's
// guard (`__tests__/runDebugStylesheet.test.ts`) reads THIS file's source as
// well as the two components', so a class used here and defined nowhere fails
// exactly like one used in the panel.
import type { KeyboardEvent, ReactNode } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import {
  WarningCircleIcon as Alert02Icon,
  CaretDownIcon as ArrowDown01Icon,
  CaretUpIcon as ArrowUp01Icon,
  CircleIcon,
  PauseIcon,
  PlayIcon,
  RocketIcon as Rocket01Icon,
  StopCircleIcon,
} from '@phosphor-icons/react';
import ProgressDots from '../agentic/ProgressDots';
import type { DebugSessionState } from '../../store/debugStore';

/** The five session states from the store, plus the no-session idle one. */
export type DebugPhase = 'idle' | DebugSessionState['status'];

export interface PhaseInfo {
  /** Sentence-case word for the status strip. */
  label: string;
  /** A `var(--*)` token and never a literal - 16 themes depend on it. */
  tone: string;
  /** Static state icon. Replaced by `ProgressDots` while `busy`. */
  glyph: IconSvgElement;
  /** True while the state is in flight (guide §5: running = ProgressDots). */
  busy: boolean;
  /** One clause saying what the state actually means. */
  hint: string;
}

/**
 * The one place a session state is named, toned and described. The panel and
 * the console both read it, so "paused" cannot mean two different things on
 * two surfaces, and a new state cannot be added to one and forgotten in the
 * other.
 */
export const DEBUG_PHASES: Record<DebugPhase, PhaseInfo> = {
  idle: {
    label: 'No session',
    tone: 'var(--text-dim)',
    glyph: CircleIcon,
    busy: false,
    hint: 'Pick a configuration below and press Start.',
  },
  starting: {
    label: 'Starting',
    tone: 'var(--warning)',
    glyph: Rocket01Icon,
    busy: true,
    hint: 'Handing the configuration to the adapter.',
  },
  running: {
    label: 'Running',
    tone: 'var(--success)',
    glyph: PlayIcon,
    busy: true,
    hint: 'The debuggee is running free. It stops on a breakpoint.',
  },
  paused: {
    label: 'Paused',
    tone: 'var(--warning)',
    glyph: PauseIcon,
    busy: false,
    hint: 'Stopped inside the debuggee. Step, inspect, continue.',
  },
  terminated: {
    label: 'Stopped',
    tone: 'var(--text-dim)',
    glyph: StopCircleIcon,
    busy: false,
    hint: 'The session ended. Start again to debug.',
  },
  error: {
    label: 'Failed',
    tone: 'var(--error)',
    glyph: Alert02Icon,
    busy: false,
    hint: 'The adapter did not start.',
  },
};

/** No session is a state too - the strip never disappears. */
export function phaseOf(session: DebugSessionState | null): DebugPhase {
  return session ? session.status : 'idle';
}

/** True while a session exists that still accepts instructions. */
export function isLiveSession(
  session: DebugSessionState | null,
): session is DebugSessionState {
  return !!session && session.status !== 'terminated' && session.status !== 'error';
}

/** Raised by an empty state in one surface when the answer lives in another. */
export const FOCUS_LAUNCH_EVENT = 'haru:focus-launch-config';
/** The console's empty state asks the shell to open the Run & Debug panel. */
export const OPEN_DEBUG_PANEL_EVENT = 'haru:open-debug-panel';

/**
 * The state mark: `ProgressDots` while something is in flight, a static icon
 * otherwise (guide §5 - never a spinner, never a rotating glyph). `tone` is
 * passed separately so both surfaces paint the mark in the same token.
 */
export function PhaseGlyph({ phase, tone }: { phase: DebugPhase; tone?: string }) {
  const info = DEBUG_PHASES[phase];
  const color = tone ?? info.tone;
  if (info.busy) return <ProgressDots size={3} gap={2} style={{ color }} />;
  return <PhosphorIcon icon={info.glyph} size={12} strokeWidth={1.6} color={color} />;
}

/**
 * One collapsible header for both surfaces: chevron, glyph, label, count, then
 * right-aligned actions. The count is always rendered - `(0)` is information,
 * an absent number is not - and the whole 24px row is the hit target so the
 * affordance is not the 11px chevron alone. Enter/Space mirror the click.
 */
export function SectionHeader({
  icon,
  label,
  count,
  open,
  onToggle,
  actions,
}: {
  icon: IconSvgElement;
  label: string;
  count: number;
  open: boolean;
  onToggle: () => void;
  actions?: ReactNode;
}) {
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    e.preventDefault();
    onToggle();
  };
  return (
    <div
      className="haru-debug-section-head"
      role="button"
      tabIndex={0}
      aria-expanded={open}
      title={`${label} - ${open ? 'collapse' : 'expand'}`}
      onClick={onToggle}
      onKeyDown={onKeyDown}
    >
      <PhosphorIcon
        icon={open ? ArrowDown01Icon : ArrowUp01Icon}
        size={11}
        strokeWidth={1.8}
        className="haru-debug-section-chevron"
        data-open={open}
      />
      <PhosphorIcon icon={icon} size={12} strokeWidth={1.4} className="haru-debug-section-icon" />
      <span className="haru-debug-section-title">{label}</span>
      <span className="haru-debug-section-count">({count})</span>
      {actions ? <span className="haru-debug-section-actions">{actions}</span> : null}
    </div>
  );
}

/**
 * The body of a section. Mounted only while open, so the fade is the collapse
 * cue as well: 140ms on the guide's ease, well inside the 240ms budget.
 */
export function SectionBody({ children }: { children: ReactNode }) {
  return (
    <motion.div
      className="haru-debug-section-body"
      initial={{ opacity: 0, y: -3 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
    >
      {children}
    </motion.div>
  );
}

/**
 * Guide §5 empty state: icon + one sentence + at most one action. `haru-empty`
 * and its parts are the rail-wide vocabulary (`styles/workspace.css`), so a
 * debug section that is empty looks like every other empty panel in the shell;
 * `haru-debug-empty-state` only tightens the padding for a 260px-wide section.
 */
export function EmptyState({
  icon,
  sentence,
  hint,
  action,
}: {
  icon: IconSvgElement;
  sentence: string;
  hint?: string;
  action?: ReactNode;
}) {
  return (
    <div className="haru-empty haru-debug-empty-state">
      <span className="haru-empty-icon">
        <PhosphorIcon icon={icon} size={20} strokeWidth={1.3} />
      </span>
      <span className="haru-empty-sentence">{sentence}</span>
      {hint ? <span className="haru-empty-hint">{hint}</span> : null}
      {action}
    </div>
  );
}

/**
 * A footnote under a list. Used where the UI refuses to imply something it
 * cannot know - the two breakpoint caveats and the stack-frame caveat - so the
 * limitation is stated once, next to the thing it qualifies, instead of being
 * silently papered over.
 */
export function Note({
  tone = 'dim',
  icon,
  children,
}: {
  tone?: 'dim' | 'warning';
  icon?: IconSvgElement;
  children: ReactNode;
}) {
  return (
    <div className="haru-debug-note" data-tone={tone} role="note">
      {icon ? <PhosphorIcon icon={icon} size={11} strokeWidth={1.5} /> : null}
      <span>{children}</span>
    </div>
  );
}