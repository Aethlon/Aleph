import * as React from "react";
import { motion, AnimatePresence } from "framer-motion";
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  children: React.ReactNode;
  size?: "sm" | "md" | "lg";
  style?: React.CSSProperties;
  /** Accessible name when no `title` is supplied. */
  ariaLabel?: string;
}

const sizeWidths: Record<NonNullable<ModalProps["size"]>, string> = {
  sm: "380px",
  md: "520px",
  lg: "720px",
};

const FOCUSABLE =
  'a[href],button:not([disabled]),textarea:not([disabled]),input:not([disabled]),select:not([disabled]),[tabindex]:not([tabindex="-1"])';

export function Modal({
  open,
  onClose,
  title,
  children,
  size = "md",
  style,
  ariaLabel,
}: ModalProps) {
  const panelRef = React.useRef<HTMLDivElement>(null);
  // Whatever had focus before the modal opened, so it can be handed back.
  const restoreRef = React.useRef<HTMLElement | null>(null);

  React.useEffect(() => {
    if (!open) return;
    restoreRef.current = document.activeElement as HTMLElement | null;

    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
        return;
      }
      if (e.key !== "Tab") return;
      const panel = panelRef.current;
      if (!panel) return;
      // getClientRects() rather than offsetParent: offsetParent is null for
      // position:fixed subtrees, which would drop every such control.
      const items = Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (el) => el.getClientRects().length > 0,
      );
      if (items.length === 0) {
        e.preventDefault();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;
      if (e.shiftKey && (active === first || !panel.contains(active))) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (active === last || !panel.contains(active))) {
        e.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKey, true);
    const raf = requestAnimationFrame(() => {
      const panel = panelRef.current;
      if (!panel) return;
      const target =
        panel.querySelector<HTMLElement>(FOCUSABLE) ?? panel;
      target.focus();
    });

    return () => {
      document.removeEventListener("keydown", handleKey, true);
      cancelAnimationFrame(raf);
      restoreRef.current?.focus?.();
    };
  }, [open, onClose]);

  React.useEffect(() => {
    if (open) {
      document.body.style.overflow = "hidden";
      return () => {
        document.body.style.overflow = "";
      };
    }
  }, [open]);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.15 }}
          onClick={onClose}
          style={{
            position: "fixed",
            inset: 0,
            background: "color-mix(in srgb, var(--bg-deep) 72%, transparent)",
            zIndex: "var(--z-modal)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            fontFamily: "var(--font-sans)",
          }}
        >
          <motion.div
            ref={panelRef}
            role="dialog"
            aria-modal="true"
            aria-label={ariaLabel ?? title ?? "Dialog"}
            tabIndex={-1}
            initial={{ opacity: 0, scale: 0.96 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.96 }}
            transition={{ duration: 0.15 }}
            onClick={(e) => e.stopPropagation()}
            style={{
              background: "var(--bg-panel, var(--bg-card))",
              border: "1px solid var(--border-strong, var(--border))",
              borderRadius: "var(--radius-card)",
              boxShadow: "var(--elevation-modal)",
              width: sizeWidths[size],
              maxWidth: "calc(100vw - 32px)",
              maxHeight: "calc(100vh - 64px)",
              overflow: "auto",
              position: "relative",
              padding: "24px",
              color: "var(--text-main)",
              ...style,
            }}
          >
            <button
              onClick={onClose}
              style={{
                position: "absolute",
                top: "12px",
                right: "12px",
                background: "transparent",
                border: "none",
                color: "var(--text-dim)",
                cursor: "pointer",
                padding: "4px",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                borderRadius: "4px",
                lineHeight: 1,
              }}
              aria-label="Close"
            >
              <PhosphorIcon icon={Cancel01Icon} size={16} strokeWidth={1.75} color="currentColor" />
            </button>
            {title && (
              <h2
                style={{
                  fontSize: "var(--font-lg)",
                  fontWeight: 500,
                  margin: "0 0 16px 0",
                  paddingRight: "24px",
                }}
              >
                {title}
              </h2>
            )}
            {children}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
