import type { ReactNode } from 'react';

/**
 * Item — the row primitive behind Confirmation and the agent tool lines.
 *
 * Layout only: colour comes from the theme tokens in `ai-elements.css`, so the
 * same row works in all 16 themes and in both windows.
 */

export type ItemVariant = 'default' | 'outline' | 'muted';
export type ItemSize = 'sm' | 'md';

export function Item({
  children,
  variant = 'default',
  size = 'md',
  className,
  state,
  testId,
}: {
  children: ReactNode;
  variant?: ItemVariant;
  size?: ItemSize;
  className?: string;
  state?: string;
  testId?: string;
}) {
  return (
    <div
      className={`haru-item${className ? ` ${className}` : ''}`}
      data-variant={variant}
      data-size={size}
      data-state={state}
      data-testid={testId}
    >
      {children}
    </div>
  );
}

export function ItemMedia({
  children,
  variant = 'icon',
}: {
  children: ReactNode;
  variant?: 'icon' | 'image';
}) {
  return (
    <div className="haru-item-media" data-variant={variant}>
      {children}
    </div>
  );
}

export function ItemContent({ children }: { children: ReactNode }) {
  return <div className="haru-item-content">{children}</div>;
}

export function ItemTitle({ children }: { children: ReactNode }) {
  return <div className="haru-item-title">{children}</div>;
}

export function ItemDescription({ children }: { children: ReactNode }) {
  return <div className="haru-item-description">{children}</div>;
}

export function ItemActions({ children }: { children: ReactNode }) {
  return <div className="haru-item-actions">{children}</div>;
}
