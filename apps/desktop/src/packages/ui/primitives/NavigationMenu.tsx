import * as React from 'react';
import { CaretDownIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';
import './navigation-menu.css';

interface NavigationMenuItemContextValue {
  open: boolean;
  setOpen: (open: boolean) => void;
  triggerId: string;
  contentId: string;
}

const NavigationMenuItemContext =
  React.createContext<NavigationMenuItemContextValue | null>(null);

function useNavigationMenuItem(): NavigationMenuItemContextValue {
  const context = React.useContext(NavigationMenuItemContext);
  if (!context) {
    throw new Error('NavigationMenu subcomponents must be used inside NavigationMenuItem');
  }
  return context;
}

export interface NavigationMenuProps extends React.HTMLAttributes<HTMLElement> {
  /** Accessible name for the nav landmark. */
  label?: string;
  orientation?: 'horizontal' | 'vertical';
}

/** The semantic `<nav>` root of the menu. */
export const NavigationMenu = React.forwardRef<HTMLElement, NavigationMenuProps>(
  ({ label = 'Main', orientation = 'horizontal', className, children, ...props }, ref) => (
    <nav
      ref={ref}
      aria-label={label}
      data-orientation={orientation}
      className={cx('haru-navmenu', className)}
      {...props}
    >
      {children}
    </nav>
  ),
);
NavigationMenu.displayName = 'NavigationMenu';

export const NavigationMenuList = React.forwardRef<
  HTMLUListElement,
  React.HTMLAttributes<HTMLUListElement>
>(({ className, ...props }, ref) => (
  <ul ref={ref} className={cx('haru-navmenu-list', className)} {...props} />
));
NavigationMenuList.displayName = 'NavigationMenuList';

export type NavigationMenuItemProps = React.LiHTMLAttributes<HTMLLIElement>;

/** One `<li>`; owns the disclosure state of its trigger/content pair. */
export const NavigationMenuItem = React.forwardRef<
  HTMLLIElement,
  NavigationMenuItemProps
>(({ className, children, onBlur, ...props }, ref) => {
  const generated = React.useId();
  const [open, setOpen] = React.useState(false);
  const itemRef = React.useRef<HTMLLIElement | null>(null);

  React.useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!itemRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      setOpen(false);
      itemRef.current?.querySelector<HTMLButtonElement>('button[aria-expanded]')?.focus();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const context = React.useMemo<NavigationMenuItemContextValue>(
    () => ({
      open,
      setOpen,
      triggerId: `${generated}-trigger`,
      contentId: `${generated}-content`,
    }),
    [open, generated],
  );

  return (
    <NavigationMenuItemContext.Provider value={context}>
      <li
        ref={(node) => {
          itemRef.current = node;
          if (typeof ref === 'function') ref(node);
          else if (ref) ref.current = node;
        }}
        className={cx('haru-navmenu-item', className)}
        onBlur={(event) => {
          onBlur?.(event);
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
            setOpen(false);
          }
        }}
        {...props}
      >
        {children}
      </li>
    </NavigationMenuItemContext.Provider>
  );
});
NavigationMenuItem.displayName = 'NavigationMenuItem';

export interface NavigationMenuLinkProps
  extends React.AnchorHTMLAttributes<HTMLAnchorElement> {
  /** Marks the current page: sets `aria-current="page"` and the active tone. */
  active?: boolean;
}

export const NavigationMenuLink = React.forwardRef<
  HTMLAnchorElement,
  NavigationMenuLinkProps
>(({ active, className, ...props }, ref) => (
  <a
    ref={ref}
    aria-current={active ? 'page' : undefined}
    data-active={active || undefined}
    className={cx('haru-navmenu-link', className)}
    {...props}
  />
));
NavigationMenuLink.displayName = 'NavigationMenuLink';

export const NavigationMenuTrigger = React.forwardRef<
  HTMLButtonElement,
  React.ButtonHTMLAttributes<HTMLButtonElement>
>(({ className, children, onClick, onKeyDown, ...props }, ref) => {
  const { open, setOpen, triggerId, contentId } = useNavigationMenuItem();

  const focusFirstContentItem = React.useCallback(() => {
    window.requestAnimationFrame(() => {
      document
        .getElementById(contentId)
        ?.querySelector<HTMLElement>('a, button, [tabindex]:not([tabindex="-1"])')
        ?.focus();
    });
  }, [contentId]);

  return (
    <button
      ref={ref}
      type="button"
      id={triggerId}
      aria-expanded={open}
      aria-controls={contentId}
      className={cx('haru-navmenu-trigger', className)}
      onClick={(event) => {
        onClick?.(event);
        if (!event.defaultPrevented) setOpen(!open);
      }}
      onKeyDown={(event) => {
        onKeyDown?.(event);
        if (event.defaultPrevented) return;
        if (event.key === 'ArrowDown') {
          event.preventDefault();
          setOpen(true);
          focusFirstContentItem();
        }
      }}
      {...props}
    >
      {children}
      <PhosphorIcon icon={CaretDownIcon} size={11} strokeWidth={1.8} />
    </button>
  );
});
NavigationMenuTrigger.displayName = 'NavigationMenuTrigger';

export const NavigationMenuContent = React.forwardRef<
  HTMLDivElement,
  React.HTMLAttributes<HTMLDivElement>
>(({ className, children, ...props }, ref) => {
  const { open, triggerId, contentId } = useNavigationMenuItem();
  if (!open) return null;
  return (
    <div
      ref={ref}
      id={contentId}
      aria-labelledby={triggerId}
      className={cx('haru-navmenu-content', className)}
      {...props}
    >
      {children}
    </div>
  );
});
NavigationMenuContent.displayName = 'NavigationMenuContent';
