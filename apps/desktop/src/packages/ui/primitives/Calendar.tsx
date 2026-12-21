import * as React from 'react';
import { CaretLeftIcon, CaretRightIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';
import './calendar.css';

export interface DateRange {
  from: Date | null;
  to: Date | null;
}

export type CalendarMode = 'single' | 'multiple' | 'range';
export type CalendarValue = Date | Date[] | DateRange | null;

export interface CalendarProps {
  mode?: CalendarMode;
  selected?: CalendarValue;
  onSelect?: (value: CalendarValue) => void;
  /** Controlled visible month. */
  month?: Date;
  defaultMonth?: Date;
  onMonthChange?: (month: Date) => void;
  /** 0 = Sunday, 1 = Monday. Defaults to Sunday. */
  weekStartsOn?: number;
  /** BCP 47 locale for month/weekday names. Defaults to the environment. */
  locale?: string;
  minDate?: Date;
  maxDate?: Date;
  disabled?: (date: Date) => boolean;
  showOutsideDays?: boolean;
  className?: string;
  style?: React.CSSProperties;
  ariaLabel?: string;
}

function startOfDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

function startOfMonth(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), 1);
}

function addDays(date: Date, amount: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + amount);
}

function addMonths(date: Date, amount: number): Date {
  return new Date(date.getFullYear(), date.getMonth() + amount, 1);
}

function sameDay(a: Date | null | undefined, b: Date | null | undefined): boolean {
  return (
    !!a &&
    !!b &&
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

function dateKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(
    date.getDate(),
  ).padStart(2, '0')}`;
}

function clampDayToMonth(day: number, month: Date): Date {
  const last = new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate();
  return new Date(month.getFullYear(), month.getMonth(), Math.min(day, last));
}

/**
 * A keyboard-operable month calendar.
 *
 * Upstream is react-day-picker (shadcn's `Calendar`); that package is not a
 * HARU dependency, so this is a HARU-owned implementation. It renders a real
 * ARIA grid with roving tabIndex: arrows move by day/week, Home/End jump to the
 * week edges, PageUp/PageDown move a month (Shift: a year), Enter/Space select.
 * Month and weekday names come from `Intl.DateTimeFormat`, and dates are
 * compared as local calendar days, so no locale-specific date string is
 * parsed.
 */
export function Calendar({
  mode = 'single',
  selected,
  onSelect,
  month,
  defaultMonth,
  onMonthChange,
  weekStartsOn = 0,
  locale,
  minDate,
  maxDate,
  disabled,
  showOutsideDays = true,
  className,
  style,
  ariaLabel,
}: CalendarProps) {
  const today = React.useMemo(() => startOfDay(new Date()), []);
  const initialFocus = React.useMemo<Date>(() => {
    if (selected instanceof Date) return startOfDay(selected);
    if (Array.isArray(selected) && selected[0]) return startOfDay(selected[0]);
    if (selected && !Array.isArray(selected) && !(selected instanceof Date) && selected.from) {
      return startOfDay(selected.from);
    }
    return today;
  }, [selected, today]);

  const [internalMonth, setInternalMonth] = React.useState(() =>
    startOfMonth(month ?? defaultMonth ?? initialFocus),
  );
  const viewMonth = React.useMemo(
    () => startOfMonth(month ?? internalMonth),
    [month, internalMonth],
  );
  const [focusedDate, setFocusedDate] = React.useState<Date>(initialFocus);
  const focusRequested = React.useRef(false);
  const gridRef = React.useRef<HTMLTableElement>(null);

  // Keep the roving focus inside the rendered month.
  React.useEffect(() => {
    const first = startOfMonth(viewMonth);
    const last = new Date(viewMonth.getFullYear(), viewMonth.getMonth() + 1, 0);
    setFocusedDate((previous) => (previous < first || previous > last ? first : previous));
  }, [viewMonth]);

  React.useEffect(() => {
    if (!focusRequested.current) return;
    focusRequested.current = false;
    const node = gridRef.current?.querySelector<HTMLButtonElement>(
      `[data-date="${dateKey(focusedDate)}"]`,
    );
    node?.focus();
  }, [focusedDate, viewMonth]);

  const changeMonth = React.useCallback(
    (next: Date) => {
      const normalized = startOfMonth(next);
      if (!month) setInternalMonth(normalized);
      onMonthChange?.(normalized);
    },
    [month, onMonthChange],
  );

  const monthLabel = React.useMemo(
    () => new Intl.DateTimeFormat(locale, { month: 'long', year: 'numeric' }).format(viewMonth),
    [locale, viewMonth],
  );

  const fullDateFormatter = React.useMemo(
    () =>
      new Intl.DateTimeFormat(locale, {
        weekday: 'long',
        year: 'numeric',
        month: 'long',
        day: 'numeric',
      }),
    [locale],
  );

  const weekdays = React.useMemo(() => {
    const short = new Intl.DateTimeFormat(locale, { weekday: 'short' });
    const full = new Intl.DateTimeFormat(locale, { weekday: 'long' });
    const sunday = new Date(2021, 7, 1);
    return Array.from({ length: 7 }, (_, index) => {
      const day = addDays(sunday, (weekStartsOn + index) % 7);
      return { short: short.format(day), full: full.format(day) };
    });
  }, [locale, weekStartsOn]);

  const weeks = React.useMemo(() => {
    const first = startOfMonth(viewMonth);
    const offset = (first.getDay() - weekStartsOn + 7) % 7;
    const daysInMonth = new Date(viewMonth.getFullYear(), viewMonth.getMonth() + 1, 0).getDate();
    const cellCount = Math.ceil((offset + daysInMonth) / 7) * 7;
    const start = addDays(first, -offset);
    const rows: Date[][] = [];
    for (let index = 0; index < cellCount; index += 7) {
      rows.push(Array.from({ length: 7 }, (_, column) => addDays(start, index + column)));
    }
    return rows;
  }, [viewMonth, weekStartsOn]);

  const range =
    selected && !Array.isArray(selected) && !(selected instanceof Date) ? selected : null;

  const isDateDisabled = (date: Date): boolean => {
    if (minDate && startOfDay(date) < startOfDay(minDate)) return true;
    if (maxDate && startOfDay(date) > startOfDay(maxDate)) return true;
    return disabled?.(date) ?? false;
  };

  const isSelected = (date: Date): boolean => {
    if (mode === 'single') return selected instanceof Date && sameDay(date, selected);
    if (mode === 'multiple') {
      return Array.isArray(selected) && selected.some((entry) => sameDay(entry, date));
    }
    return !!range && (sameDay(date, range.from) || sameDay(date, range.to));
  };

  const isInRange = (date: Date): boolean => {
    const from = range?.from ?? null;
    const to = range?.to ?? null;
    if (!from || !to) return false;
    const day = startOfDay(date);
    return day > startOfDay(from) && day < startOfDay(to);
  };

  // If the roving date is disabled, keep one enabled day tabbable so the grid
  // is never skipped by Tab.
  const tabbableDate = isDateDisabled(focusedDate)
    ? (weeks.flat().find((day) => !isDateDisabled(day)) ?? focusedDate)
    : focusedDate;

  const selectDate = (date: Date) => {
    if (isDateDisabled(date)) return;
    if (mode === 'single') {
      onSelect?.(date);
      return;
    }
    if (mode === 'multiple') {
      const current = Array.isArray(selected) ? selected : [];
      const exists = current.some((entry) => sameDay(entry, date));
      onSelect?.(
        exists
          ? current.filter((entry) => !sameDay(entry, date))
          : [...current, date].sort((a, b) => a.getTime() - b.getTime()),
      );
      return;
    }
    const from = range?.from ?? null;
    const to = range?.to ?? null;
    if (!from || (from && to)) onSelect?.({ from: date, to: null });
    else if (date < from) onSelect?.({ from: date, to: from });
    else onSelect?.({ from, to: date });
  };

  const goMonth = (delta: number) => {
    const next = addMonths(viewMonth, delta);
    changeMonth(next);
    setFocusedDate((previous) => clampDayToMonth(previous.getDate(), next));
  };

  const handleGridKeyDown = (event: React.KeyboardEvent<HTMLTableElement>) => {
    const base = startOfDay(focusedDate);
    let next: Date | null = null;
    switch (event.key) {
      case 'ArrowLeft':
        next = addDays(base, -1);
        break;
      case 'ArrowRight':
        next = addDays(base, 1);
        break;
      case 'ArrowUp':
        next = addDays(base, -7);
        break;
      case 'ArrowDown':
        next = addDays(base, 7);
        break;
      case 'Home':
        next = addDays(base, -((base.getDay() - weekStartsOn + 7) % 7));
        break;
      case 'End':
        next = addDays(base, 6 - ((base.getDay() - weekStartsOn + 7) % 7));
        break;
      case 'PageUp':
      case 'PageDown': {
        const direction = event.key === 'PageUp' ? -1 : 1;
        const months = event.shiftKey ? 12 : 1;
        const target = new Date(base.getFullYear(), base.getMonth() + direction * months, 1);
        next = clampDayToMonth(base.getDate(), target);
        break;
      }
      case 'Enter':
      case ' ':
        event.preventDefault();
        selectDate(base);
        return;
      default:
        return;
    }
    event.preventDefault();
    focusRequested.current = true;
    setFocusedDate(next);
    if (next.getMonth() !== viewMonth.getMonth() || next.getFullYear() !== viewMonth.getFullYear()) {
      changeMonth(next);
    }
  };

  return (
    <div
      className={cx('haru-calendar', className)}
      style={style}
      role="group"
      aria-label={ariaLabel ?? 'Calendar'}
    >
      <div className="haru-calendar-header">
        <button
          type="button"
          className="haru-calendar-nav"
          aria-label="Previous month"
          onClick={() => goMonth(-1)}
        >
          <PhosphorIcon icon={CaretLeftIcon} size={13} strokeWidth={1.8} />
        </button>
        <div className="haru-calendar-caption" aria-live="polite" aria-atomic="true">
          {monthLabel}
        </div>
        <button
          type="button"
          className="haru-calendar-nav"
          aria-label="Next month"
          onClick={() => goMonth(1)}
        >
          <PhosphorIcon icon={CaretRightIcon} size={13} strokeWidth={1.8} />
        </button>
      </div>
      <table
        ref={gridRef}
        role="grid"
        aria-label={monthLabel}
        className="haru-calendar-grid"
        onKeyDown={handleGridKeyDown}
      >
        <thead>
          <tr>
            {weekdays.map((weekday) => (
              <th key={weekday.full} scope="col" abbr={weekday.full}>
                <span aria-hidden="true">{weekday.short}</span>
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {weeks.map((week) => (
            <tr key={dateKey(week[0])}>
              {week.map((day) => {
                const outside = day.getMonth() !== viewMonth.getMonth();
                if (outside && !showOutsideDays) {
                  return <td key={dateKey(day)} role="presentation" />;
                }
                const dayDisabled = isDateDisabled(day);
                const daySelected = isSelected(day);
                const dayInRange = isInRange(day);
                const isToday = sameDay(day, today);
                const isRangeStart = !!range?.from && sameDay(day, range.from);
                const isRangeEnd = !!range?.to && sameDay(day, range.to);
                return (
                  <td
                    key={dateKey(day)}
                    role="presentation"
                    className={cx(
                      'haru-calendar-cell',
                      outside && 'is-outside',
                      dayInRange && 'is-in-range',
                      isRangeStart && 'is-range-start',
                      isRangeEnd && 'is-range-end',
                    )}
                  >
                    <button
                      type="button"
                      role="gridcell"
                      className="haru-calendar-day"
                      data-date={dateKey(day)}
                      data-selected={daySelected || undefined}
                      data-today={isToday || undefined}
                      data-outside={outside || undefined}
                      tabIndex={sameDay(day, tabbableDate) ? 0 : -1}
                      disabled={dayDisabled}
                      aria-selected={daySelected}
                      aria-current={isToday ? 'date' : undefined}
                      aria-label={fullDateFormatter.format(day)}
                      onClick={() => {
                        setFocusedDate(startOfDay(day));
                        if (outside) changeMonth(day);
                        selectDate(day);
                      }}
                      onFocus={() => setFocusedDate(startOfDay(day))}
                    >
                      {day.getDate()}
                    </button>
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
