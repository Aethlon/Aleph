import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ChatCircleIcon,
  MagnifyingGlassIcon,
  UsersThreeIcon,
  XIcon,
} from '@phosphor-icons/react';

export interface SearchEntry {
  key: string;
  title: string;
  meta: string;
  kind: 'session' | 'room';
  onSelect: () => void;
}

export interface SessionSearchPanelProps {
  open: boolean;
  onClose: () => void;
  entries: SearchEntry[];
}

/** Command-palette style session search over the left rail. */
export default function SessionSearchPanel({ open, onClose, entries }: SessionSearchPanelProps) {
  const [query, setQuery] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    setQuery('');
    const timer = window.setTimeout(() => inputRef.current?.focus(), 0);
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
      }
    };
    document.addEventListener('keydown', onKey, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('keydown', onKey, true);
    };
  }, [open]);

  const results = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return entries.slice(0, 60);
    return entries
      .filter(
        (entry) =>
          entry.title.toLowerCase().includes(needle) ||
          entry.meta.toLowerCase().includes(needle),
      )
      .slice(0, 60);
  }, [entries, query]);

  if (!open) return null;

  return createPortal(
    <div
      className="haw-search-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        className="haw-search-panel"
        role="dialog"
        aria-modal="true"
        aria-label="Search sessions"
      >
        <div className="haw-search-field">
          <PhosphorIcon icon={MagnifyingGlassIcon} size={15} strokeWidth={1.7} color="currentColor" />
          <input
            ref={inputRef}
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search past sessions"
            aria-label="Search sessions"
          />
          <button type="button" className="haw-search-close" aria-label="Close search" title="Close search" onClick={onClose}>
            <PhosphorIcon icon={XIcon} size={14} strokeWidth={1.8} color="currentColor" />
          </button>
        </div>
        <div className="haw-search-results" role="listbox" aria-label="Past sessions">
          {results.length === 0 ? (
            <div className="haw-search-empty">No matching sessions</div>
          ) : (
            results.map((entry) => (
              <button
                key={entry.key}
                type="button"
                role="option"
                aria-selected="false"
                className="haw-search-result"
                onClick={() => {
                  onClose();
                  entry.onSelect();
                }}
              >
                <span className="haw-search-result-icon" aria-hidden="true">
                  <PhosphorIcon
                    icon={entry.kind === 'room' ? UsersThreeIcon : ChatCircleIcon}
                    size={14}
                    strokeWidth={1.7}
                    color="currentColor"
                  />
                </span>
                <span className="haw-search-result-title">{entry.title}</span>
                <span className="haw-search-result-meta">{entry.meta}</span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
