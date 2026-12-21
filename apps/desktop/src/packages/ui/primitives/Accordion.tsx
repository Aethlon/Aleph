import * as React from 'react';
import { CaretDownIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';

export interface AccordionItem {
  id: string;
  title: React.ReactNode;
  content: React.ReactNode;
  disabled?: boolean;
}

export interface AccordionProps {
  items: readonly AccordionItem[];
  /** Controlled open ids. Omit for uncontrolled behaviour. */
  value?: readonly string[];
  defaultValue?: readonly string[];
  onValueChange?: (openIds: string[]) => void;
  allowMultiple?: boolean;
  className?: string;
  style?: React.CSSProperties;
}

/** Disclosure list with a controlled or uncontrolled open set. */
export function Accordion({
  items,
  value,
  defaultValue = [],
  onValueChange,
  allowMultiple = false,
  className,
  style,
}: AccordionProps) {
  const [internal, setInternal] = React.useState<string[]>([...defaultValue]);
  const open = value ? [...value] : internal;
  const baseId = React.useId();

  const toggle = (id: string) => {
    const isOpen = open.includes(id);
    const next = isOpen
      ? open.filter((entry) => entry !== id)
      : allowMultiple
        ? [...open, id]
        : [id];
    if (!value) setInternal(next);
    onValueChange?.(next);
  };

  return (
    <div className={cx(className)} style={style}>
      {items.map((item) => {
        const panelId = `${baseId}-${item.id}-panel`;
        const triggerId = `${baseId}-${item.id}-trigger`;
        const expanded = open.includes(item.id);
        return (
          <div key={item.id} className="haru-accordion-item">
            <button
              id={triggerId}
              type="button"
              className="haru-accordion-trigger"
              aria-expanded={expanded}
              aria-controls={panelId}
              disabled={item.disabled}
              onClick={() => toggle(item.id)}
            >
              <span>{item.title}</span>
              <PhosphorIcon
                icon={CaretDownIcon}
                size={12}
                strokeWidth={1.8}
                color="currentColor"
                style={{ transform: expanded ? 'rotate(180deg)' : undefined, transition: 'transform 0.15s ease' }}
              />
            </button>
            {expanded ? (
              <div id={panelId} role="region" aria-labelledby={triggerId} className="haru-accordion-panel">
                {item.content}
              </div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}
