import * as React from 'react';
import { cx } from './_control';

export interface ComboboxOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export interface ComboboxProps {
  options: readonly ComboboxOption[];
  value?: string;
  onValueChange?: (value: string) => void;
  placeholder?: string;
  label?: string;
  id?: string;
  disabled?: boolean;
  className?: string;
  style?: React.CSSProperties;
}

/**
 * Editable combobox over a filtered listbox. Keyboard contract: Arrow keys
 * move the active option, Enter selects, Escape closes, Home/End jump.
 */
export function Combobox({
  options,
  value,
  onValueChange,
  placeholder = 'Type to filter',
  label,
  id,
  disabled,
  className,
  style,
}: ComboboxProps) {
  const generated = React.useId();
  const inputId = id ?? generated;
  const listId = `${inputId}-listbox`;
  const rootRef = React.useRef<HTMLDivElement>(null);
  const selected = options.find((option) => option.value === value);
  const [query, setQuery] = React.useState(selected?.label ?? '');
  const [open, setOpen] = React.useState(false);
  const [active, setActive] = React.useState(0);

  React.useEffect(() => {
    setQuery(selected?.label ?? '');
  }, [selected?.label]);

  React.useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => document.removeEventListener('mousedown', onPointerDown);
  }, [open]);

  const filtered = React.useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return options;
    return options.filter((option) => option.label.toLowerCase().includes(needle));
  }, [options, query]);

  // Keep the active descendant inside the filtered window: a query that
  // shortens the list must not leave ArrowDown pointing at a row that is gone.
  React.useEffect(() => {
    setActive((index) => Math.min(index, Math.max(filtered.length - 1, 0)));
  }, [filtered.length]);

  const choose = (option: ComboboxOption) => {
    if (option.disabled) return;
    onValueChange?.(option.value);
    setQuery(option.label);
    setOpen(false);
  };

  return (
    <div className={cx('haru-combobox', className)} style={style} ref={rootRef}>
      {label ? (
        <label
          htmlFor={inputId}
          style={{
            display: 'block',
            marginBottom: 4,
            fontSize: 'var(--font-3xs)',
            color: 'var(--text-muted)',
            letterSpacing: '0.05em',
            textTransform: 'uppercase',
          }}
        >
          {label}
        </label>
      ) : null}
      <div className="haru-control">
        <input
          id={inputId}
          role="combobox"
          aria-expanded={open}
          aria-haspopup="listbox"
          aria-controls={open ? listId : undefined}
          aria-autocomplete="list"
          aria-activedescendant={
            open && filtered[active] ? `${listId}-${filtered[active].value}` : undefined
          }
          className="haru-control-input"
          value={query}
          placeholder={placeholder}
          disabled={disabled}
          onChange={(event) => {
            setQuery(event.target.value);
            setOpen(true);
            setActive(0);
          }}
          onFocus={() => setOpen(true)}
          onKeyDown={(event) => {
            if (event.key === 'ArrowDown') {
              event.preventDefault();
              setOpen(true);
              setActive((index) => Math.min(index + 1, Math.max(filtered.length - 1, 0)));
            } else if (event.key === 'ArrowUp') {
              event.preventDefault();
              setActive((index) => Math.max(index - 1, 0));
            } else if (event.key === 'Home') {
              setActive(0);
            } else if (event.key === 'End') {
              setActive(filtered.length - 1);
            } else if (event.key === 'Enter' && open && filtered[active]) {
              event.preventDefault();
              choose(filtered[active]);
            } else if (event.key === 'Escape') {
              setOpen(false);
            }
          }}
        />
      </div>
      {open && filtered.length > 0 ? (
        <div id={listId} role="listbox" className="haru-combobox-list">
          {filtered.map((option, index) => (
            <div
              key={option.value}
              id={`${listId}-${option.value}`}
              role="option"
              aria-selected={option.value === value}
              aria-disabled={option.disabled}
              data-active={index === active}
              className="haru-combobox-option"
              style={index === active ? { background: 'var(--overlay-hover)' } : undefined}
              onMouseDown={(event) => {
                event.preventDefault();
                choose(option);
              }}
            >
              {option.label}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
