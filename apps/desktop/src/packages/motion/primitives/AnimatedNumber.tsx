/**
 * AnimatedNumber - tween a numeric value between renders.
 *
 * Used for counters (cost, tokens, files changed) where a jump reads as a
 * glitch. The tween uses the canonical easing and obeys reduced motion: when
 * motion is off the new value is shown immediately.
 */
import { useEffect, useRef, useState } from 'react';
import { animate } from 'framer-motion';
import { DURATION, EASE } from '../transitions';
import { useMotionPreference } from '../preferences';

export interface AnimatedNumberProps {
  value: number;
  /** Tween length in seconds. Defaults to the 240ms content ceiling. */
  duration?: number;
  /** Formats the in-flight value. Defaults to a rounded, localized integer. */
  format?: (value: number) => string;
  className?: string;
  'aria-label'?: string;
}

export function AnimatedNumber({
  value,
  duration = DURATION.slow,
  format = (current) => Math.round(current).toLocaleString(),
  className,
  'aria-label': ariaLabel,
}: AnimatedNumberProps) {
  const { reduced, scale } = useMotionPreference();
  const [display, setDisplay] = useState(value);
  const displayRef = useRef(value);

  useEffect(() => {
    if (reduced || scale === 0 || duration === 0) {
      displayRef.current = value;
      setDisplay(value);
      return;
    }
    const controls = animate(displayRef.current, value, {
      duration: duration * scale,
      ease: EASE.standard,
      onUpdate: (next) => {
        displayRef.current = next;
        setDisplay(next);
      },
    });
    return () => controls.stop();
  }, [value, duration, reduced, scale]);

  return (
    <span className={className} aria-label={ariaLabel}>
      {format(display)}
    </span>
  );
}

export default AnimatedNumber;
