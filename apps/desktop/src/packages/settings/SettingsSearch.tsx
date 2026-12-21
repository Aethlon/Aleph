// Settings search field: filters the nav to tabs that hold a match.
import type { KeyboardEvent as ReactKeyboardEvent } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { MagnifyingGlassIcon as Search01Icon } from '@phosphor-icons/react';

export interface SettingsSearchProps {
  query: string;
  onChange: (query: string) => void;
  onArrowDown: () => void;
  onEnter: () => void;
}

export default function SettingsSearch({ query, onChange, onArrowDown, onEnter }: SettingsSearchProps) {
  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape' && query) {
      event.stopPropagation();
      onChange('');
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      onArrowDown();
    }
    if (event.key === 'Enter') onEnter();
  };

  return (
    <label className="haru-settings-search">
      <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.5} color="var(--text-dim)" />
      <input
        value={query}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={onKeyDown}
        placeholder="Search settings…"
        aria-label="Search settings"
        spellCheck={false}
      />
    </label>
  );
}
