import * as React from 'react';
import * as SelectPrimitive from '@radix-ui/react-select';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { CaretDownIcon, CheckIcon } from '@phosphor-icons/react';
import './select.css';

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
  [key: string]: unknown;
}

export interface SelectProps {
  options: readonly SelectOption[];
  value?: string;
  onChange?: (value: string) => void;
  placeholder?: string;
  style?: React.CSSProperties;
  disabled?: boolean;
  ariaLabel?: string;
  ariaDescribedBy?: string;
  /** Optional custom option rendering (for example a theme swatch). */
  renderOption?: (option: SelectOption, selected: boolean) => React.ReactNode;
  /** Optional custom trigger rendering. */
  renderValue?: (option: SelectOption | undefined) => React.ReactNode;
}

/**
 * One shadcn/Radix select for settings and tool surfaces.
 *
 * Radix owns the interaction: a portalled popper, focus scope, typeahead,
 * collision handling, escape dismissal and focus return. The wrapper only
 * supplies the HARU trigger, option row and the custom value/option renderers
 * that appearance swatches need. Keeping that contract here means every
 * settings caller gets the same keyboard and screen-reader behaviour.
 */
export function Select({
  options,
  value,
  onChange,
  placeholder = 'Select an option',
  style,
  disabled,
  ariaLabel,
  ariaDescribedBy,
  renderOption,
  renderValue,
}: SelectProps) {
  const selected = options.find((option) => option.value === value);

  return (
    <div className="haru-select" style={style}>
      <SelectPrimitive.Root
        value={value ?? ''}
        onValueChange={onChange}
        disabled={disabled}
      >
        <SelectPrimitive.Trigger
          className="haru-select-trigger"
          aria-label={ariaLabel}
          aria-describedby={ariaDescribedBy}
        >
          <span className="haru-select-trigger-label">
            {renderValue ? renderValue(selected) : selected?.label ?? placeholder}
          </span>
          <SelectPrimitive.Icon asChild>
            <PhosphorIcon
              icon={CaretDownIcon}
              size={14}
              strokeWidth={1.6}
              color="currentColor"
              className="haru-select-chevron"
            />
          </SelectPrimitive.Icon>
        </SelectPrimitive.Trigger>

        <SelectPrimitive.Portal>
          <SelectPrimitive.Content
            className="haru-select-popover"
            position="popper"
            side="bottom"
            align="start"
            sideOffset={4}
            collisionPadding={8}
            onEscapeKeyDown={(event) => event.stopPropagation()}
          >
            <SelectPrimitive.Viewport className="haru-select-viewport">
              {options.map((option) => (
                <SelectPrimitive.Item
                  key={option.value}
                  value={option.value}
                  textValue={option.label}
                  disabled={option.disabled}
                  className="haru-select-option"
                >
                  <SelectPrimitive.ItemText>
                    {renderOption ? renderOption(option, option.value === value) : option.label}
                  </SelectPrimitive.ItemText>
                  <SelectPrimitive.ItemIndicator className="haru-select-check">
                    <PhosphorIcon
                      icon={CheckIcon}
                      size={14}
                      strokeWidth={1.9}
                      color="currentColor"
                    />
                  </SelectPrimitive.ItemIndicator>
                </SelectPrimitive.Item>
              ))}
            </SelectPrimitive.Viewport>
          </SelectPrimitive.Content>
        </SelectPrimitive.Portal>
      </SelectPrimitive.Root>
    </div>
  );
}
