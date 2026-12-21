import type { RoomTone } from './roomModel';

export function StatusBadge({
  label,
  tone,
  dot = true,
}: {
  label: string;
  tone: RoomTone;
  dot?: boolean;
}) {
  return (
    <span className="haru-room-badge" data-tone={tone}>
      {dot ? <span className="haru-room-dot" data-tone={tone} aria-hidden="true" /> : null}
      {label}
    </span>
  );
}
