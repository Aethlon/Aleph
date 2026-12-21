/**
 * Global motion preference: reduced motion + the app's motion-speed setting.
 *
 * `MotionProvider` is the single place that turns the OS media query and the
 * user's speed preference into one context. Every primitive reads it through
 * `useMotionPreference` (or the narrower `useMotionSpeed` /
 * `useMotionScale` hooks) instead of re-reading the media query.
 *
 * No provider is required: outside one, the hooks fall back to the OS
 * `prefers-reduced-motion` value and the default speed, so a component can be
 * rendered in isolation (tests, docs) without extra wiring.
 */
import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { useReducedMotion } from './useReducedMotion';

/** Mirrors `uiStore.animationsSpeed` without importing the app store. */
export type MotionSpeed = 'crazy' | 'smooth' | 'none';

export interface MotionPreference {
  /** True when motion should be dropped (OS preference or speed `none`). */
  reduced: boolean;
  /** The global speed preference. */
  speed: MotionSpeed;
  /** Multiplier for canonical durations; `0` disables animation. */
  scale: number;
}

const SPEED_SCALE: Record<MotionSpeed, number> = {
  crazy: 1,
  smooth: 0.85,
  none: 0,
};

const MotionPreferenceContext = createContext<MotionPreference | null>(null);

export interface MotionProviderProps {
  children: ReactNode;
  /** Global speed preference. Defaults to `crazy` (full motion). */
  speed?: MotionSpeed;
  /** Force reduced motion (e.g. a test or a print surface). */
  reduced?: boolean;
}

export function MotionProvider({ children, speed = 'crazy', reduced }: MotionProviderProps) {
  const systemReduced = useReducedMotion();
  const value = useMemo<MotionPreference>(() => {
    const isReduced = (reduced ?? systemReduced) || speed === 'none';
    return {
      reduced: isReduced,
      speed,
      scale: isReduced ? 0 : SPEED_SCALE[speed],
    };
  }, [speed, reduced, systemReduced]);

  return (
    <MotionPreferenceContext.Provider value={value}>{children}</MotionPreferenceContext.Provider>
  );
}

/** Read the resolved preference, falling back to the OS setting. */
export function useMotionPreference(): MotionPreference {
  const context = useContext(MotionPreferenceContext);
  const systemReduced = useReducedMotion();
  if (context) return context;
  return {
    reduced: systemReduced,
    speed: 'crazy',
    scale: systemReduced ? 0 : 1,
  };
}

/** The global motion-speed preference (`crazy` | `smooth` | `none`). */
export function useMotionSpeed(): MotionSpeed {
  return useMotionPreference().speed;
}

/** Multiplier applied to canonical durations; `0` when motion is off. */
export function useMotionScale(): number {
  return useMotionPreference().scale;
}
