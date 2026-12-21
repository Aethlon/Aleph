import * as React from "react";
import { createPortal } from "react-dom";
import { cn } from "../../../lib/utils";
import "./dropdown-menu.css";

/* ── Menu contract ──────────────────────────────────────────────────────────
   A menu is a transient surface: a portalled, collision-aware panel anchored
   to its trigger, with the WAI-ARIA menu keyboard model (Arrow keys wrap,
   Home/End jump, Escape closes and restores focus, Tab leaves). Items are the
   only tabbable-adjacent targets; the trigger keeps focus until the menu is
   dismissed. Nothing here paints a colour literal - `dropdown-menu.css` maps
   every state onto the theme tokens. */

interface DropdownMenuContextValue {
  open: boolean;
  setOpen: (open: boolean) => void;
  triggerRef: React.RefObject<HTMLElement | null>;
  triggerId: string;
  contentId: string;
}

const DropdownMenuContext = React.createContext<DropdownMenuContextValue>({
  open: false,
  setOpen: () => {},
  triggerRef: { current: null },
  triggerId: "",
  contentId: "",
});

export function DropdownMenu({
  children,
  open: controlledOpen,
  onOpenChange,
}: {
  children: React.ReactNode;
  /** Optional controlled mode; omit for the usual trigger-owned state. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const [uncontrolled, setUncontrolled] = React.useState(false);
  const open = controlledOpen ?? uncontrolled;
  const setOpen = React.useCallback(
    (next: boolean) => {
      setUncontrolled(next);
      onOpenChange?.(next);
    },
    [onOpenChange],
  );
  const triggerRef = React.useRef<HTMLElement | null>(null);
  const reactId = React.useId();

  const value = React.useMemo(
    () => ({
      open,
      setOpen,
      triggerRef,
      triggerId: `haru-menu-trigger-${reactId}`,
      contentId: `haru-menu-content-${reactId}`,
    }),
    [open, setOpen, reactId],
  );

  return (
    <DropdownMenuContext.Provider value={value}>
      {children}
    </DropdownMenuContext.Provider>
  );
}

export function useDropdownMenu() {
  return React.useContext(DropdownMenuContext);
}

type TriggerChildProps = {
  id?: string;
  ref?: React.Ref<HTMLElement>;
  "aria-haspopup"?: React.AriaAttributes["aria-haspopup"];
  "aria-expanded"?: boolean;
  "aria-controls"?: string;
  "data-state"?: "open" | "closed";
  onClick?: React.MouseEventHandler<HTMLElement>;
  onKeyDown?: React.KeyboardEventHandler<HTMLElement>;
};

/**
 * The trigger forwards the menu contract onto its single child element, so a
 * caller can pass a real button (or any focusable control) instead of getting
 * a wrapper div that swallows the semantics.
 */
export function DropdownMenuTrigger({
  children,
  ...props
}: React.HTMLAttributes<HTMLElement>) {
  const { open, setOpen, triggerRef, triggerId, contentId } =
    React.useContext(DropdownMenuContext);

  const toggle = () => setOpen(!open);

  if (React.isValidElement(children)) {
    const child = children as React.ReactElement<TriggerChildProps>;
    return React.cloneElement(child, {
      ...props,
      id: child.props.id ?? triggerId,
      ref: triggerRef,
      "aria-haspopup": "menu",
      "aria-expanded": open,
      "aria-controls": open ? contentId : undefined,
      "data-state": open ? "open" : "closed",
      onClick: (event: React.MouseEvent<HTMLElement>) => {
        child.props.onClick?.(event);
        if (!event.defaultPrevented) toggle();
      },
      onKeyDown: (event: React.KeyboardEvent<HTMLElement>) => {
        child.props.onKeyDown?.(event);
        if (event.defaultPrevented) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setOpen(true);
        } else if (event.key === "Escape" && open) {
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
        }
      },
    });
  }

  return (
    <button
      type="button"
      ref={triggerRef as React.Ref<HTMLButtonElement>}
      id={triggerId}
      aria-haspopup="menu"
      aria-expanded={open}
      aria-controls={open ? contentId : undefined}
      data-state={open ? "open" : "closed"}
      onClick={toggle}
      onKeyDown={(event) => {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setOpen(true);
        } else if (event.key === "Escape" && open) {
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
        }
      }}
      {...props}
    >
      {children}
    </button>
  );
}

function menuItems(container: HTMLElement | null): HTMLElement[] {
  if (!container) return [];
  return Array.from(
    container.querySelectorAll<HTMLElement>(
      '[role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"]',
    ),
  ).filter(
    (item) =>
      item.getAttribute("aria-disabled") !== "true" &&
      item.getAttribute("data-disabled") !== "true",
  );
}

function focusItem(items: HTMLElement[], index: number) {
  if (items.length === 0) return;
  const wrapped = ((index % items.length) + items.length) % items.length;
  items[wrapped]?.focus();
}

/** Fixed-position anchored panel: flip above when short on space, shift into the viewport. */
function useAnchoredPosition(
  open: boolean,
  triggerRef: React.RefObject<HTMLElement | null>,
  contentRef: React.RefObject<HTMLDivElement | null>,
  sideOffset: number,
  align: "start" | "center" | "end",
) {
  const [position, setPosition] = React.useState<{
    top: number;
    left: number;
    minWidth: number;
  }>({ top: 0, left: 0, minWidth: 0 });

  React.useLayoutEffect(() => {
    if (!open) return;
    const update = () => {
      const trigger = triggerRef.current;
      const content = contentRef.current;
      if (!trigger || !content) return;
      const t = trigger.getBoundingClientRect();
      const c = content.getBoundingClientRect();
      const margin = 8;
      const vw = window.innerWidth;
      const vh = window.innerHeight;

      let top = t.bottom + sideOffset;
      const below = vh - margin - top;
      if (c.height > below) {
        const above = t.top - sideOffset - c.height;
        top = above >= margin ? above : Math.max(margin, vh - margin - c.height);
      }

      let left =
        align === "end" ? t.right - c.width : align === "center" ? t.left + t.width / 2 - c.width / 2 : t.left;
      left = Math.min(Math.max(margin, left), Math.max(margin, vw - margin - c.width));

      setPosition({ top, left, minWidth: t.width });
    };
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [open, triggerRef, contentRef, sideOffset, align]);

  return position;
}

export interface DropdownMenuContentProps extends React.HTMLAttributes<HTMLDivElement> {
  sideOffset?: number;
  align?: "start" | "center" | "end";
  /** Render inline instead of portalling to `document.body`. */
  portal?: boolean;
  /** Focus the first enabled item on open (default) or leave focus alone. */
  autoFocus?: boolean;
}

export function DropdownMenuContent({
  children,
  className,
  style,
  sideOffset = 4,
  align = "start",
  portal = true,
  autoFocus = true,
  onKeyDown,
  ...props
}: DropdownMenuContentProps) {
  const { open, setOpen, triggerRef, triggerId, contentId } =
    React.useContext(DropdownMenuContext);
  const contentRef = React.useRef<HTMLDivElement | null>(null);
  const position = useAnchoredPosition(open, triggerRef, contentRef, sideOffset, align);
  const restoreFocusRef = React.useRef(false);

  const close = React.useCallback(
    (restoreFocus: boolean) => {
      restoreFocusRef.current = restoreFocus;
      setOpen(false);
    },
    [setOpen],
  );

  React.useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (contentRef.current?.contains(target)) return;
      if (triggerRef.current?.contains(target)) return;
      close(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [open, close, triggerRef]);

  React.useEffect(() => {
    if (open) return;
    if (restoreFocusRef.current) triggerRef.current?.focus();
    restoreFocusRef.current = false;
  }, [open, triggerRef]);

  React.useEffect(() => {
    if (!open || !autoFocus) return;
    const frame = requestAnimationFrame(() => {
      const content = contentRef.current;
      const preferred = content?.querySelector<HTMLElement>("[data-autofocus]");
      if (preferred) {
        preferred.focus();
        return;
      }
      focusItem(menuItems(content), 0);
    });
    return () => cancelAnimationFrame(frame);
  }, [open, autoFocus]);

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return;

    const content = contentRef.current;
    const items = menuItems(content);
    const active = document.activeElement as HTMLElement | null;
    const index = active ? items.indexOf(active) : -1;
    const targetIsField =
      active?.tagName === "INPUT" ||
      active?.tagName === "TEXTAREA" ||
      active?.getAttribute("role") === "searchbox" ||
      active?.getAttribute("role") === "combobox";

    switch (event.key) {
      case "Escape":
        event.preventDefault();
        event.stopPropagation();
        close(true);
        return;
      case "Tab":
        // Menus do not trap Tab: dismiss and let the document continue.
        close(false);
        return;
      case "ArrowDown":
        if (targetIsField && items.length > 0) {
          event.preventDefault();
          focusItem(items, index >= 0 ? index + 1 : 0);
        } else if (!targetIsField) {
          event.preventDefault();
          focusItem(items, index + 1);
        }
        return;
      case "Enter":
        // Enter in the filter field commits the first matching row, matching
        // the command-palette convention; on a menu item the item owns Enter.
        if (targetIsField && items.length > 0) {
          event.preventDefault();
          items[0].click();
        }
        return;
      case "ArrowUp":
        if (targetIsField && items.length > 0) {
          event.preventDefault();
          focusItem(items, items.length - 1);
        } else if (!targetIsField) {
          event.preventDefault();
          focusItem(items, index - 1);
        }
        return;
      case "Home":
        if (!targetIsField) {
          event.preventDefault();
          focusItem(items, 0);
        }
        return;
      case "End":
        if (!targetIsField) {
          event.preventDefault();
          focusItem(items, items.length - 1);
        }
        return;
      default:
        return;
    }
  };

  if (!open) return null;

  const menu = (
    <div
      ref={contentRef}
      id={contentId}
      role="menu"
      aria-labelledby={props["aria-label"] ? undefined : triggerId}
      tabIndex={-1}
      data-state="open"
      className={cn("haru-dropdown-content", className)}
      style={{
        top: position.top,
        left: position.left,
        minWidth: position.minWidth || undefined,
        ...style,
      }}
      onKeyDown={handleKeyDown}
      {...props}
    >
      {children}
    </div>
  );

  return portal ? createPortal(menu, document.body) : menu;
}

export interface DropdownMenuItemProps
  extends Omit<React.HTMLAttributes<HTMLDivElement>, "onSelect"> {
  /** Menu role for the row; radio/checkbox rows also take `checked`. */
  role?: "menuitem" | "menuitemradio" | "menuitemcheckbox";
  checked?: boolean;
  disabled?: boolean;
  /** Destructive action styling (delete, disconnect, reset). */
  danger?: boolean;
  onSelect?: () => void;
}

export function DropdownMenuItem({
  children,
  className,
  onClick,
  onSelect,
  role = "menuitem",
  checked,
  disabled = false,
  danger = false,
  ...props
}: DropdownMenuItemProps) {
  const { setOpen, triggerRef } = React.useContext(DropdownMenuContext);

  const select = (event: React.MouseEvent<HTMLDivElement> | React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    if (event.type === "click") onClick?.(event as React.MouseEvent<HTMLDivElement>);
    onSelect?.();
    setOpen(false);
    // A committed action returns focus to the trigger, like a native menu.
    requestAnimationFrame(() => triggerRef.current?.focus());
  };

  return (
    <div
      role={role}
      tabIndex={-1}
      aria-checked={role === "menuitem" ? undefined : Boolean(checked)}
      aria-disabled={disabled || undefined}
      data-disabled={disabled || undefined}
      data-danger={danger || undefined}
      className={cn("haru-dropdown-item", className)}
      {...props}
      onClick={select}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          select(event);
        }
      }}
    >
      {children}
    </div>
  );
}

export function DropdownMenuSeparator({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      role="separator"
      aria-orientation="horizontal"
      className={cn("haru-dropdown-separator", className)}
      {...props}
    />
  );
}

export function DropdownMenuLabel({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  return <div className={cn("haru-dropdown-label", className)} {...props} />;
}

export function DropdownMenuGroup({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  return <div role="group" className={cn("haru-dropdown-group", className)} {...props} />;
}
