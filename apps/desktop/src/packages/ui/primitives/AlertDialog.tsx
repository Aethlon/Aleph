import * as React from 'react';
import { Modal } from './Modal';
import { Button } from './button';

export interface AlertDialogProps {
  open: boolean;
  onClose: () => void;
  title: string;
  description?: React.ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  onConfirm?: () => void;
  destructive?: boolean;
  children?: React.ReactNode;
}

/**
 * Confirmation dialog composed over the canonical Modal so it inherits the
 * focus trap, Escape handling and focus restore. The decision is explicit:
 * one cancel action and one confirm action, never a bare close.
 */
export function AlertDialog({
  open,
  onClose,
  title,
  description,
  confirmLabel = 'Confirm',
  cancelLabel = 'Cancel',
  onConfirm,
  destructive = false,
  children,
}: AlertDialogProps) {
  return (
    <Modal open={open} onClose={onClose} title={title} size="sm">
      {description ? (
        <p style={{ margin: '0 0 16px', color: 'var(--text-muted)', fontSize: 'var(--font-xs)', lineHeight: 1.55 }}>
          {description}
        </p>
      ) : null}
      {children}
      <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 20 }}>
        <Button variant="ghost" onClick={onClose}>
          {cancelLabel}
        </Button>
        <Button
          variant={destructive ? 'destructive' : 'default'}
          onClick={() => {
            onConfirm?.();
            onClose();
          }}
        >
          {confirmLabel}
        </Button>
      </div>
    </Modal>
  );
}
