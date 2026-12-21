import { useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';
import { getActiveSurface } from '../../lib/surface';

export interface ScmConfirmRequest {
  title: string;
  description: string;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => Promise<void> | void;
}

export function ScmConfirmDialog({
  request,
  onClose,
}: {
  request: ScmConfirmRequest | null;
  onClose: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);

  // Move focus into the dialog on open and hand it back on close. Kept apart
  // from the key handler so `busy` changes do not re-run the restore.
  useEffect(() => {
    if (!request) return;
    const previous = document.activeElement;
    const timer = window.setTimeout(() => cancelRef.current?.focus(), 0);
    return () => {
      window.clearTimeout(timer);
      if (previous instanceof HTMLElement && document.contains(previous)) previous.focus();
    };
  }, [request]);

  useEffect(() => {
    if (!request) return;
    const onKey = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'agent') return;
      if (e.key === 'Escape' && !busy) {
        onClose();
        return;
      }
      if (e.key !== 'Tab') return;
      // aria-modal must trap Tab; otherwise focus walks into the SCM tree
      // behind the backdrop.
      const root = dialogRef.current;
      if (!root) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((element) => element.getClientRects().length > 0);
      if (focusable.length === 0) {
        e.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (e.shiftKey && (active === first || !root.contains(active))) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (active === last || !root.contains(active))) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [request, busy, onClose]);

  if (!request) return null;

  const handleConfirm = async () => {
    setBusy(true);
    try {
      await request.onConfirm();
      onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      ref={dialogRef}
      className="haru-scm-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="scm-confirm-title"
      onClick={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div className="haru-scm-modal">
        <div className="haru-scm-modal-header">
          <span className="haru-scm-modal-title-row">
            {request.danger && (
              <PhosphorIcon
                icon={Alert02Icon}
                size={15}
                strokeWidth={1.6}
                color="var(--error)"
              />
            )}
            <h3 id="scm-confirm-title" className="haru-scm-modal-title">
              {request.title}
            </h3>
          </span>
          <button
            type="button"
            className="haru-scm-icon-btn"
            aria-label="Close dialog"
            onClick={onClose}
            disabled={busy}
          >
            <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.6} color="currentColor" />
          </button>
        </div>
        <p className="haru-scm-modal-desc">{request.description}</p>
        <div className="haru-scm-modal-actions">
          <button
            ref={cancelRef}
            type="button"
            className="haru-scm-btn haru-scm-btn-ghost"
            onClick={onClose}
            disabled={busy}
          >
            Cancel
          </button>
          <button
            type="button"
            className={`haru-scm-btn ${request.danger ? 'haru-scm-btn-danger' : 'haru-scm-btn-primary'}`}
            onClick={() => void handleConfirm()}
            disabled={busy}
          >
            {busy ? 'Working…' : request.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
