import { AlertDialog } from '../primitives/AlertDialog';

export interface ConfirmDialogProps {
  open: boolean;
  onClose: () => void;
  onConfirm: () => void;
  title: string;
  description?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
}

/** Confirmation pattern over the canonical AlertDialog primitive. */
export function ConfirmDialog(props: ConfirmDialogProps) {
  return <AlertDialog {...props} />;
}
