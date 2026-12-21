import * as React from "react";

interface HoverCardContextValue {
  open: boolean;
  setOpen: (open: boolean) => void;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
}

const HoverCardContext = React.createContext<HoverCardContextValue>({
  open: false,
  setOpen: () => {},
  onMouseEnter: () => {},
  onMouseLeave: () => {},
});

export function HoverCard({
  children,
  openDelay = 150,
  closeDelay = 200,
}: {
  children: React.ReactNode;
  openDelay?: number;
  closeDelay?: number;
}) {
  const [open, setOpen] = React.useState(false);
  const openTimeout = React.useRef<number | null>(null);
  const closeTimeout = React.useRef<number | null>(null);

  const onMouseEnter = React.useCallback(() => {
    if (closeTimeout.current) {
      clearTimeout(closeTimeout.current);
      closeTimeout.current = null;
    }
    if (!open && !openTimeout.current) {
      openTimeout.current = window.setTimeout(() => {
        setOpen(true);
        openTimeout.current = null;
      }, openDelay);
    }
  }, [open, openDelay]);

  const onMouseLeave = React.useCallback(() => {
    if (openTimeout.current) {
      clearTimeout(openTimeout.current);
      openTimeout.current = null;
    }
    if (open && !closeTimeout.current) {
      closeTimeout.current = window.setTimeout(() => {
        setOpen(false);
        closeTimeout.current = null;
      }, closeDelay);
    }
  }, [open, closeDelay]);

  React.useEffect(() => {
    return () => {
      if (openTimeout.current) clearTimeout(openTimeout.current);
      if (closeTimeout.current) clearTimeout(closeTimeout.current);
    };
  }, []);

  const value = React.useMemo(
    () => ({ open, setOpen, onMouseEnter, onMouseLeave }),
    [open, onMouseEnter, onMouseLeave]
  );

  return (
    <HoverCardContext.Provider value={value}>
      <span
        style={{ display: "inline-block", position: "relative" }}
        onMouseEnter={onMouseEnter}
        onMouseLeave={onMouseLeave}
        onFocusCapture={() => setOpen(true)}
        onBlurCapture={(event) => {
          // Keep the card open while focus moves from the trigger into the
          // card's link, and close it only when focus leaves the whole popover.
          const next = event.relatedTarget;
          if (!(next instanceof Node) || !event.currentTarget.contains(next)) {
            setOpen(false);
          }
        }}
      >
        {children}
      </span>
    </HoverCardContext.Provider>
  );
}

export function HoverCardTrigger({
  children,
  style,
  ...props
}: React.HTMLAttributes<HTMLSpanElement>) {
  const { onMouseEnter, onMouseLeave } = React.useContext(HoverCardContext);
  return (
    <span
      style={{ display: "inline-block", cursor: "pointer", ...style }}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
      {...props}
    >
      {children}
    </span>
  );
}

export function HoverCardContent({
  children,
  style,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  const { open, onMouseEnter, onMouseLeave } = React.useContext(HoverCardContext);

  if (!open) return null;

  return (
    <div
      style={{
        position: "absolute",
        top: "100%",
        right: 0,
        zIndex: "var(--z-popover)",
        marginTop: "6px",
        background: "var(--bg-panel)",
        border: "1px solid var(--border)",
        borderRadius: "var(--radius-input)",
        padding: "12px",
        boxShadow: "var(--elevation-modal)",
        animation: "haruFadeIn 0.15s cubic-bezier(0.16, 1, 0.3, 1)",
        width: "max-content",
        maxWidth: "320px",
        color: "var(--text-main)",
        fontFamily: "var(--font-sans)",
        ...style,
      }}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
      {...props}
    >
      {children}
    </div>
  );
}
