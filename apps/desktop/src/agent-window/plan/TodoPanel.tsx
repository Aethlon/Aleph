import { useEffect, useMemo, useState } from 'react';
import { CaretDownIcon, CaretRightIcon, CheckIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { todoList, type TodoItem } from '../../lib/api/todos';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import './todo-panel.css';

export interface TodoPanelProps {
  dir: string;
  sessionId: string;
  /** Other sessions in the same thread whose events should also update the panel. */
  sessionIds?: string[];
}

interface TodosUpdatedPayload {
  session_id?: string;
  dir?: string;
  items?: TodoItem[];
}

/**
 * Live per-session todo checklist shown above the composer.
 *
 * The agent writes it through the `todo_write` tool; the backend persists it
 * per session and publishes `session.todos.updated`. The panel loads the
 * current list on open and follows the event stream while the run updates it.
 */
export default function TodoPanel({ dir, sessionId, sessionIds }: TodoPanelProps) {
  const [items, setItems] = useState<TodoItem[]>([]);
  const [collapsed, setCollapsed] = useState(false);
  const idKey = useMemo(() => sessionIds?.join('|') ?? '', [sessionIds]);

  useEffect(() => {
    let cancelled = false;
    setItems([]);
    if (!dir || !sessionId) return;
    void todoList(dir, sessionId)
      .then((next) => {
        if (!cancelled) setItems(Array.isArray(next) ? next : []);
      })
      .catch(() => {
        if (!cancelled) setItems([]);
      });
    return () => {
      cancelled = true;
    };
  }, [dir, sessionId]);

  useEffect(() => {
    const ids = new Set([sessionId, ...(idKey ? idKey.split('|') : [])].filter(Boolean));
    const off = globalEventBus.on<TodosUpdatedPayload>('session.todos.updated', (payload) => {
      if (!payload || typeof payload !== 'object') return;
      const sid = typeof payload.session_id === 'string' ? payload.session_id : '';
      if (sid && !ids.has(sid)) return;
      if (!Array.isArray(payload.items)) return;
      setItems(payload.items);
    });
    return off;
  }, [sessionId, idKey]);

  if (items.length === 0) return null;
  const done = items.filter((item) => item.status === 'completed').length;
  const total = items.length;

  return (
    <section className="haw-todo" aria-label="Live todo list">
      <button
        type="button"
        className="haw-todo-head"
        aria-expanded={!collapsed}
        aria-label={collapsed ? 'Expand todo list' : 'Collapse todo list'}
        onClick={() => setCollapsed((value) => !value)}
      >
        <PhosphorIcon
          icon={collapsed ? CaretRightIcon : CaretDownIcon}
          size={12}
          strokeWidth={2}
          color="currentColor"
        />
        <span className="haw-todo-title">Todo</span>
        <span className="haw-todo-count">
          {done}/{total}
        </span>
        <span className="haw-todo-track" aria-hidden="true">
          <span
            className="haw-todo-fill"
            style={{ width: `${total ? Math.round((done / total) * 100) : 0}%` }}
          />
        </span>
      </button>
      {!collapsed && (
        <ul className="haw-todo-list">
          {items.map((item) => (
            <li key={item.id} className="haw-todo-item" data-status={item.status}>
              <span className="haw-todo-mark" aria-hidden="true">
                {item.status === 'completed' ? (
                  <PhosphorIcon icon={CheckIcon} size={10} strokeWidth={2.6} color="currentColor" />
                ) : item.status === 'cancelled' ? (
                  <PhosphorIcon icon={XIcon} size={10} strokeWidth={2.6} color="currentColor" />
                ) : null}
              </span>
              <span className="haw-todo-text">{item.content}</span>
              <span className="haw-todo-status">{item.status.replace(/_/g, ' ')}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
