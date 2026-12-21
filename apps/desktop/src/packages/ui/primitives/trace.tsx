import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useState,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
} from '@phosphor-icons/react';

/**
 * Trace — the compact line used for reasoning, terminal output and tool calls.
 *
 * It is deliberately not a card: a turn can hold twenty of these, and each one
 * is one line until the reader opens it. Colour and spacing live in
 * `ai-elements.css`; this file only owns structure and open state.
 */

export type TraceStatus = 'running' | 'error' | 'ok' | undefined;

export function Trace({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={`haru-trace${className ? ` ${className}` : ''}`}>{children}</div>;
}

export function TraceLine({
  children,
  status,
  className,
  style,
}: {
  children: ReactNode;
  status?: TraceStatus;
  className?: string;
  style?: CSSProperties;
}) {
  return (
    <div className={`haru-trace-line${className ? ` ${className}` : ''}`} data-status={status} style={style}>
      {children}
    </div>
  );
}

export function TraceIcon({ children }: { children: ReactNode }) {
  return <span className="haru-trace-icon">{children}</span>;
}

export function TraceTitle({ children }: { children: ReactNode }) {
  return <span className="haru-trace-title">{children}</span>;
}

export function TraceDescription({ children }: { children: ReactNode }) {
  return <span className="haru-trace-description">{children}</span>;
}

interface TraceCollapsibleContextValue {
  open: boolean;
  toggle: () => void;
}

const TraceCollapsibleContext = createContext<TraceCollapsibleContextValue>({
  open: false,
  toggle: () => {},
});

export function TraceCollapsible({
  children,
  open: controlledOpen,
  defaultOpen = false,
  onOpenChange,
  className,
}: {
  children: ReactNode;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  className?: string;
}) {
  const [uncontrolledOpen, setUncontrolledOpen] = useState(defaultOpen);
  const isControlled = controlledOpen !== undefined;
  const open = isControlled ? controlledOpen : uncontrolledOpen;

  const toggle = useCallback(() => {
    const next = !open;
    if (!isControlled) setUncontrolledOpen(next);
    onOpenChange?.(next);
  }, [isControlled, onOpenChange, open]);

  const value = useMemo(() => ({ open, toggle }), [open, toggle]);

  return (
    <TraceCollapsibleContext.Provider value={value}>
      <div className={`haru-trace-collapsible${className ? ` ${className}` : ''}`} data-open={open || undefined}>
        {children}
      </div>
    </TraceCollapsibleContext.Provider>
  );
}

export function TraceCollapsibleTrigger({
  children,
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement>) {
  const { open, toggle } = useContext(TraceCollapsibleContext);

  return (
    <button
      type="button"
      className={`haru-trace-trigger${className ? ` ${className}` : ''}`}
      aria-expanded={open}
      onClick={toggle}
      {...props}
    >
      {children}
      <span className={`haru-trace-chevron${open ? ' is-open' : ''}`} aria-hidden>
        <PhosphorIcon icon={ArrowDown01Icon} size={13} strokeWidth={1.8} color="currentColor" />
      </span>
    </button>
  );
}

export function TraceCollapsibleContent({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  const { open } = useContext(TraceCollapsibleContext);
  if (!open) return null;
  return <div className={`haru-trace-content${className ? ` ${className}` : ''}`}>{children}</div>;
}
