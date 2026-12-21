/**
 * Generic entity card and row, driven by `CrewFieldConfig` + `CrewActionConfig`.
 *
 * The roster uses the card shape; the task and trigger lists use the row
 * shape. Both render whatever the config declares.
 */

import type { ReactNode } from 'react';
import { ActionBar } from './ActionBar';
import { FieldList } from './FieldList';
import type { CrewActionConfig, CrewActionContext, CrewFieldConfig } from '../config';

/** Roster card: a selectable summary of one agent. */
export function EntityCard<T>({
  entity,
  title,
  fields,
  selected,
  onSelect,
  ariaLabel,
  leading,
  trailing,
}: {
  entity: T;
  title: string;
  fields: readonly CrewFieldConfig<T>[];
  selected: boolean;
  onSelect: () => void;
  ariaLabel: string;
  leading?: ReactNode;
  trailing?: ReactNode;
}) {
  return (
    <li>
      <button
        type="button"
        className="crew-card"
        data-selected={selected ? 'true' : undefined}
        aria-label={ariaLabel}
        aria-current={selected ? 'true' : undefined}
        onClick={onSelect}
      >
        <span className="crew-card-head">
          {leading}
          <span className="crew-card-title">{title}</span>
          {trailing}
        </span>
        <FieldList entity={entity} fields={fields} layout="inline" />
      </button>
    </li>
  );
}

/** One row in a list (tasks, triggers) with its fields and actions. */
export function EntityRow<T>({
  entity,
  title,
  fields,
  actions,
  context,
  actionsLabel,
  badge,
  children,
}: {
  entity: T;
  title: string;
  fields: readonly CrewFieldConfig<T>[];
  actions: readonly CrewActionConfig<T>[];
  context: CrewActionContext;
  actionsLabel: string;
  badge?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <li className="crew-row">
      <div className="crew-row-head">
        <span className="crew-row-title">{title}</span>
        {badge}
        <span className="crew-row-spacer" />
        <ActionBar entity={entity} actions={actions} context={context} label={actionsLabel} />
      </div>
      <FieldList entity={entity} fields={fields} />
      {children}
    </li>
  );
}
