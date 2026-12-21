/**
 * CursorTrail - fading dots behind the pointer.
 *
 * Purely decorative, so it renders nothing under reduced motion. The trail is
 * capped at `length` points and each older dot is fainter than the last.
 */
import { useEffect, useState } from 'react';
import { useMotionPreference } from '../preferences';

interface TrailPoint {
  id: number;
  x: number;
  y: number;
}

export interface CursorTrailProps {
  className?: string;
  /** Maximum number of trailing dots. Defaults to 6. */
  length?: number;
  /** Dot diameter in pixels. Defaults to 4. */
  size?: number;
}

export function CursorTrail({ className, length = 6, size = 4 }: CursorTrailProps) {
  const { reduced } = useMotionPreference();
  const [points, setPoints] = useState<TrailPoint[]>([]);

  useEffect(() => {
    if (reduced) {
      setPoints([]);
      return;
    }
    let nextId = 0;
    const onMove = (event: PointerEvent) => {
      const point = { id: nextId++, x: event.clientX, y: event.clientY };
      setPoints((previous) => [...previous, point].slice(-length));
    };
    window.addEventListener('pointermove', onMove);
    return () => window.removeEventListener('pointermove', onMove);
  }, [reduced, length]);

  if (reduced) return null;

  return (
    <div className={className} aria-hidden="true" data-testid="haru-cursor-trail">
      {points.map((point, index) => (
        <span
          key={point.id}
          data-testid="haru-cursor-trail-dot"
          style={{
            position: 'fixed',
            left: point.x,
            top: point.y,
            width: size,
            height: size,
            borderRadius: '50%',
            pointerEvents: 'none',
            background: 'var(--accent)',
            opacity: ((index + 1) / points.length) * 0.5,
          }}
        />
      ))}
    </div>
  );
}

export default CursorTrail;
