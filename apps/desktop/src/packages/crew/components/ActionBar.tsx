/**
 * Generic action bar: renders any `CrewActionConfig[]` for one entity.
 *
 * It owns the only two pieces of behaviour every action shares - a busy slot
 * while `run` is in flight and turning a thrown `CrewError` into the view's
 * notice strip - so a new action never re-implements them.
 */

import { useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import type { CrewActionConfig, CrewActionContext } from '../config';
import { toCrewError } from '../types';

export function ActionBar<T>({
  entity,
  actions,
  context,
  label,
}: {
  entity: T;
  actions: readonly CrewActionConfig<T>[];
  context: CrewActionContext;
  /** Accessible name for the button group ("Agent actions"). */
  label: string;
}) {
  const [busyId, setBusyId] = useState<string | null>(null);
  const visible = actions.filter((action) => action.visible?.(entity) ?? true);
  if (visible.length === 0) return null;

  const run = async (action: CrewActionConfig<T>) => {
    if (busyId) return;
    setBusyId(action.id);
    try {
      await action.run(entity, context);
    } catch (cause) {
      context.notify(toCrewError(cause).message, 'error');
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="crew-actions" role="group" aria-label={label}>
      {visible.map((action) => {
        const busy = busyId === action.id;
        const disabled = busyId !== null || (action.disabled?.(entity) ?? false);
        return (
          <motion.button
            key={action.id}
            type="button"
            className="crew-action"
            data-tone={action.tone ?? 'default'}
            disabled={disabled}
            aria-busy={busy || undefined}
            whileTap={disabled ? undefined : { scale: 0.97 }}
            transition={{ duration: 0.14 }}
            onClick={() => void run(action)}
          >
            <PhosphorIcon
              icon={action.icon}
              size={13}
              strokeWidth={1.7}
              color="currentColor"
            />
            <span>{busy ? `${action.label}…` : action.label}</span>
          </motion.button>
        );
      })}
    </div>
  );
}
