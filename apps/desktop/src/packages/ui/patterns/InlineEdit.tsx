import * as React from 'react';
import { type CSSProperties } from 'react';
import './patterns.css';

export interface InlineEditProps {
  value: string;
  onSave: (value: string) => void;
  label?: string;
  placeholder?: string;
  disabled?: boolean;
  /** Begin in editing mode (for a freshly created row). */
  defaultEditing?: boolean;
  style?: CSSProperties;
}

/**
 * Click-to-edit text. Enter or blur saves, Escape cancels. The read state is a
 * plain text node so the row keeps the surrounding list's line height.
 */
export function InlineEdit({
  value,
  onSave,
  label = 'Edit value',
  placeholder = 'Empty',
  disabled = false,
  defaultEditing = false,
  style,
}: InlineEditProps) {
  const [editing, setEditing] = React.useState(defaultEditing);
  const [draft, setDraft] = React.useState(value);
  const inputRef = React.useRef<HTMLInputElement>(null);

  React.useEffect(() => {
    if (!editing) setDraft(value);
  }, [value, editing]);

  React.useEffect(() => {
    if (editing) inputRef.current?.select();
  }, [editing]);

  const commit = () => {
    setEditing(false);
    if (draft !== value) onSave(draft);
  };

  if (editing) {
    return (
      <input
        ref={inputRef}
        className="haru-inline-edit-input"
        aria-label={label}
        value={draft}
        placeholder={placeholder}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault();
            commit();
          } else if (event.key === 'Escape') {
            event.preventDefault();
            setDraft(value);
            setEditing(false);
          }
        }}
        style={style}
      />
    );
  }

  return (
    <button
      type="button"
      disabled={disabled}
      onClick={() => setEditing(true)}
      aria-label={`${label}: ${value || placeholder}`}
      style={{
        display: 'block',
        width: '100%',
        textAlign: 'left',
        padding: '2px 6px',
        margin: '-2px -6px',
        borderRadius: 'var(--radius-sm)',
        background: 'transparent',
        color: value ? 'var(--text-main)' : 'var(--text-faint)',
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-xs)',
        cursor: disabled ? 'not-allowed' : 'text',
        ...style,
      }}
    >
      {value || placeholder}
    </button>
  );
}
