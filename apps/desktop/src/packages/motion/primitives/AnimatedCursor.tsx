/**
 * AnimatedCursor - a soft pointer dot that follows the cursor.
 *
 * The position is a spring so the dot trails slightly behind the pointer.
 * Under reduced motion it tracks the pointer exactly (still an affordance,
 * just no easing) instead of disappearing.
 */
import { useEffect } from 'react';
import { motion, useMotionValue, useSpring } from 'framer-motion';
import { SPRING } from '../springs';
import { useMotionPreference } from '../preferences';

export interface AnimatedCursorProps {
  className?: string;
  /** Dot diameter in pixels. Defaults to 10. */
  size?: number;
}

export function AnimatedCursor({ className, size = 10 }: AnimatedCursorProps) {
  const { reduced } = useMotionPreference();
  const x = useMotionValue(-100);
  const y = useMotionValue(-100);
  const springX = useSpring(x, SPRING.snappy);
  const springY = useSpring(y, SPRING.snappy);

  useEffect(() => {
    const onMove = (event: PointerEvent) => {
      x.set(event.clientX);
      y.set(event.clientY);
    };
    window.addEventListener('pointermove', onMove);
    return () => window.removeEventListener('pointermove', onMove);
  }, [x, y]);

  return (
    <motion.div
      className={className}
      aria-hidden="true"
      data-testid="haru-animated-cursor"
      style={{
        position: 'fixed',
        left: 0,
        top: 0,
        width: size,
        height: size,
        borderRadius: '50%',
        pointerEvents: 'none',
        background: 'var(--accent)',
        opacity: 0.8,
        x: reduced ? x : springX,
        y: reduced ? y : springY,
      }}
    />
  );
}

export default AnimatedCursor;
