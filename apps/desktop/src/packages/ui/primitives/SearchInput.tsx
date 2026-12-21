import * as React from 'react';
import { MagnifyingGlassIcon, XCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';

export interface SearchInputProps
  extends Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type' | 'onChange'> {
  value: string;
  onValueChange: (value: string) => void;
  onClear?: () => void;
}

/** Search field: leading glyph, native input, one clear action. */
export const SearchInput = React.forwardRef<HTMLInputElement, SearchInputProps>(
  ({ value, onValueChange, onClear, className, placeholder = 'Search', ...props }, ref) => (
    <div className={cx('haru-control', className)}>
      <PhosphorIcon
        icon={MagnifyingGlassIcon}
        size={14}
        strokeWidth={1.6}
        color="var(--text-dim)"
        aria-hidden
      />
      <input
        ref={ref}
        type="search"
        className="haru-control-input"
        value={value}
        placeholder={placeholder}
        onChange={(event) => onValueChange(event.target.value)}
        {...props}
      />
      {value ? (
        <button
          type="button"
          aria-label="Clear search"
          onClick={() => {
            onValueChange('');
            onClear?.();
          }}
          style={{
            display: 'flex',
            color: 'var(--text-dim)',
            background: 'transparent',
            border: 0,
            padding: 0,
            cursor: 'pointer',
          }}
        >
          <PhosphorIcon icon={XCircleIcon} size={14} strokeWidth={1.6} color="currentColor" />
        </button>
      ) : null}
    </div>
  ),
);
SearchInput.displayName = 'SearchInput';
