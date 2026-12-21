import * as React from "react";

interface CollapsibleContextValue {
  open: boolean;
  onOpenChange?: (open: boolean) => void;
  contentId: string;
}

const CollapsibleContext = React.createContext<CollapsibleContextValue>({
  open: false,
  contentId: "",
});

export interface CollapsibleProps extends React.HTMLAttributes<HTMLDivElement> {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}

export function Collapsible({
  open: controlledOpen,
  defaultOpen = false,
  onOpenChange,
  children,
  ...props
}: CollapsibleProps) {
  const [uncontrolledOpen, setUncontrolledOpen] = React.useState(defaultOpen);
  const isControlled = controlledOpen !== undefined;
  const open = isControlled ? controlledOpen : uncontrolledOpen;
  const contentId = React.useId();

  const handleOpenChange = React.useCallback(
    (nextOpen: boolean) => {
      if (!isControlled) {
        setUncontrolledOpen(nextOpen);
      }
      onOpenChange?.(nextOpen);
    },
    [isControlled, onOpenChange]
  );

  const contextValue = React.useMemo(
    () => ({ open, onOpenChange: handleOpenChange, contentId }),
    [open, handleOpenChange, contentId]
  );

  return (
    <CollapsibleContext.Provider value={contextValue}>
      <div {...props}>{children}</div>
    </CollapsibleContext.Provider>
  );
}

export function CollapsibleTrigger({
  children,
  asChild,
  onClick,
  ...props
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { asChild?: boolean }) {
  const { open, onOpenChange, contentId } = React.useContext(CollapsibleContext);

  const handleClick = (e: React.MouseEvent<HTMLButtonElement>) => {
    onOpenChange?.(!open);
    onClick?.(e);
  };

  if (asChild && React.isValidElement(children)) {
    const child = children as React.ReactElement<{
      onClick?: (e: React.MouseEvent) => void;
      "aria-expanded"?: boolean;
      "aria-controls"?: string;
    }>;
    return React.cloneElement(child, {
      "aria-expanded": open,
      "aria-controls": contentId,
      onClick: (e: React.MouseEvent) => {
        onOpenChange?.(!open);
        child.props.onClick?.(e);
      },
    });
  }

  return (
    <button
      type="button"
      aria-expanded={open}
      aria-controls={contentId}
      onClick={handleClick}
      {...props}
    >
      {children}
    </button>
  );
}

export function CollapsibleContent({
  children,
  style,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  const { open, contentId } = React.useContext(CollapsibleContext);

  if (!open) return null;

  return (
    <div id={contentId} style={{ ...style }} {...props}>
      {children}
    </div>
  );
}
