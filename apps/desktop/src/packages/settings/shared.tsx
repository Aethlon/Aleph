import { useEffect, useId, useRef, useState } from 'react';
import { motion, type Transition, type Variants } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Button } from '../../components/ui/button';
import { Select } from '../../components/ui/Select';
import {
  GearIcon as Settings02Icon,
  ToggleRightIcon as ToggleOnIcon,
  ToggleLeftIcon as ToggleOffIcon,
} from '@phosphor-icons/react';

/* --- Design tokens (System 02 v2) --- */

export const easeSnappy: Transition = { type: 'tween', ease: [0.4, 0, 0.2, 1], duration: 0.2 };
export const easeSmooth: Transition = { type: 'tween', ease: [0.16, 1, 0.3, 1], duration: 0.24 };
export const easeExit: Transition = { type: 'tween', ease: [0.4, 0, 1, 1], duration: 0.2 };

export const staggerContainer: Variants = {
  hidden: { opacity: 0 },
  visible: { opacity: 1, transition: { staggerChildren: 0.06 } },
};
export const fadeUp: Variants = {
  hidden: { opacity: 0, y: 8 },
  visible: { opacity: 1, y: 0, transition: easeSmooth },
};

export const F = {
  sans: 'var(--font-sans)',
  mono: 'var(--font-mono)',
  dot: 'var(--font-dotmatrix)',
};

/** Turn raw provider error text into a short, actionable hint. */
export function friendlyProviderError(msg: string): string {
  const m = msg || '';
  if (/401|403|authentication|unauthorized|invalid.*key|api key/i.test(m)) return 'Bad API key';
  if (/402|insufficient|balance|governor/i.test(m)) return 'Balance low - top up the provider account';
  if (/429|rate.?limit|throttl/i.test(m)) return 'Rate limited - wait a moment';
  if (/timeout|timed out|etimedout|connection/i.test(m)) return 'Network error - check base URL';
  return m.length > 90 ? `${m.slice(0, 87)}…` : m;
}

/**
 * One line of display text for a thrown value.
 *
 * Tabs used to carry six near-identical copies of this; the differences were
 * accidental (some dropped an empty message, some printed "unknown error").
 */
export function errorText(cause: unknown, fallback = 'The request could not be completed.'): string {
  const text = cause instanceof Error ? cause.message : cause == null ? '' : String(cause);
  return text.trim() || fallback;
}

/** Neutral inline button for tabs that need a plain element, not <GhostButton>. */
export function ghostButtonStyle(): React.CSSProperties {
  return {
    display: 'flex', alignItems: 'center', gap: 6,
    background: 'var(--bg-card)', border: '1px solid var(--border)',
    color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 500,
    cursor: 'pointer', padding: '6px 14px', borderRadius: '6px',
    transition: 'all 0.15s ease',
  };
}

/** Small mono status chip (server state, mode, counts). */
export function chipStyle(background: string, color: string): React.CSSProperties {
  return {
    fontSize: 'var(--font-3xs)', fontFamily: F.mono, padding: '1px 6px', borderRadius: 'var(--radius-pill)',
    background, color, letterSpacing: '0.04em', flexShrink: 0,
  };
}

/* --- Shared UI components --- */

const FOCUSABLE =
  'a[href],button:not([disabled]),textarea:not([disabled]),input:not([disabled]),select:not([disabled]),[tabindex]:not([tabindex="-1"])';

/**
 * Focus contract for a custom dialog (the same one the canonical `Modal`
 * implements): focus moves inside on open, Tab stays inside, Escape closes,
 * and the control that had focus before is focused again on close.
 *
 * The close callback is read through a ref so an inline arrow does not
 * re-run the effect (and bounce focus) on every render.
 */
export function useDialogFocus(
  panelRef: React.RefObject<HTMLElement | null>,
  onClose: () => void,
  open = true,
): void {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const restore = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const panel = panelRef.current;
    const focusables = () =>
      Array.from(panel?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(
        (node) => node.getClientRects().length > 0,
      );
    const raf = requestAnimationFrame(() => {
      const target =
        panel?.querySelector<HTMLElement>('input:not([disabled]),textarea:not([disabled]),select:not([disabled])') ??
        focusables()[0] ??
        panel;
      target?.focus();
    });

    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closeRef.current();
        return;
      }
      if (event.key !== 'Tab' || !panel) return;
      const items = focusables();
      if (items.length === 0) {
        event.preventDefault();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || !panel.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !panel.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKey, true);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('keydown', onKey, true);
      restore?.focus?.();
    };
  }, [open, panelRef]);
}

export function Section({ title, action, children }: {
  title: string;
  /** Optional trailing control (a per-group reset lives here). */
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <motion.div
      className="haru-settings-section"
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
    >
      <div className="haru-settings-section-head">
        <h3 className="haru-settings-section-title">{title}</h3>
        {action}
      </div>
      {children}
    </motion.div>
  );
}

export function WizardTitle({ icon: Icon, title }: { icon: typeof Settings02Icon; title: string }) {
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 4 }}>
      <PhosphorIcon icon={Icon} size={16} strokeWidth={1.2} color="var(--text-muted)" />
      <span style={{ fontSize: 'var(--font-md)', fontWeight: 300, color: 'var(--text-main)', fontFamily: F.sans, letterSpacing: '-0.01em' }}>
        {title}
      </span>
    </div>
  );
}

export function WizardNav({ onBack, onNext, nextDisabled }: { onBack: () => void; onNext: () => void; nextDisabled?: boolean }) {
  return (
    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginTop: 24 }}>
      <Button variant="ghost" size="sm" onClick={onBack}>
        Back
      </Button>
      <Button size="sm" onClick={onNext} disabled={nextDisabled}>
        Continue
      </Button>
    </div>
  );
}

export function GhostInput({ label, value, onChange, placeholder, type }: {
  label: string; value: string; onChange: (v: string) => void; placeholder?: string; type?: string;
}) {
  const [active, setActive] = useState(false);
  const id = useId();
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
      <label htmlFor={id} style={{
        fontSize: 'var(--font-3xs)', fontFamily: F.mono, fontWeight: 400,
        color: active ? 'var(--text-muted)' : 'var(--text-dim)',
        textTransform: 'uppercase' as const, letterSpacing: '0.1em',
        transition: 'color 0.2s',
      }}>{label}</label>
      <div style={{ position: 'relative' }}>
        <input
          id={id}
          type={type || 'text'}
          value={value}
          onChange={e => onChange(e.target.value)}
          placeholder={placeholder}
          onFocus={() => setActive(true)}
          onBlur={() => setActive(false)}
          style={{
            width: '100%', background: 'transparent', border: 'none',
            color: 'var(--text-main)', fontSize: 'var(--font-sm)', fontFamily: F.sans, fontWeight: 300,
            padding: '8px 0', outline: 'none',
          }}
        />
        <div style={{ height: 1, background: 'var(--border)', position: 'relative' }}>
          <motion.div
            initial={{ scaleX: 0 }}
            animate={{ scaleX: active ? 1 : 0 }}
            transition={easeSnappy}
            style={{
              position: 'absolute', inset: 0,
              background: 'var(--text-muted)',
              transformOrigin: 'left',
            }}
          />
        </div>
      </div>
    </div>
  );
}

export function ModeCard({ icon, label, active, onClick }: { icon: typeof Settings02Icon; label: string; active: boolean; onClick: () => void }) {
  return (
    <motion.button whileHover={{ scale: 1.02, y: -2 }} whileTap={{ scale: 0.97 }} onClick={onClick} transition={easeSnappy}
      style={{
        flex: 1, display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 10,
        padding: '16px 12px', borderRadius: '14px',
        border: active ? '1.5px solid var(--accent)' : '1px solid var(--border)',
        background: active
          ? 'linear-gradient(135deg, color-mix(in srgb, var(--accent) 10%, transparent) 0%, color-mix(in srgb, var(--accent) 4%, transparent) 100%)'
          : 'var(--bg-surface)',
        cursor: 'pointer', transition: 'all 0.25s cubic-bezier(0.4,0,0.2,1)',
        boxShadow: active ? '0 4px 20px color-mix(in srgb, var(--accent) 15%, transparent)' : 'none',
      }}
    >
      <div style={{
        width: 40, height: 40, borderRadius: 'var(--radius-card)',
        background: active
          ? 'linear-gradient(135deg, var(--accent) 0%, color-mix(in srgb, var(--accent-2) 70%, transparent) 100%)'
          : 'var(--bg-hover)',
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        color: active ? 'var(--bg-deep)' : 'var(--text-muted)',
        transition: 'all 0.25s',
      }}>
        <PhosphorIcon icon={icon} size={18} strokeWidth={1.5} color="currentColor" />
      </div>
      <span style={{
        fontSize: 'var(--font-sm)', fontFamily: F.sans,
        fontWeight: active ? 600 : 400,
        color: active ? 'var(--accent)' : 'var(--text-muted)',
      }}>{label}</span>
    </motion.button>
  );
}

export function CustomDropdown({
  value,
  onChange,
  options,
  placeholder = 'Select option',
  disabled,
}: {
  value: string;
  onChange: (val: string) => void;
  options: { value: string; label: string; disabled?: boolean }[];
  placeholder?: string;
  disabled?: boolean;
}) {
  return (
    <Select
      value={value}
      onChange={onChange}
      options={options}
      placeholder={placeholder}
      disabled={disabled}
      style={{ minWidth: 'min(260px, 100%)', maxWidth: '100%' }}
    />
  );
}

/* --- Control kit -----------------------------------------------------------
   Every settings row in HARU is one of these four shapes, so they live here
   rather than being re-invented per tab: a value is either a switch, a bounded
   number, an enum or a button, and each primitive below is the one that matches
   the value's type. A control that cannot show its current value is the defect
   this kit exists to prevent.
   -------------------------------------------------------------------------- */

/** Label + hint on the left, the control on the right. */
export function SettingRow({
  label, hint, children, stacked,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
  /** Control drops below the label (for wide controls like a full-width select). */
  stacked?: boolean;
}) {
  return (
    <div className={`haru-setting-row${stacked ? ' is-stacked' : ''}`}>
      <span className="haru-setting-copy">
        <span className="haru-setting-label">{label}</span>
        {hint && <span className="haru-setting-hint">{hint}</span>}
      </span>
      <span className="haru-setting-control">{children}</span>
    </div>
  );
}

export function Switch({ on, onToggle, label }: { on: boolean; onToggle: () => void; label: string }) {
  return (
    <motion.button
      type="button"
      className="haru-setting-switch"
      onClick={onToggle}
      whileTap={{ scale: 0.96 }}
      transition={easeSnappy}
      role="switch"
      aria-checked={on}
      aria-label={label}
      style={{
        display: 'flex', alignItems: 'center', gap: 7,
        padding: '6px 12px', borderRadius: 'var(--radius-input)',
        border: `1px solid ${on ? 'color-mix(in srgb, var(--accent) 55%, var(--border-strong))' : 'var(--border-subtle)'}`,
        background: on ? 'var(--overlay-active)' : 'transparent',
        color: on ? 'var(--text-main)' : 'var(--text-muted)',
        fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 500,
        cursor: 'pointer', transition: 'all 0.15s ease',
      }}
    >
      <PhosphorIcon icon={on ? ToggleOnIcon : ToggleOffIcon} size={15} strokeWidth={1.5} color="currentColor" />
      <span>{on ? 'On' : 'Off'}</span>
    </motion.button>
  );
}

function clampNumber(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function formatNumber(value: number, step: number): string {
  // A step below 1 means the value is a multiplier (zoom), and 1.4 must not
  // render as "1.4000000000000001" or "1,4".
  return step < 1 ? String(Math.round(value * 100) / 100) : String(Math.round(value));
}

/**
 * A bounded number with two ways in: drag the range, or type the number.
 *
 * The typed draft is the ONLY local state and it is cleared on every commit, so
 * the field always falls back to reading the store - a value that could be typed
 * but not read back is the drift the old sliders could not show.
 */
export function NumberSlider({
  value, min, max, step = 1, suffix = '', ariaLabel, onChange, inputScale = 1, disabled,
}: {
  value: number;
  min: number;
  max: number;
  step?: number;
  suffix?: string;
  ariaLabel: string;
  onChange: (v: number) => void;
  /** The typed field shows `value * inputScale` (percent for a 0-1 multiplier). */
  inputScale?: number;
  disabled?: boolean;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? formatNumber(value * inputScale, step < 1 ? 0.1 : step);

  const commit = (raw: string) => {
    setDraft(null);
    const parsed = Number(raw.trim());
    if (!Number.isFinite(parsed)) return;
    const scaled = clampNumber(parsed, min * inputScale, max * inputScale);
    onChange(scaled / inputScale);
  };

  return (
    <span style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
      <input
        type="range"
        aria-label={ariaLabel}
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(Number(e.target.value))}
        style={{
          width: 150, height: 4, appearance: 'none' as const,
          background: 'var(--border-strong)', borderRadius: 2,
          outline: 'none', accentColor: 'var(--accent-2)',
          cursor: disabled ? 'default' : 'pointer',
        }}
      />
      <span style={{
        display: 'flex', alignItems: 'center', gap: 2,
        padding: '4px 8px', borderRadius: '6px',
        border: '1px solid var(--border)', background: 'var(--bg-card)',
      }}>
        <input
          type="text"
          inputMode="decimal"
          className="haru-setting-number-input"
          aria-label={`${ariaLabel} value`}
          value={shown}
          disabled={disabled}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={(e) => commit(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') { e.preventDefault(); commit((e.target as HTMLInputElement).value); }
            if (e.key === 'Escape') { e.preventDefault(); setDraft(null); }
          }}
          style={{
            width: step < 1 ? 46 : 38, textAlign: 'right' as const,
            background: 'transparent', border: 'none', outline: 'none',
            color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.mono,
          }}
        />
        {suffix && <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.mono }}>{suffix}</span>}
      </span>
    </span>
  );
}

export function Segmented<T extends string | number>({
  value, options, onChange, ariaLabel,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
  ariaLabel: string;
}) {
  const onKeyDown = (event: React.KeyboardEvent<HTMLSpanElement>) => {
    const keys = ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp', 'Home', 'End'];
    if (!keys.includes(event.key) || options.length === 0) return;
    event.preventDefault();
    const current = Math.max(0, options.findIndex((o) => o.value === value));
    let next = current;
    if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = options.length - 1;
    else if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (current + 1) % options.length;
    else next = (current - 1 + options.length) % options.length;
    onChange(options[next].value);
    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')[next]?.focus();
  };
  return (
    <span role="radiogroup" aria-label={ariaLabel} onKeyDown={onKeyDown} style={{ display: 'inline-flex', gap: 6 }}>
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={String(o.value)}
            type="button"
            className="haru-setting-segment"
            role="radio"
            aria-checked={active}
            tabIndex={active ? 0 : -1}
            onClick={() => onChange(o.value)}
            style={{
              minWidth: 40, padding: '6px 12px', borderRadius: 'var(--radius-input)',
              border: `1px solid ${active ? 'color-mix(in srgb, var(--accent) 55%, var(--border-strong))' : 'var(--border-subtle)'}`,
              background: active ? 'var(--overlay-active)' : 'transparent',
              color: active ? 'var(--text-main)' : 'var(--text-muted)',
              fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: active ? 600 : 500,
              cursor: 'pointer', transition: 'background 0.15s ease, border-color 0.15s ease, color 0.15s ease',
            }}
          >
            {o.label}
          </button>
        );
      })}
    </span>
  );
}

/** Neutral inline button - the shape every "reset"/"refresh" action uses. */
export function GhostButton({
  onClick, children, title, disabled, tone = 'default',
}: {
  onClick: () => void;
  children: React.ReactNode;
  title?: string;
  disabled?: boolean;
  tone?: 'default' | 'danger';
}) {
  const danger = tone === 'danger';
  return (
    <motion.button
      type="button"
      className="haru-setting-ghost"
      onClick={onClick}
      disabled={disabled}
      title={title}
      whileTap={disabled ? undefined : { scale: 0.97 }}
      transition={easeSnappy}
      style={{
        display: 'inline-flex', alignItems: 'center', justifyContent: 'center', gap: 7,
        padding: '6px 12px', borderRadius: 'var(--radius-input)',
        border: danger
          ? '1px solid color-mix(in srgb, var(--error) 40%, transparent)'
          : '1px solid var(--border-subtle)',
        background: 'transparent',
        color: danger ? 'var(--error)' : 'var(--text-muted)',
        fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 500,
        cursor: disabled ? 'default' : 'pointer',
        opacity: disabled ? 0.55 : 1,
        transition: 'background 0.15s ease, border-color 0.15s ease, color 0.15s ease',
      }}
      onMouseEnter={(event) => {
        if (disabled) return;
        event.currentTarget.style.background = 'var(--overlay-hover)';
        event.currentTarget.style.color = danger ? 'var(--error)' : 'var(--text-main)';
      }}
      onMouseLeave={(event) => {
        event.currentTarget.style.background = 'transparent';
        event.currentTarget.style.color = danger ? 'var(--error)' : 'var(--text-muted)';
      }}
    >
      <span>{children}</span>
    </motion.button>
  );
}

/** A reset control that only appears while the group differs from its default. */
export function ResetGroupButton({
  onReset, label, dirty,
}: {
  onReset: () => void;
  label: string;
  dirty: boolean;
}) {
  if (!dirty) return null;
  return (
    <GhostButton onClick={onReset} title={`Restore the default ${label.toLowerCase()} settings`}>
      Reset {label}
    </GhostButton>
  );
}

/** Read-only shortcut list. `keys` is shown with the `.haru-kbd` chip class. */
export function KbdList({ items }: { items: { label: string; keys: string }[] }) {
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxWidth: 640 }}>
      {items.map((s) => (
        <div
          key={s.keys + s.label}
          style={{
            display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12,
            padding: '9px 2px', borderRadius: 0,
            background: 'transparent', boxShadow: 'inset 0 -1px 0 var(--border-subtle)',
          }}
        >
          <span style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)' }}>{s.label}</span>
          <span className="haru-kbd">{s.keys}</span>
        </div>
      ))}
    </div>
  );
}
