import type { ReactNode } from 'react';

/**
 * The shadcn/AI-Elements Checkpoint shape, adapted to HARU's tokens.
 *
 * A checkpoint is a timeline marker, not a card: a hairline, a small glyph,
 * a title/description pair and optional actions. Workspace checkpoints also
 * expose Restore/Diff; model/thinking/compaction markers use the same chrome
 * without pretending they can restore files.
 */
export function Checkpoint({
  children,
  className,
  'data-kind': dataKind,
}: {
  children: ReactNode;
  className?: string;
  'data-kind'?: string;
}) {
  return (
    <div className={`haru-checkpoint${className ? ` ${className}` : ''}`} data-kind={dataKind}>
      {children}
    </div>
  );
}

export function CheckpointIcon({ children }: { children: ReactNode }) {
  return <span className="haru-checkpoint-icon" aria-hidden>{children}</span>;
}

export function CheckpointTitle({ children }: { children: ReactNode }) {
  return <span className="haru-checkpoint-title">{children}</span>;
}

export function CheckpointDescription({ children }: { children: ReactNode }) {
  return <span className="haru-checkpoint-description">{children}</span>;
}

export function CheckpointActions({ children }: { children: ReactNode }) {
  return <span className="haru-checkpoint-actions">{children}</span>;
}

export function CheckpointContent({ children }: { children: ReactNode }) {
  return <div className="haru-checkpoint-content">{children}</div>;
}
