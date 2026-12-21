import * as React from 'react';
import { cx } from './_control';

export interface AvatarProps {
  src?: string;
  alt?: string;
  name?: string;
  size?: number;
  className?: string;
  style?: React.CSSProperties;
}

function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? '')
    .join('');
}

/** Image avatar with an initials fallback when the image fails or is absent. */
export function Avatar({ src, alt, name = '', size = 28, className, style }: AvatarProps) {
  const [failed, setFailed] = React.useState(false);
  React.useEffect(() => setFailed(false), [src]);
  const showImage = Boolean(src) && !failed;
  return (
    <span
      className={cx('haru-avatar', className)}
      style={{ width: size, height: size, fontSize: Math.max(9, size * 0.36), ...style }}
      title={alt ?? name}
      role={!showImage && name ? 'img' : undefined}
      aria-label={!showImage && name ? name : undefined}
    >
      {showImage ? (
        <img src={src} alt={alt ?? name} onError={() => setFailed(true)} />
      ) : (
        <span aria-hidden>{initials(name) || '?'}</span>
      )}
    </span>
  );
}
