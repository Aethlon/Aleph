"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";

/*
 * Progress Tracker - a checklist with a progress bar, in a single self-contained file.
 * Hairline elevation, tabular numerals, smooth progress shine bar, and interactive state.
 */

export type ProgressStep = {
  id: string;
  label: string;
  done?: boolean;
  /** Small icon on the right, e.g. the app the step belongs to */
  icon?: ReactNode;
};

export type ProgressTrackerProps = {
  title?: string;
  steps: ProgressStep[];
  /** Ticks the open steps one after another, then starts over - stops as soon as someone interacts */
  autoPlay?: boolean;
  /** Pause between two automatic steps, in ms */
  interval?: number;
  onChange?: (steps: ProgressStep[]) => void;
  className?: string;
};

export function ProgressTracker({
  title = "Getting started",
  steps: initial,
  autoPlay = false,
  interval = 2200,
  onChange,
  className,
}: ProgressTrackerProps) {
  const [done, setDone] = useState(() => new Set(initial.filter((s) => s.done).map((s) => s.id)));
  const [playing, setPlaying] = useState(autoPlay);

  // Sync external initial changes cleanly: newly added done steps become checked, removed ones drop.
  const seen = useRef(new Set(initial.map((s) => s.id)));
  const ids = initial.map((s) => `${s.id}:${s.done ? "1" : "0"}`).join("|");
  useEffect(() => {
    const fresh = initial.filter((s) => !seen.current.has(s.id));
    fresh.forEach((s) => seen.current.add(s.id));
    setDone((prev) => {
      const validIds = new Set(initial.map((s) => s.id));
      const next = new Set([...prev].filter((id) => validIds.has(id)));
      let changed = next.size !== prev.size;
      for (const step of initial) {
        if (step.done && !next.has(step.id)) {
          next.add(step.id);
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [ids]); // eslint-disable-line react-hooks/exhaustive-deps

  const total = initial.length;
  const count = initial.filter((s) => done.has(s.id)).length;
  const progress = total ? count / total : 0;

  const toggle = (id: string) => {
    const next = new Set(done);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setDone(next);
    onChange?.(initial.map((s) => ({ ...s, done: next.has(s.id) })));
  };

  // Auto play: tick the next open step; when all are done, start over.
  useEffect(() => {
    if (!playing) return;
    const open = initial.find((s) => !done.has(s.id));
    const t = window.setTimeout(
      () => {
        if (open) toggle(open.id);
        else setDone(new Set(initial.filter((s) => s.done).map((s) => s.id)));
      },
      open ? interval : interval * 2,
    );
    return () => clearTimeout(t);
  }, [playing, done]); // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <div
      className={["ui-progressc", className].filter(Boolean).join(" ")}
      data-complete={count === total && total > 0 ? "true" : undefined}
      onPointerDown={() => setPlaying(false)}
      onKeyDown={() => setPlaying(false)}
    >
      <style href="ui-progress-tracker-clean" precedence="default">
        {css}
      </style>

      <div className="ui-progressc__head">
        <h3 className="ui-progressc__title" dir="auto" title={title}>
          {title}
        </h3>
        <span className="ui-progressc__count" aria-hidden="true">
          <span className="ui-progressc__digit" key={count}>
            {num.format(count)}
          </span>
          /{num.format(total)}
        </span>
      </div>

      <div
        className="ui-progressc__bar"
        role="progressbar"
        aria-label={title}
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={count}
        aria-valuetext={`${num.format(count)} of ${num.format(total)} done`}
      >
        <span className="ui-progressc__fill" style={{ transform: `scaleX(${progress})` }}>
          <span className="ui-progressc__shine" key={count} />
        </span>
      </div>

      <ul className="ui-progressc__list">
        {initial.map((step, index) => {
          const checked = done.has(step.id);
          return (
            <li key={step.id} style={{ animationDelay: `${Math.min(index, 12) * 55}ms` }}>
              <button
                type="button"
                role="checkbox"
                aria-checked={checked}
                className="ui-progressc__step"
                onClick={() => toggle(step.id)}
              >
                <span className="ui-progressc__check" aria-hidden="true">
                  <svg viewBox="0 0 24 24">
                    <path d="M6.5 12.5l3.5 3.5 7.5-8" pathLength={1} />
                  </svg>
                </span>
                <span className="ui-progressc__label" title={step.label || undefined}>
                  <span dir="auto">{step.label || "\u00a0"}</span>
                </span>
                {step.icon && (
                  <span className="ui-progressc__icon" aria-hidden="true">
                    {step.icon}
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

const num = new Intl.NumberFormat("en");

const css = /* css */ `
.ui-progressc {
  --ui-pgc-card: var(--bg-surface);
  --ui-pgc-strong: var(--text-main);
  --ui-pgc-ink: var(--text-main);
  --ui-pgc-muted: var(--text-dim);
  --ui-pgc-faint: var(--text-faint);
  --ui-pgc-icon: var(--text-dim);
  --ui-pgc-ring: var(--border-subtle);
  --ui-pgc-track: color-mix(in srgb, var(--text-main) 8%, transparent);
  --ui-pgc-hover: var(--overlay-hover);
  --ui-pgc-accent: var(--accent);
  --ui-pgc-on-accent: var(--accent-fg);
  --ui-pgc-shine: color-mix(in srgb, var(--accent-fg) 78%, transparent);
  --ui-pgc-focus: var(--accent);
  --ui-pgc-shadow: var(--dock-ring, 0 0 0 1px var(--border-subtle)), 0 2px 6px color-mix(in srgb, var(--bg-deep) 24%, transparent);
  --ui-pgc-ease: var(--ease-out, cubic-bezier(0.22, 1, 0.36, 1));

  container-type: inline-size;
  box-sizing: border-box;
  width: 100%;
  max-width: 420px;
  padding: 14px 8px 8px;
  background: var(--ui-pgc-card);
  border-radius: var(--radius-md, 10px);
  box-shadow: var(--ui-pgc-shadow);
  font-family: var(--font-sans);
  font-size: calc(var(--font-3xs) * 0.93);
  font-weight: 400;
  line-height: 20px;
  color: var(--ui-pgc-ink);
  text-align: left;
  -webkit-font-smoothing: antialiased;
  animation: ui-progressc-in 320ms var(--ui-pgc-ease) both;
}
.ui-progressc *,
.ui-progressc *::before,
.ui-progressc *::after {
  box-sizing: border-box;
}
:where(.ui-progressc) button {
  margin: 0;
  padding: 0;
  border: 0;
  background: none;
  font: inherit;
  letter-spacing: inherit;
  color: inherit;
  cursor: pointer;
}

.ui-progressc__head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  padding: 0 8px;
}
.ui-progressc__title {
  margin: 0;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--ui-pgc-strong);
  font-size: var(--font-3xs);
  font-weight: 600;
  line-height: 22px;
}
.ui-progressc__count {
  font-size: calc(var(--font-3xs) * 0.86);
  line-height: 16px;
  color: var(--ui-pgc-muted);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.ui-progressc__digit {
  display: inline-block;
  color: var(--ui-pgc-ink);
  font-weight: 500;
  animation: ui-progressc-roll 420ms var(--ui-pgc-ease);
}

.ui-progressc__bar {
  position: relative;
  height: 4px;
  margin: 9px 8px 8px;
  border-radius: var(--radius-pill);
  background: var(--ui-pgc-track);
  overflow: hidden;
}
.ui-progressc__fill {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: var(--ui-pgc-accent);
  transform-origin: 0 50%;
  overflow: hidden;
  transition: transform 620ms var(--ui-pgc-ease);
}
.ui-progressc__shine {
  position: absolute;
  inset: 0;
  background: linear-gradient(90deg, transparent 25%, var(--ui-pgc-shine) 50%, transparent 75%) 0 0 / 220% 100% no-repeat;
  animation: ui-progressc-shine 1100ms ease-out both;
}

.ui-progressc__list {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1px;
  margin: 0;
  padding: 0;
  list-style: none;
}
.ui-progressc__list > li {
  position: relative;
  animation: ui-progressc-row-in 380ms var(--ui-pgc-ease) both;
}

.ui-progressc__step {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  background: transparent;
  font-size: calc(var(--font-3xs) * 0.93);
  line-height: 20px;
  text-align: left;
  transition: background-color 140ms ease;
}
.ui-progressc__step:hover {
  background: var(--ui-pgc-hover);
}
.ui-progressc__step:focus-visible {
  outline: 1.5px solid var(--ui-pgc-focus);
  outline-offset: -1px;
}

.ui-progressc__check {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 15px;
  height: 15px;
  border-radius: var(--radius-circle);
  border: 1.25px solid var(--ui-pgc-ring);
  background: transparent;
  color: var(--ui-pgc-on-accent);
  transition: border-color 180ms ease, background-color 180ms ease, transform 180ms var(--ui-pgc-ease);
}
.ui-progressc__check svg {
  width: 11px;
  height: 11px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2.3;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.ui-progressc__check path {
  stroke-dasharray: 1;
  stroke-dashoffset: 1;
  transition: stroke-dashoffset 220ms var(--ui-pgc-ease);
}
.ui-progressc__step[aria-checked="true"] .ui-progressc__check {
  border-color: var(--ui-pgc-accent);
  background: var(--ui-pgc-accent);
}
.ui-progressc__step[aria-checked="true"] .ui-progressc__check path {
  stroke-dashoffset: 0;
}

.ui-progressc__label {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--ui-pgc-ink);
  transition: color 180ms ease;
}
.ui-progressc__step[aria-checked="true"] .ui-progressc__label {
  color: var(--ui-pgc-muted);
  text-decoration: line-through;
  text-decoration-color: var(--ui-pgc-faint);
}

.ui-progressc__icon {
  flex: none;
  display: inline-flex;
  align-items: center;
  color: var(--ui-pgc-icon);
}

@keyframes ui-progressc-in {
  from { opacity: 0; transform: translateY(4px); }
  to { opacity: 1; transform: translateY(0); }
}
@keyframes ui-progressc-row-in {
  from { opacity: 0; transform: translateY(3px); }
  to { opacity: 1; transform: translateY(0); }
}
@keyframes ui-progressc-roll {
  from { opacity: 0; transform: translateY(5px); }
  to { opacity: 1; transform: translateY(0); }
}
@keyframes ui-progressc-shine {
  from { background-position: 180% 0; }
  to { background-position: -80% 0; }
}
@media (prefers-reduced-motion: reduce) {
  .ui-progressc, .ui-progressc__list > li, .ui-progressc__digit, .ui-progressc__shine {
    animation: none;
  }
  .ui-progressc__fill, .ui-progressc__check, .ui-progressc__check path {
    transition: none;
  }
}
`;

export default ProgressTracker;
