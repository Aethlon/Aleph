import * as React from 'react';
import { CalendarBlankIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Popover, PopoverContent, PopoverTrigger } from './popover';
import { Calendar } from './Calendar';
import { Button } from './button';
import { cx } from './_control';

export interface DatePickerProps {
  value?: Date | null;
  onChange?: (date: Date | null) => void;
  placeholder?: string;
  disabled?: boolean;
  minDate?: Date;
  maxDate?: Date;
  locale?: string;
  id?: string;
  ariaLabel?: string;
  /** Shows a small clear button beside the trigger. */
  clearable?: boolean;
  className?: string;
  style?: React.CSSProperties;
}

/**
 * A date trigger that opens `Calendar` in a `Popover`.
 *
 * Upstream shadcn `DatePicker` is a recipe rather than a component; this is the
 * HARU-owned recipe with the pieces wired: locale-aware display text, a
 * controlled or uncontrolled value, min/max bounds and keyboard access
 * through the calendar grid.
 */
export function DatePicker({
  value,
  onChange,
  placeholder = 'Pick a date',
  disabled = false,
  minDate,
  maxDate,
  locale,
  id,
  ariaLabel,
  clearable = false,
  className,
  style,
}: DatePickerProps) {
  const [open, setOpen] = React.useState(false);
  const [internal, setInternal] = React.useState<Date | null>(null);
  const selected = value !== undefined ? value : internal;

  const commit = (next: Date | null) => {
    if (value === undefined) setInternal(next);
    onChange?.(next);
  };

  const label = React.useMemo(() => {
    if (!selected) return placeholder;
    return new Intl.DateTimeFormat(locale, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
    }).format(selected);
  }, [locale, placeholder, selected]);

  return (
    <div
      className={cx('haru-date-picker', className)}
      style={{ display: 'inline-flex', alignItems: 'center', gap: 4, maxWidth: '100%', ...style }}
    >
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            id={id}
            variant="outline"
            disabled={disabled}
            aria-label={ariaLabel ?? (selected ? `Change date, ${label}` : 'Choose a date')}
            aria-haspopup="dialog"
            aria-expanded={open}
            style={{
              justifyContent: 'flex-start',
              gap: 8,
              minWidth: 168,
              maxWidth: '100%',
              paddingInline: 10,
            }}
          >
            <PhosphorIcon
              icon={CalendarBlankIcon}
              size={14}
              strokeWidth={1.7}
              color="var(--text-dim)"
            />
            <span
              style={{
                flex: 1,
                minWidth: 0,
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
                textAlign: 'left',
                color: selected ? 'var(--text-main)' : 'var(--text-dim)',
              }}
            >
              {label}
            </span>
          </Button>
        </PopoverTrigger>
        <PopoverContent align="start" className="w-auto p-2">
          <Calendar
            mode="single"
            selected={selected}
            minDate={minDate}
            maxDate={maxDate}
            locale={locale}
            onSelect={(next) => {
              commit(next instanceof Date ? next : null);
              setOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>
      {clearable && selected ? (
        <Button
          type="button"
          variant="ghost"
          size="icon"
          aria-label="Clear date"
          disabled={disabled}
          onClick={() => commit(null)}
        >
          <PhosphorIcon icon={XIcon} size={13} strokeWidth={1.8} />
        </Button>
      ) : null}
    </div>
  );
}
