import * as React from 'react';
import { ToggleButton } from './ToggleButton';
import { cx } from './_control';

export type ToggleGroupValue = string | string[];

export interface ToggleGroupOption {
  value: string;
  label: React.ReactNode;
  icon?: React.ReactNode;
  disabled?: boolean;
  /** Accessible name when the label is icon-only. */
  ariaLabel?: string;
  className?: string;
}

export interface ToggleGroupProps {
  options: readonly ToggleGroupOption[];
  /** `single` keeps one pressed value, `multiple` keeps a set. */
  type?: 'single' | 'multiple';
  value?: ToggleGroupValue;
  defaultValue?: ToggleGroupValue;
  onValueChange?: (value: ToggleGroupValue) => void;
  disabled?: boolean;
  orientation?: 'horizontal' | 'vertical';
  size?: 'default' | 'sm' | 'lg' | 'icon';
  ariaLabel?: string;
  className?: string;
  style?: React.CSSProperties;
}

function toArray(value: ToggleGroupValue): string[] {
  if (Array.isArray(value)) return value;
  return value ? [value] : [];
}

/**
 * A set of toggle buttons that behave as one control.
 *
 * Upstream is `@radix-ui/react-toggle-group`; that package is not a HARU
 * dependency, so this is a HARU-owned implementation composed from
 * `ToggleButton`. It keeps the Radix contract that matters here: a labelled
 * group, `aria-pressed` on every item, and a roving tabIndex moved by the arrow
 * keys (Home/End jump to the ends).
 */
export function ToggleGroup({
  options,
  type = 'single',
  value,
  defaultValue,
  onValueChange,
  disabled = false,
  orientation = 'horizontal',
  size = 'sm',
  ariaLabel,
  className,
  style,
}: ToggleGroupProps) {
  const [internal, setInternal] = React.useState<ToggleGroupValue>(
    defaultValue ?? (type === 'multiple' ? [] : ''),
  );
  const current = value ?? internal;
  const selected = toArray(current);
  const buttons = React.useRef<Array<HTMLButtonElement | null>>([]);

  const commit = (next: ToggleGroupValue) => {
    if (value === undefined) setInternal(next);
    onValueChange?.(next);
  };

  const toggle = (optionValue: string) => {
    if (type === 'multiple') {
      const set = new Set(selected);
      if (set.has(optionValue)) set.delete(optionValue);
      else set.add(optionValue);
      commit([...set]);
      return;
    }
    commit(current === optionValue ? '' : optionValue);
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const prevKey = orientation === 'vertical' ? 'ArrowUp' : 'ArrowLeft';
    const nextKey = orientation === 'vertical' ? 'ArrowDown' : 'ArrowRight';
    const enabled = options
      .map((option, index) => ({ option, index }))
      .filter(({ option }) => !option.disabled && !disabled);
    if (!enabled.length) return;

    const focused = enabled.findIndex(({ index }) => buttons.current[index] === document.activeElement);
    let target: number | undefined;
    if (event.key === prevKey) target = focused <= 0 ? enabled.length - 1 : focused - 1;
    else if (event.key === nextKey) target = focused >= enabled.length - 1 ? 0 : focused + 1;
    else if (event.key === 'Home') target = 0;
    else if (event.key === 'End') target = enabled.length - 1;
    if (target === undefined) return;

    event.preventDefault();
    buttons.current[enabled[target].index]?.focus();
  };

  const firstEnabled = options.findIndex((option) => !option.disabled && !disabled);
  const selectedEnabled = options.findIndex(
    (option) => !option.disabled && !disabled && selected.includes(option.value),
  );
  const tabbable = selectedEnabled >= 0 ? selectedEnabled : firstEnabled;

  return (
    <div
      role="group"
      aria-label={ariaLabel}
      aria-orientation={orientation}
      data-orientation={orientation}
      className={cx('haru-toggle-group', className)}
      onKeyDown={handleKeyDown}
      style={{
        display: 'inline-flex',
        flexDirection: orientation === 'vertical' ? 'column' : 'row',
        alignItems: 'stretch',
        flexWrap: orientation === 'vertical' ? 'nowrap' : 'wrap',
        gap: 2,
        padding: 2,
        maxWidth: '100%',
        background: 'var(--bg-surface)',
        borderRadius: 'var(--radius-input)',
        ...style,
      }}
    >
      {options.map((option, index) => (
        <ToggleButton
          key={option.value}
          ref={(node) => {
            buttons.current[index] = node;
          }}
          pressed={selected.includes(option.value)}
          onPressedChange={() => toggle(option.value)}
          disabled={disabled || option.disabled}
          variant="ghost"
          size={size}
          tabIndex={index === tabbable ? 0 : -1}
          aria-label={option.ariaLabel}
          className={cx('haru-toggle-group-item', option.className)}
        >
          {option.icon}
          {option.label}
        </ToggleButton>
      ))}
    </div>
  );
}
