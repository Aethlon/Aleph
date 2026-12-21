import { type CSSProperties } from 'react';
import { SearchInput } from '../primitives/SearchInput';

export interface SearchFieldProps {
  value: string;
  onValueChange: (value: string) => void;
  placeholder?: string;
  label?: string;
  onClear?: () => void;
  disabled?: boolean;
  style?: CSSProperties;
}

/** Labelled search field: one label, one input, one clear action. */
export function SearchField({ value, onValueChange, placeholder = 'Search', label, onClear, disabled, style }: SearchFieldProps) {
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 4, ...style }}>
      {label ? (
        <span
          style={{
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-3xs)',
            color: 'var(--text-muted)',
            letterSpacing: '0.05em',
            textTransform: 'uppercase',
          }}
        >
          {label}
        </span>
      ) : null}
      <SearchInput
        value={value}
        onValueChange={onValueChange}
        onClear={onClear}
        placeholder={placeholder}
        disabled={disabled}
        aria-label={label ?? placeholder}
      />
    </div>
  );
}
