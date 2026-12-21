import * as React from "react";
import { cn } from "../../../lib/utils";
import "./tooltip.css";

/* ── Tooltip ───────────────────────────────────────────────────────────────
   Hover AND keyboard focus open the same tooltip, and the trigger carries
   `aria-describedby` only while it is visible, so a screen reader reads the
   hint exactly once. The content is `role="tooltip"`; Escape dismisses it.
   Positioning stays local to the trigger wrapper (tooltips never collide with
   the page the way a menu does) and the CSS owns every colour. */

interface TooltipContextValue {
  open: boolean;
  setOpen: (open: boolean) => void;
  tooltipId: string;
}

const TooltipContext = React.createContext<TooltipContextValue>({
  open: false,
  setOpen: () => {},
  tooltipId: "",
});

export function TooltipProvider({ children }: { children: React.ReactNode }) {
  return <>{children}</>;
}

export function Tooltip({
  children,
  delay,
}: {
  children: React.ReactNode;
  /** Optional open delay in ms; keyboard focus opens immediately. */
  delay?: number;
}) {
  const [open, setOpen] = React.useState(false);
  const timer = React.useRef<number | null>(null);
  const tooltipId = React.useId();

  const clearTimer = () => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
  };

  const openWithDelay = React.useCallback(
    (delayMs: number) => {
      clearTimer();
      if (delayMs <= 0) {
        setOpen(true);
        return;
      }
      timer.current = window.setTimeout(() => setOpen(true), delayMs);
    },
    [],
  );

  React.useEffect(() => clearTimer, []);

  const value = React.useMemo(
    () => ({ open, setOpen, tooltipId }),
    [open, tooltipId],
  );

  return (
    <TooltipContext.Provider value={value}>
      <span
        className="haru-tooltip-anchor"
        onMouseEnter={() => openWithDelay(delay ?? 0)}
        onMouseLeave={() => {
          clearTimer();
          setOpen(false);
        }}
      >
        {React.Children.map(children, (child) => {
          if (!React.isValidElement(child)) return child;
          if (child.type === TooltipTrigger) {
            return React.cloneElement(child as React.ReactElement<TooltipTriggerProps>, {
              delay: delay ?? 0,
            });
          }
          if (child.type === TooltipContent) {
            return open ? child : null;
          }
          return child;
        })}
      </span>
    </TooltipContext.Provider>
  );
}

interface TooltipTriggerProps extends React.HTMLAttributes<HTMLElement> {
  delay?: number;
}

/**
 * Clones a single focusable child and adds the hover/focus contract. A plain
 * wrapper is only used when the child is not a valid element.
 */
export function TooltipTrigger({ children, delay = 0, ...props }: TooltipTriggerProps) {
  const { open, setOpen, tooltipId } = React.useContext(TooltipContext);
  const timer = React.useRef<number | null>(null);

  const clear = () => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
  };

  React.useEffect(() => clear, []);

  const handlers = {
    onMouseEnter: () => {
      clear();
      timer.current = window.setTimeout(() => setOpen(true), delay);
    },
    onMouseLeave: () => {
      clear();
      setOpen(false);
    },
    onFocus: () => {
      clear();
      setOpen(true);
    },
    onBlur: () => {
      clear();
      setOpen(false);
    },
    onKeyDown: (event: React.KeyboardEvent) => {
      if (event.key === "Escape" && open) {
        event.stopPropagation();
        setOpen(false);
      }
    },
  };

  if (React.isValidElement(children)) {
    const child = children as React.ReactElement<React.HTMLAttributes<HTMLElement>>;
    return React.cloneElement(child, {
      ...handlers,
      onMouseEnter: (event: React.MouseEvent<HTMLElement>) => {
        child.props.onMouseEnter?.(event);
        handlers.onMouseEnter();
      },
      onMouseLeave: (event: React.MouseEvent<HTMLElement>) => {
        child.props.onMouseLeave?.(event);
        handlers.onMouseLeave();
      },
      onFocus: (event: React.FocusEvent<HTMLElement>) => {
        child.props.onFocus?.(event);
        handlers.onFocus();
      },
      onBlur: (event: React.FocusEvent<HTMLElement>) => {
        child.props.onBlur?.(event);
        handlers.onBlur();
      },
      onKeyDown: (event: React.KeyboardEvent<HTMLElement>) => {
        child.props.onKeyDown?.(event);
        handlers.onKeyDown(event);
      },
      "aria-describedby": open ? tooltipId : child.props["aria-describedby"],
    });
  }

  return (
    <span
      tabIndex={0}
      onMouseEnter={handlers.onMouseEnter}
      onMouseLeave={handlers.onMouseLeave}
      onFocus={handlers.onFocus}
      onBlur={handlers.onBlur}
      onKeyDown={handlers.onKeyDown}
      aria-describedby={open ? tooltipId : undefined}
      {...props}
    >
      {children}
    </span>
  );
}

export function TooltipContent({
  children,
  className,
  side = "top",
  style,
  ...props
}: React.HTMLAttributes<HTMLDivElement> & {
  side?: "top" | "bottom";
}) {
  const { tooltipId } = React.useContext(TooltipContext);
  return (
    <div
      id={tooltipId}
      role="tooltip"
      data-side={side}
      className={cn("haru-tooltip", className)}
      style={style}
      {...props}
    >
      {children}
    </div>
  );
}
