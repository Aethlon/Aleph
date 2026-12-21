import * as React from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  CaretDownIcon,
  CheckIcon,
  MagnifyingGlassIcon,
} from '@phosphor-icons/react';
import { Badge } from '../ui/Badge';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../ui/DropdownMenu';
import { Input } from '../ui/Input';
import { ThemeSwatches } from '../../packages/ui/patterns/ThemeSwatches';
import './theme-picker.css';

export interface ThemeChoice {
  value: string;
  label: string;
  swatch: string[];
  mode?: 'dark' | 'light';
}

/**
 * Searchable theme menu.
 *
 * The canonical `DropdownMenu` owns the trigger contract, portalling,
 * collision handling, focus restore, Escape and the Arrow/Home/End key model;
 * the search field filters the radio rows and ArrowDown from the field moves
 * into them. The swatch renderer is shared with the command-palette gallery, so
 * a theme looks the same in both pickers.
 */
export default function ThemePicker({
  label,
  value,
  onChange,
  options,
  placeholder = 'Choose a theme',
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: readonly ThemeChoice[];
  placeholder?: string;
}) {
  const [open, setOpen] = React.useState(false);
  const [query, setQuery] = React.useState('');
  const selected = options.find((option) => option.value === value);

  const filtered = React.useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [...options];
    return options.filter(
      (option) =>
        option.label.toLowerCase().includes(q) ||
        option.value.toLowerCase().includes(q) ||
        option.mode?.includes(q),
    );
  }, [options, query]);

  React.useEffect(() => {
    if (open) setQuery('');
  }, [open]);

  return (
    <div className="haru-theme-picker">
      <DropdownMenu open={open} onOpenChange={setOpen}>
        <DropdownMenuTrigger>
          <button
            type="button"
            className="haru-theme-picker__trigger"
            aria-label={`${label}: ${selected?.label ?? placeholder}`}
          >
            {selected ? <ThemeSwatches colors={selected.swatch} /> : null}
            <span className="haru-theme-picker__label">
              {selected?.label ?? placeholder}
            </span>
            <PhosphorIcon
              icon={CaretDownIcon}
              size={14}
              strokeWidth={1.6}
              color="currentColor"
              className="haru-theme-picker__chevron"
            />
          </button>
        </DropdownMenuTrigger>

        <DropdownMenuContent
          className="haru-theme-picker__menu"
          align="start"
          aria-label={`${label} choices`}
        >
          <div className="haru-theme-picker__search">
            <Input
              variant="bare"
              icon={<PhosphorIcon icon={MagnifyingGlassIcon} size={14} strokeWidth={1.6} color="currentColor" />}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search themes"
              aria-label={`Search ${label.toLowerCase()}`}
              spellCheck={false}
              data-autofocus
            />
          </div>
          <DropdownMenuSeparator />
          <div className="haru-theme-picker__list">
            {filtered.map((option) => {
              const isSelected = option.value === value;
              return (
                <DropdownMenuItem
                  key={option.value}
                  role="menuitemradio"
                  checked={isSelected}
                  onSelect={() => onChange(option.value)}
                  className="haru-theme-picker__option"
                >
                  <ThemeSwatches colors={option.swatch} size={12} />
                  <span className="haru-theme-picker__option-label">{option.label}</span>
                  {option.mode && (
                    <Badge variant="default" className="haru-theme-picker__mode">
                      {option.mode}
                    </Badge>
                  )}
                  {isSelected && (
                    <PhosphorIcon
                      icon={CheckIcon}
                      size={14}
                      strokeWidth={2}
                      color="currentColor"
                      className="haru-theme-picker__check"
                    />
                  )}
                </DropdownMenuItem>
              );
            })}
            {filtered.length === 0 && (
              <div className="haru-theme-picker__empty" role="status">
                No themes match “{query.trim()}”.
              </div>
            )}
          </div>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
