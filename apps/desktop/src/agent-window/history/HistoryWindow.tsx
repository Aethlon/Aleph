import { useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  GitBranchIcon,
  ClockCounterClockwiseIcon as HistoryIcon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { useAgentWindowStore } from '../agentStore';
import type { ConversationItem, ProjectConversationGroup } from '../conversations/useConversations';
import { formatSessionTime } from '../conversations/useConversations';

const EASE_SNAPPY: [number, number, number, number] = [0.16, 1, 0.3, 1];
/** The palette is a search surface, not a full transcript: cap the DOM rows a
 *  thousand-session history can create at once, and say when it is capped. */
const MAX_ROWS = 200;

/**
 * HistoryWindow — a command-palette over every conversation, grouped by
 * project. The rail keeps the recent few visible; this is where the rest live,
 * searched by title or project and openable with the keyboard alone.
 */
export default function HistoryWindow({
  groups,
  flat,
  onClose,
}: {
  groups: ProjectConversationGroup[];
  flat: ConversationItem[];
  onClose: () => void;
}) {
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  // The dialog is aria-modal: hand focus back to the trigger when it closes so
  // the keyboard does not land on <body>. Registered before the autofocus
  // effect below, otherwise it captures the input itself.
  useEffect(() => {
    const previous = document.activeElement;
    return () => {
      if (previous instanceof HTMLElement && document.contains(previous)) previous.focus();
    };
  }, []);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const trimmed = query.trim().toLowerCase();

  const results = useMemo(() => {
    // A thread can own several sessions; the palette lists conversations, so
    // keep the newest row per thread instead of repeating the same title.
    const seen = new Set<string>();
    return [...flat]
      .sort((a, b) => b.startedAtMs - a.startedAtMs)
      .filter((item) => {
        if (seen.has(item.threadId)) return false;
        seen.add(item.threadId);
        return true;
      })
      .filter((item) => {
        if (!trimmed) return true;
        const project = groups.find((g) => g.dir === item.dir)?.label ?? item.dir;
        return (
          item.title.toLowerCase().includes(trimmed) ||
          project.toLowerCase().includes(trimmed) ||
          item.dir.toLowerCase().includes(trimmed)
        );
      });
  }, [flat, groups, trimmed]);

  const rows = results.length > MAX_ROWS ? results.slice(0, MAX_ROWS) : results;

  useEffect(() => setCursor(0), [trimmed]);
  // Live conversation updates can shrink the list under the cursor.
  useEffect(() => {
    setCursor((c) => Math.min(c, Math.max(0, rows.length - 1)));
  }, [rows.length]);

  const open = (item: ConversationItem) => {
    openConversation(item.threadId, item.dir);
    onClose();
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.key === 'Tab') {
      // aria-modal is a promise, not a decoration: keep Tab inside the dialog.
      const dialog = event.currentTarget as HTMLElement;
      const focusable = Array.from(
        dialog.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((element) => element.getClientRects().length > 0);
      if (focusable.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || !dialog.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !dialog.contains(active))) {
        event.preventDefault();
        first.focus();
      }
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setCursor((c) => {
        // An empty result set has no row 0; scrollIntoView(-1) is a no-op and
        // aria-selected should never point past the rendered rows.
        const next = Math.max(0, Math.min(rows.length - 1, c + 1));
        listRef.current
          ?.querySelector<HTMLElement>(`[data-index="${next}"]`)
          ?.scrollIntoView({ block: 'nearest' });
        return next;
      });
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setCursor((c) => {
        const next = Math.max(0, c - 1);
        listRef.current
          ?.querySelector<HTMLElement>(`[data-index="${next}"]`)
          ?.scrollIntoView({ block: 'nearest' });
        return next;
      });
    } else if (event.key === 'Enter') {
      event.preventDefault();
      const item = rows[cursor];
      if (item) open(item);
    }
  };

  const projectLabel = (dir: string) =>
    groups.find((g) => g.dir === dir)?.label ?? dir.split(/[/\\]/).pop() ?? dir;

  return (
    <motion.div
      className="haw-history-backdrop"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.16, ease: EASE_SNAPPY }}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <motion.div
        className="haw-history"
        role="dialog"
        aria-modal="true"
        aria-label="Conversation history"
        initial={{ opacity: 0, y: -8, scale: 0.985 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        exit={{ opacity: 0, y: -8, scale: 0.985 }}
        transition={{ duration: 0.18, ease: EASE_SNAPPY }}
        onKeyDown={onKeyDown}
      >
        <div className="haw-history-search">
          <PhosphorIcon icon={Search01Icon} size={16} strokeWidth={1.8} color="currentColor" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search conversations…"
            aria-label="Search conversations"
          />
          <button type="button" className="haw-icon-btn" title="Close" aria-label="Close conversation history" onClick={onClose}>
            <PhosphorIcon icon={Cancel01Icon} size={15} strokeWidth={1.9} color="currentColor" />
          </button>
        </div>

        <div className="haw-history-list" ref={listRef} role="listbox" aria-label="Conversations">
          {results.length === 0 && (
            <div className="haw-history-empty">
              <PhosphorIcon icon={HistoryIcon} size={22} strokeWidth={1.4} color="currentColor" />
              <span>{trimmed ? `No conversation matches “${query.trim()}”.` : 'No conversations yet.'}</span>
            </div>
          )}
          {rows.map((item, index) => (
            <button
              key={item.threadId}
              type="button"
              role="option"
              aria-selected={index === cursor}
              data-index={index}
              className={`haw-history-row${index === cursor ? ' haw-cursor' : ''}`}
              onMouseMove={() => setCursor(index)}
              onClick={() => open(item)}
            >
              {item.running && !item.pending ? (
                <span className="haw-run-dot" />
              ) : (
                <span className="haw-history-dot" />
              )}
              <span className="haw-history-row-main">
                <span className="haw-history-row-title">{item.title || 'Untitled conversation'}</span>
                <span className="haw-history-row-meta">
                  {projectLabel(item.dir)}
                  {item.worktree ? ' · worktree' : ''}
                  {item.queuedCount ? ` · +${item.queuedCount} queued` : ''}
                </span>
              </span>
              {item.worktree && (
                <PhosphorIcon icon={GitBranchIcon} size={13} strokeWidth={1.7} color="currentColor" />
              )}
              <span
                className="haw-history-row-time"
                title={new Date(item.startedAtMs).toLocaleString()}
              >
                {formatSessionTime(item.startedAtMs)}
              </span>
            </button>
          ))}
        </div>

        <div className="haw-history-foot">
          <span><kbd>↑</kbd><kbd>↓</kbd> navigate</span>
          <span><kbd>↵</kbd> open</span>
          <span><kbd>esc</kbd> close</span>
          <span className="haw-history-count">
            {results.length} conversation{results.length === 1 ? '' : 's'}
            {results.length > rows.length ? ` · showing first ${rows.length}` : ''}
          </span>
        </div>
      </motion.div>
    </motion.div>
  );
}

/** Mount point that owns its own AnimatePresence so exit runs before unmount. */
export function HistoryWindowHost({
  open,
  groups,
  flat,
  onClose,
}: {
  open: boolean;
  groups: ProjectConversationGroup[];
  flat: ConversationItem[];
  onClose: () => void;
}) {
  return (
    <AnimatePresence>
      {open && <HistoryWindow groups={groups} flat={flat} onClose={onClose} />}
    </AnimatePresence>
  );
}
