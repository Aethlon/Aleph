/**
 * A Crew member's idle avatar.
 *
 * The animated WebP is the whole animation - no sprite sheet, no JS clock. When
 * the system asks for reduced motion the loop is replaced by its first frame
 * drawn once into a canvas, so the member is still the member, just still.
 */

import { useEffect, useRef, useSyncExternalStore, type CSSProperties } from 'react';
import { prefersReducedMotion, type CrewMember } from '../members';

/**
 * Reduced-motion signal for the still-frame swap.
 *
 * The snapshot reads the media query on every render (via
 * `prefersReducedMotion`) instead of caching it at module load, so a document
 * that changes the preference - or a test that stubs it - is seen immediately.
 */
function subscribeToReducedMotion(onChange: () => void): () => void {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return () => {};
  const query = window.matchMedia('(prefers-reduced-motion: reduce)');
  query.addEventListener?.('change', onChange);
  return () => query.removeEventListener?.('change', onChange);
}

function useReducedMotion(): boolean {
  return useSyncExternalStore(
    subscribeToReducedMotion,
    () => prefersReducedMotion(),
    () => false,
  );
}

export function MemberAvatar({
  member,
  size = 44,
  label,
  className,
}: {
  member: CrewMember;
  /** Rendered edge length in pixels. */
  size?: number;
  /** Accessible name. Omit when the avatar sits next to the member's name. */
  label?: string;
  className?: string;
}) {
  const reduced = useReducedMotion();
  const classes = `crew-member${className ? ` ${className}` : ''}`;
  const style = { '--crew-member-size': `${size}px` } as CSSProperties;

  return (
    <span className={classes} data-member={member.id} style={style}>
      {reduced ? (
        <MemberFirstFrame member={member} size={size} label={label} />
      ) : (
        <img
          className="crew-member-media"
          src={member.idle}
          width={size}
          height={size}
          alt={label ?? ''}
          aria-hidden={label ? undefined : true}
          draggable={false}
        />
      )}
    </span>
  );
}

/**
 * The first frame of the loop, painted once. The animated WebP is decoded into
 * a detached image and copied to a canvas before it advances; if a canvas or
 * the image is unavailable the member's initial is the honest fallback.
 */
function MemberFirstFrame({
  member,
  size,
  label,
}: {
  member: CrewMember;
  size: number;
  label?: string;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const context = canvas.getContext?.('2d');
    if (!context) return;

    let cancelled = false;
    const image = new Image();
    const draw = () => {
      if (cancelled) return;
      context.clearRect(0, 0, size, size);
      context.drawImage(image, 0, 0, size, size);
    };

    image.onload = draw;
    image.src = member.idle;
    // `decode()` resolves after the bytes are ready, so the copy is not a
    // partially decoded frame. Not every environment has it (jsdom does not).
    if (typeof image.decode === 'function') {
      void image.decode().then(draw).catch(() => undefined);
    }

    return () => {
      cancelled = true;
      image.onload = null;
    };
  }, [member.idle, size]);

  return (
    <canvas
      ref={canvasRef}
      className="crew-member-media"
      width={size}
      height={size}
      role={label ? 'img' : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    />
  );
}
