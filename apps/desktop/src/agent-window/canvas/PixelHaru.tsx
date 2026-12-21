/**
 * The Aleph A mark used on the new-task surface.
 *
 * Uses the standalone transparent Aleph A mark with light-ink and dark-ink variants.
 * `size` maps to the mark height while preserving its aspect ratio.
 */
export default function PixelHaru({
  size = 96,
  className,
}: {
  size?: number;
  className?: string;
}) {
  const height = Math.max(24, Math.round(size * 0.46));
  return (
    <span
      className={`haw-haru-wordmark${className ? ` ${className}` : ''}`}
      role="img"
      aria-label="Aleph"
      style={{ height }}
    >
      <img className="haw-aleph-mark-light" src="/aleph-mark-light.png" alt="" aria-hidden="true" />
      <img className="haw-aleph-mark-dark" src="/aleph-mark-dark.png" alt="" aria-hidden="true" />
    </span>
  );
}
