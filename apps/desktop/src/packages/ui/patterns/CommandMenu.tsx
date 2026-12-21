import * as React from 'react';
import { type CSSProperties, type ReactNode } from 'react';

export interface CommandMenuItem {
  id: string;
  label: string;
  description?: string;
  shortcut?: string;
  icon?: ReactNode;
  disabled?: boolean;
  keywords?: string;
}

export interface CommandMenuGroup {
  id: string;
  label?: string;
  items: readonly CommandMenuItem[];
}

export interface CommandMenuProps {
  groups: readonly CommandMenuGroup[];
  query?: string;
  onQueryChange?: (query: string) => void;
  onSelect: (item: CommandMenuItem) => void;
  placeholder?: string;
  emptyLabel?: string;
  /** Optional footer slot, for hints or scope controls. */
  footer?: ReactNode;
  style?: CSSProperties;
}

/**
 * Presentational command menu adapter.
 *
 * It owns ranking (label, description and keywords), the active row and the
 * keyboard contract (Arrow keys, Home/End, Enter). It deliberately does not
 * own the app's command registry or its global shortcut: the caller supplies
 * groups and handles the selected item, so the same adapter can drive the
 * palette, a slash menu or an inline picker.
 */
export function CommandMenu({
  groups,
  query: controlledQuery,
  onQueryChange,
  onSelect,
  placeholder = 'Type a command',
  emptyLabel = 'No matching commands.',
  footer,
  style,
}: CommandMenuProps) {
  const [internalQuery, setInternalQuery] = React.useState('');
  const query = controlledQuery ?? internalQuery;
  const [active, setActive] = React.useState(0);
  const inputRef = React.useRef<HTMLInputElement>(null);
  const listId = `${React.useId()}-command-list`;

  const setQuery = (next: string) => {
    if (controlledQuery === undefined) setInternalQuery(next);
    onQueryChange?.(next);
    setActive(0);
  };

  const flat = React.useMemo(() => {
    const needle = query.trim().toLowerCase();
    return groups.flatMap((group) =>
      group.items
        .filter((item) => {
          if (!needle) return true;
          return `${item.label} ${item.description ?? ''} ${item.keywords ?? ''}`
            .toLowerCase()
            .includes(needle);
        })
        .map((item) => ({ group, item })),
    );
  }, [groups, query]);

  React.useEffect(() => {
    if (active > flat.length - 1) setActive(Math.max(0, flat.length - 1));
  }, [active, flat.length]);

  const run = (index: number) => {
    const row = flat[index];
    if (!row || row.item.disabled) return;
    onSelect(row.item);
  };

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
        background: 'var(--bg-elevated)',
        border: '1px solid var(--border)',
        borderRadius: 'var(--radius-card)',
        boxShadow: 'var(--elevation-card)',
        overflow: 'hidden',
        ...style,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '8px 10px', borderBottom: '1px solid var(--border-subtle)' }}>
        <input
          ref={inputRef}
          autoFocus
          value={query}
          placeholder={placeholder}
          aria-label={placeholder}
          aria-controls={listId}
          aria-activedescendant={flat[active] ? `${listId}-${flat[active].item.id}` : undefined}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'ArrowDown') {
              event.preventDefault();
              setActive((index) => Math.min(index + 1, flat.length - 1));
            } else if (event.key === 'ArrowUp') {
              event.preventDefault();
              setActive((index) => Math.max(index - 1, 0));
            } else if (event.key === 'Home') {
              setActive(0);
            } else if (event.key === 'End') {
              setActive(Math.max(0, flat.length - 1));
            } else if (event.key === 'Enter') {
              event.preventDefault();
              run(active);
            }
          }}
          style={{
            flex: 1,
            minWidth: 0,
            background: 'transparent',
            border: 0,
            outline: 'none',
            color: 'var(--text-main)',
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-sm)',
          }}
        />
      </div>
      <div id={listId} role="listbox" style={{ maxHeight: 320, overflow: 'auto', padding: 4 }}>
        {flat.length === 0 ? (
          <div style={{ padding: '16px 10px', color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-xs)' }}>
            {emptyLabel}
          </div>
        ) : (
          flat.map((row, index) => (
            <React.Fragment key={`${row.group.id}-${row.item.id}`}>
              {index === 0 || flat[index - 1]?.group.id !== row.group.id ? (
                row.group.label ? (
                  <div style={{ padding: '6px 8px 2px', color: 'var(--text-faint)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)', textTransform: 'uppercase', letterSpacing: '0.07em' }}>
                    {row.group.label}
                  </div>
                ) : null
              ) : null}
              <div
                id={`${listId}-${row.item.id}`}
                role="option"
                aria-selected={index === active}
                aria-disabled={row.item.disabled}
                onMouseEnter={() => setActive(index)}
                onMouseDown={(event) => {
                  event.preventDefault();
                  run(index);
                }}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 8,
                  padding: '6px 8px',
                  borderRadius: 'var(--radius-sm)',
                  background: index === active ? 'var(--overlay-hover)' : 'transparent',
                  color: row.item.disabled ? 'var(--text-faint)' : 'var(--text-main)',
                  fontFamily: 'var(--font-sans)',
                  fontSize: 'var(--font-xs)',
                  cursor: row.item.disabled ? 'not-allowed' : 'pointer',
                  opacity: row.item.disabled ? 0.6 : 1,
                }}
              >
                {row.item.icon ? <span aria-hidden style={{ display: 'flex', color: 'var(--text-dim)' }}>{row.item.icon}</span> : null}
                <span style={{ display: 'flex', flexDirection: 'column', minWidth: 0, flex: 1 }}>
                  <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{row.item.label}</span>
                  {row.item.description ? (
                    <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-3xs)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                      {row.item.description}
                    </span>
                  ) : null}
                </span>
                {row.item.shortcut ? (
                  <kbd style={{ color: 'var(--text-faint)', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)' }}>{row.item.shortcut}</kbd>
                ) : null}
              </div>
            </React.Fragment>
          ))
        )}
      </div>
      {footer ? <div style={{ borderTop: '1px solid var(--border-subtle)', padding: '6px 10px' }}>{footer}</div> : null}
    </div>
  );
}
