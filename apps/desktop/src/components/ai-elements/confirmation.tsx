import type { ButtonHTMLAttributes, ReactNode } from 'react';
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemTitle,
} from '../../packages/ui/primitives/item';

/**
 * Confirmation — asks for a yes/no before a tool runs.
 *
 * Structure follows the shadcn/ui Item pattern: one row, a media slot, the
 * question, and Deny/Approve on the right. The styling is token-based so the
 * row is legible in every theme and in both windows.
 */

export type ConfirmationState = 'requested' | 'accepted' | 'rejected';

export function Confirmation({
  children,
  state = 'requested',
  className,
}: {
  children: ReactNode;
  state?: ConfirmationState;
  className?: string;
}) {
  return (
    <Item
      variant="outline"
      size="sm"
      className={`haru-confirmation${className ? ` ${className}` : ''}`}
      state={state}
    >
      {children}
    </Item>
  );
}

export function ConfirmationTitle({ children }: { children: ReactNode }) {
  return (
    <ItemContent>
      <ItemTitle>{children}</ItemTitle>
    </ItemContent>
  );
}

export function ConfirmationDescription({ children }: { children: ReactNode }) {
  return <ItemDescription>{children}</ItemDescription>;
}

export function ConfirmationRequest({ children }: { children: ReactNode }) {
  return <div className="haru-confirmation-request">{children}</div>;
}

export function ConfirmationAccepted({ children }: { children: ReactNode }) {
  return <div className="haru-confirmation-result" data-result="accepted">{children}</div>;
}

export function ConfirmationRejected({ children }: { children: ReactNode }) {
  return <div className="haru-confirmation-result" data-result="rejected">{children}</div>;
}

export function ConfirmationActions({ children }: { children: ReactNode }) {
  return <ItemActions>{children}</ItemActions>;
}

export function ConfirmationAction({
  children,
  variant = 'default',
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: 'default' | 'outline' | 'secondary' | 'deny';
}) {
  return (
    <button
      type="button"
      className={`haru-confirmation-action${className ? ` ${className}` : ''}`}
      data-variant={variant}
      {...props}
    >
      {children}
    </button>
  );
}

export { ItemActions, ItemContent, ItemDescription, ItemTitle };
