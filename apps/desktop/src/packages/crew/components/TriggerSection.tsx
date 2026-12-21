/**
 * Triggers for one agent: the list, enable/fire/delete actions and the
 * create form. Reads the shared trigger list and filters it by agent id.
 */

import { useState } from 'react';
import { LightningIcon, PlusIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import type { CrewError, CrewTrigger } from '../types';
import {
  NEW_TRIGGER_FIELDS,
  TRIGGER_ACTIONS,
  TRIGGER_FIELDS,
  triggerDraftFromForm,
  type CrewActionContext,
} from '../config';
import { crewCreateTrigger } from '../client';
import { EntityRow } from './EntityRow';
import { ConfigForm } from './ConfigForm';
import { InlineNotice, StatePanel } from './Feedback';

export function TriggerSection({
  agentId,
  triggers,
  loading,
  error,
  missing,
  context,
  onCreated,
}: {
  agentId: string;
  triggers: readonly CrewTrigger[];
  loading: boolean;
  error: CrewError | null;
  missing: boolean;
  context: CrewActionContext;
  onCreated: () => void | Promise<void>;
}) {
  const [formOpen, setFormOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [oneTimeSecret, setOneTimeSecret] = useState<string | null>(null);

  const own = triggers.filter((trigger) => trigger.agent_id === agentId);

  const create = async (values: Record<string, string>) => {
    setCreating(true);
    setFormError(null);
    try {
      const result = await crewCreateTrigger(triggerDraftFromForm(agentId, values));
      setOneTimeSecret(result.secret ?? null);
      setFormOpen(false);
      context.notify('Trigger created.');
      await onCreated();
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCreating(false);
    }
  };

  if (missing) {
    return (
      <StatePanel
        icon={<LightningIcon size={20} />}
        sentence="This Aleph server does not expose triggers yet."
        hint="Update the server or manage the agent's runs manually."
      />
    );
  }

  return (
    <div className="crew-triggers">
      <div className="crew-triggers-head">
        <span className="crew-hint">
          {own.length} trigger{own.length === 1 ? '' : 's'} for this agent
        </span>
        <span className="crew-row-spacer" />
        <button
          type="button"
          className="crew-btn"
          aria-expanded={formOpen}
          onClick={() => setFormOpen((open) => !open)}
        >
          <PhosphorIcon icon={PlusIcon} size={12} strokeWidth={1.8} color="currentColor" />
          New trigger
        </button>
      </div>

      {error ? <InlineNotice tone="error" message={error.message} /> : null}
      {formError ? <InlineNotice tone="error" message={formError} onDismiss={() => setFormError(null)} /> : null}
      {oneTimeSecret ? (
        <InlineNotice
          message={`Webhook secret (shown once): ${oneTimeSecret}`}
          onDismiss={() => setOneTimeSecret(null)}
        />
      ) : null}

      {formOpen ? (
        <ConfigForm
          fields={NEW_TRIGGER_FIELDS}
          submitLabel="Create trigger"
          busyLabel="Creating…"
          busy={creating}
          onSubmit={create}
          onCancel={() => setFormOpen(false)}
        />
      ) : null}

      {loading && own.length === 0 ? (
        <StatePanel icon={<LightningIcon size={20} />} sentence="Loading triggers…" busy />
      ) : own.length === 0 ? (
        <StatePanel
          icon={<LightningIcon size={20} />}
          sentence="No triggers yet."
          hint="Add one to run this agent on a schedule, a webhook or on demand."
          actionLabel="New trigger"
          onAction={() => setFormOpen(true)}
        />
      ) : (
        <ul className="crew-rows">
          {own.map((trigger) => (
            <EntityRow
              key={trigger.id}
              entity={trigger}
              title={trigger.name || trigger.id}
              fields={TRIGGER_FIELDS}
              actions={TRIGGER_ACTIONS}
              context={context}
              actionsLabel={`Trigger ${trigger.id} actions`}
              badge={
                <span className="crew-status" data-tone={trigger.enabled ? 'live' : 'idle'}>
                  <span className="crew-status-dot" aria-hidden="true" />
                  {trigger.enabled ? 'armed' : 'paused'}
                </span>
              }
            />
          ))}
        </ul>
      )}
    </div>
  );
}
